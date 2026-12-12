use crate::{DiagnosticKind, Runtime, RuntimeError, RuntimeHost};
use devices::{keyboard::KeyStroke, video::ConsoleSnapshot};
use dos_kernel::{
    DosDirectoryEntry, DosFileAccess, DosFileSharing, DosHost, DosHostError, DosHostFile,
    DosHostSearch, DosSeekOrigin,
};
use guest_core::{GuestMemory, PhysAddr, real_address};
use std::collections::VecDeque;

const HOST_KEY: KeyStroke = KeyStroke {
    ascii: b'H',
    scan: 0x23,
};

#[derive(Default)]
struct Host {
    pending: VecDeque<KeyStroke>,
    blocking: VecDeque<KeyStroke>,
    polls: usize,
    reads: usize,
    poll_error: bool,
}

crate::win16_runtime::test_support::reject_dos_host_calls!(Host);

impl RuntimeHost for Host {
    fn epoch_seconds(&self) -> i64 {
        0
    }
    fn read_bios_key(&mut self) -> Result<KeyStroke, RuntimeError> {
        self.reads += 1;
        self.blocking.pop_front().ok_or_else(|| {
            RuntimeError::new(
                DiagnosticKind::HostFailure,
                "blocking keyboard input failed",
            )
        })
    }
    fn try_read_bios_key(&mut self) -> Result<Option<KeyStroke>, RuntimeError> {
        self.polls += 1;
        if self.poll_error {
            return Err(RuntimeError::new(
                DiagnosticKind::HostFailure,
                "keyboard polling failed",
            ));
        }
        Ok(self.pending.pop_front())
    }
    fn render_text(&mut self, _: &ConsoleSnapshot) -> Result<(), RuntimeError> {
        Ok(())
    }
}

impl crate::RuntimeDdeHost for Host {
    fn win16_dde_abort(&mut self) -> crate::Win16DdeAbortReceipt {
        panic!("unexpected DDE call")
    }
}
impl crate::RuntimeMciHost for Host {}
impl crate::RuntimeMidiHost for Host {}
impl crate::RuntimeNetbiosHost for Host {}

fn machine() -> Runtime {
    Runtime::load(&[0xcd, 0x20], &[], b"KEYS.COM").unwrap()
}

fn int16(runtime: &mut Runtime, host: &mut Host, ah: u8) -> Result<(u16, u16), RuntimeError> {
    runtime.cpu.regs.set_ah(ah);
    runtime.cpu.regs.eflags = 0x247; // IF, ZF, PF and CF in the caller's frame.
    crate::interrupts::enter_interrupt(&mut runtime.cpu, &mut runtime.memory.bus(), 0x16)?;
    runtime.call_interrupt_service(0x16, host)?;
    let regs = &runtime.cpu.regs;
    let flags = runtime
        .memory
        .read_u16(real_address(regs.ss, regs.sp().wrapping_add(4)))
        .unwrap();
    Ok((regs.ax(), flags))
}

#[test]
fn bios_keyboard_service_guest_ring_precedes_host_and_preserves_return_flags() {
    for (ah, next_head) in [(0x00, 0x20), (0x01, 0x1e), (0x10, 0x20), (0x11, 0x1e)] {
        let mut runtime = machine();
        runtime.memory.write_u16(PhysAddr(0x41e), 0x1e41).unwrap();
        runtime.memory.write_u16(PhysAddr(0x41c), 0x20).unwrap();
        let mut host = Host {
            pending: [HOST_KEY].into(),
            ..Host::default()
        };
        let (ax, flags) = int16(&mut runtime, &mut host, ah).unwrap();
        assert_eq!(ax, 0x1e41);
        assert_eq!(flags & 0x207, 0x207);
        if matches!(ah, 0x01 | 0x11) {
            assert_eq!(flags & 0x40, 0);
        }
        assert_eq!(runtime.memory.read_u16(PhysAddr(0x41a)).unwrap(), next_head);
        assert_eq!(
            (host.polls, host.reads, host.pending.front().copied()),
            (0, 0, Some(HOST_KEY))
        );
    }
}

#[test]
fn bios_keyboard_service_poll_and_wait_publish_the_key_to_guest_memory() {
    for blocking in [false, true] {
        let mut runtime = machine();
        runtime.watch_guest_memory(0x41c, 4).unwrap();
        let mut host = Host {
            pending: (!blocking).then_some(HOST_KEY).into_iter().collect(),
            blocking: blocking.then_some(HOST_KEY).into_iter().collect(),
            ..Host::default()
        };
        let (ax, _) = int16(&mut runtime, &mut host, if blocking { 0 } else { 1 }).unwrap();
        assert_eq!(ax, 0x2348);
        assert!(
            runtime
                .format_memory_write_watch()
                .unwrap()
                .contains("bios-device-service")
        );
        assert_eq!(runtime.memory.read_u16(PhysAddr(0x41e)).unwrap(), ax);
        assert_eq!(runtime.memory.read_u16(PhysAddr(0x41c)).unwrap(), 0x20);
        assert_eq!(
            runtime.memory.read_u16(PhysAddr(0x41a)).unwrap(),
            if blocking { 0x20 } else { 0x1e }
        );
        assert_eq!((host.polls, host.reads), (1, usize::from(blocking)));
    }
}

#[test]
fn bios_keyboard_service_host_key_wraps_at_the_guest_selected_tail() {
    let mut runtime = machine();
    // Place the next key in the last slot of a shortened AT keyboard ring.
    for (field, value) in [
        (0x480, 0x24),
        (0x482, 0x32),
        (0x41a, 0x30),
        (0x41c, 0x30),
        (0x41e, 0xcafe),
    ] {
        runtime.memory.write_u16(PhysAddr(field), value).unwrap();
    }
    let mut host = Host {
        pending: [HOST_KEY].into(),
        ..Host::default()
    };
    let (ax, _) = int16(&mut runtime, &mut host, 0x11).unwrap();
    assert_eq!(ax, 0x2348);
    assert_eq!(runtime.memory.read_u16(PhysAddr(0x430)).unwrap(), ax);
    assert_eq!(runtime.memory.read_u16(PhysAddr(0x41c)).unwrap(), 0x24);
    assert_eq!(runtime.memory.read_u16(PhysAddr(0x41a)).unwrap(), 0x30);
    assert_eq!(runtime.memory.read_u16(PhysAddr(0x41e)).unwrap(), 0xcafe);
    assert_eq!((host.polls, host.reads), (1, 0));
}

#[test]
fn bios_keyboard_service_full_ring_and_non_input_calls_leave_host_keys_pending() {
    for ah in [0x02, 0x05, 0x09, 0x0a, 0x12, 0xff] {
        let mut runtime = machine();
        runtime.memory.write_u16(PhysAddr(0x41c), 0x3c).unwrap(); // 15 occupied slots
        runtime.cpu.regs.set_cx(0x1234);
        let mut host = Host {
            pending: [HOST_KEY].into(),
            ..Host::default()
        };
        let (ax, _) = int16(&mut runtime, &mut host, ah).unwrap();
        if ah == 5 {
            assert_eq!(ax as u8, 1);
        }
        assert_eq!(runtime.memory.read_u16(PhysAddr(0x41a)).unwrap(), 0x1e);
        assert_eq!(runtime.memory.read_u16(PhysAddr(0x41c)).unwrap(), 0x3c);
        assert_eq!(
            (host.polls, host.reads, host.pending.front().copied()),
            (0, 0, Some(HOST_KEY))
        );
    }
}

#[test]
fn bios_keyboard_service_host_input_failure_preserves_empty_guest_ring() {
    for poll_error in [false, true] {
        let mut runtime = machine();
        runtime.memory.write_u16(PhysAddr(0x41e), 0xcafe).unwrap();
        let mut host = Host {
            poll_error,
            ..Host::default()
        };
        assert!(int16(&mut runtime, &mut host, 0).is_err());
        assert_eq!(runtime.memory.read_u16(PhysAddr(0x41a)).unwrap(), 0x1e);
        assert_eq!(runtime.memory.read_u16(PhysAddr(0x41c)).unwrap(), 0x1e);
        assert_eq!(runtime.memory.read_u16(PhysAddr(0x41e)).unwrap(), 0xcafe);
        assert_eq!((host.polls, host.reads), (1, usize::from(!poll_error)));
    }
}

#[test]
fn bios_keyboard_service_legacy_reads_skip_unusable_guest_and_host_keys() {
    let enhanced = KeyStroke {
        ascii: 0,
        scan: 0x85,
    };
    for ah in [0, 1] {
        for ordinary_available in [false, true] {
            let mut runtime = machine();
            runtime.memory.write_u16(PhysAddr(0x41e), 0x8500).unwrap();
            runtime.memory.write_u16(PhysAddr(0x41c), 0x20).unwrap();
            let mut host = Host::default();
            let incoming = if ah == 0 {
                &mut host.blocking
            } else {
                &mut host.pending
            };
            incoming.extend([enhanced, enhanced]);
            if ordinary_available {
                incoming.push_back(HOST_KEY);
            }
            let result = int16(&mut runtime, &mut host, ah);
            if ordinary_available {
                let (ax, flags) = result.unwrap();
                assert_eq!(ax, 0x2348);
                if ah == 1 {
                    assert_eq!(flags & 0x40, 0);
                }
            } else if ah == 1 {
                assert_ne!(result.unwrap().1 & 0x40, 0);
            } else {
                assert_eq!(result.unwrap_err().kind(), DiagnosticKind::HostFailure);
            }
            let tail = if ordinary_available { 0x26 } else { 0x24 };
            let head = if ordinary_available && ah == 0 {
                tail
            } else {
                0x24
            };
            assert_eq!(runtime.memory.read_u16(PhysAddr(0x41c)).unwrap(), tail);
            assert_eq!(runtime.memory.read_u16(PhysAddr(0x41a)).unwrap(), head);
            assert_eq!((host.polls, host.reads), (3, if ah == 0 { 3 } else { 0 }));
        }
    }
}

#[test]
fn bios_keyboard_service_zero_capacity_keeps_host_key_available() {
    for ah in [0x00, 0x01, 0x10, 0x11] {
        let mut runtime = machine();
        runtime.memory.write_u16(PhysAddr(0x482), 0x20).unwrap(); // one reserved slot
        let mut host = Host {
            pending: [HOST_KEY].into(),
            ..Host::default()
        };
        let result = int16(&mut runtime, &mut host, ah);
        if matches!(ah, 1 | 0x11) {
            assert_ne!(result.unwrap().1 & 0x40, 0);
        } else {
            assert_eq!(result.unwrap_err().kind(), DiagnosticKind::CompatibilityGap);
        }
        assert_eq!((host.polls, host.reads), (0, 0));
        assert_eq!(host.pending.front(), Some(&HOST_KEY));
    }
}

#[test]
fn bios_keyboard_service_partial_storage_failure_prevents_a_second_host_read() {
    use crate::win16_runtime::test_support::FailingStorage;
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };

    let image = [0xb4, 0x01, 0xcd, 0x16, 0xcd, 0x20]; // peek; exit
    let bytes = Rc::new(RefCell::new(vec![
        0;
        Runtime::memory_size_for_image(&image)
            as usize
    ]));
    let failed_writes = Rc::new(Cell::new(0));
    let failure_address = Rc::new(Cell::new(None));
    let store = FailingStorage {
        bytes: bytes.clone(),
        failed_writes: failed_writes.clone(),
        failure_address: failure_address.clone(),
    };
    let mut runtime = Runtime::load_with_storage(
        &image,
        &[],
        b"KEYS.COM",
        b"KEYS.COM",
        &[],
        Some(Box::new(store)),
    )
    .unwrap();
    let mut host = Host {
        pending: [HOST_KEY, HOST_KEY].into(),
        ..Host::default()
    };
    // Let bus checks pass, then have the backing store copy only the low byte.
    failure_address.set(Some(0x41e));
    assert!(int16(&mut runtime, &mut host, 1).is_err());
    assert_eq!(failed_writes.get(), 1);
    assert_eq!(bytes.borrow()[0x41e], b'H');
    assert!(runtime.memory.storage_failure().is_some());
    failure_address.set(None);
    assert!(runtime.run(&mut host, 100).is_err());
    assert_eq!(host.polls, 1);
    assert_eq!(host.pending.len(), 1);
}
