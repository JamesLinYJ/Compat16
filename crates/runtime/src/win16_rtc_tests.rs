//! Shared BIOS clock observed through a checked protected INT/IRET frame.

use super::super::{
    dos_interrupts,
    test_support::{reject_dos_host_calls, tiny_ne_executable},
};
use crate::{Runtime, RuntimeError, RuntimeHost};
use devices::{keyboard::KeyStroke, video::ConsoleSnapshot};
use dos_kernel::{
    DosAction, DosDirectoryEntry, DosFileAccess, DosFileSharing, DosHost, DosHostError,
    DosHostFile, DosHostSearch, DosSeekOrigin,
};
use guest_core::{GuestMemory, PhysAddr, Registers, Selector, io::NoPorts};

struct ClockHost(i64);
reject_dos_host_calls!(ClockHost);

impl RuntimeHost for ClockHost {
    fn epoch_seconds(&self) -> i64 {
        self.0
    }
    fn read_bios_key(&mut self) -> Result<KeyStroke, RuntimeError> {
        panic!("unexpected keyboard read")
    }
    fn render_text(&mut self, _: &ConsoleSnapshot) -> Result<(), RuntimeError> {
        panic!("unexpected display")
    }
}
impl crate::RuntimeDdeHost for ClockHost {
    fn win16_dde_abort(&mut self) -> crate::Win16DdeAbortReceipt {
        panic!("unexpected DDE")
    }
}
impl crate::RuntimeMciHost for ClockHost {}
impl crate::RuntimeMidiHost for ClockHost {}
impl crate::RuntimeNetbiosHost for ClockHost {}

fn fixture() -> Runtime {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], br"C:\CLOCK.NE").unwrap();
    let state = runtime.win16.as_ref().unwrap();
    let pointer = state
        .selectors
        .pointer_from_raw(Selector(runtime.cpu.regs.cs), 8)
        .unwrap();
    let address = state
        .selectors
        .translate(pointer, win16_abi::Access::Execute, 2, &runtime.memory)
        .unwrap();
    runtime.memory.write(address, &[0xcd, 0x1a]).unwrap();
    runtime
}

fn interrupt(
    runtime: &mut Runtime,
    epoch: i64,
    ax: u16,
    carry: bool,
    result: (u16, u16, u16, bool),
) {
    let old = &runtime.cpu.regs;
    let mut expected = Registers {
        eax: 0xaabb_0000 | u32::from(ax),
        ebx: 0xbbbb_cccc,
        ecx: 0xcccc_abcd,
        edx: 0xdddd_abcd,
        esi: 0x5151_2323,
        edi: 0x6161_2424,
        esp: 0x7777_0080,
        ebp: 0x8181_2571,
        eip: 8,
        eflags: 0xad6,
        cs: old.cs,
        ss: old.ss,
        ds: old.ds,
        es: old.es,
        fs: 0x4242,
        gs: 0x5353,
    };
    expected.set_carry(carry);
    runtime.cpu.regs = expected.clone();
    expected.set_ax(result.0);
    expected.set_cx(result.1);
    expected.set_dx(result.2);
    expected.set_carry(result.3);
    expected.set_ip(10);

    let state = runtime.win16.as_mut().unwrap();
    let segments = crate::win16_loader::Win16Segments {
        selectors: &state.selectors,
        memory_len: runtime.memory.len(),
    };
    assert_eq!(
        runtime
            .cpu
            .step_with_context(&mut runtime.memory.bus(), &mut NoPorts, &segments)
            .unwrap(),
        x86_cpu::StepOutcome::Interrupt(0x1a)
    );
    state
        .begin_software_interrupt(0x1a, &mut runtime.cpu, &mut runtime.memory)
        .unwrap();
    assert_eq!(
        dos_interrupts::firmware_service_at(
            state,
            runtime.cpu.regs.cs,
            runtime.cpu.regs.ip(),
            &runtime.memory
        )
        .unwrap(),
        Some(0x1a)
    );
    assert_eq!(
        super::call_firmware_service(
            state,
            &mut runtime.dos,
            &mut runtime.devices,
            0x1a,
            &mut runtime.cpu.regs,
            &mut runtime.memory,
            &mut ClockHost(epoch)
        )
        .unwrap(),
        DosAction::Continue
    );
    let segments = crate::win16_loader::Win16Segments {
        selectors: &state.selectors,
        memory_len: runtime.memory.len(),
    };
    assert_eq!(
        runtime
            .cpu
            .step_with_context(&mut runtime.memory.bus(), &mut NoPorts, &segments)
            .unwrap(),
        x86_cpu::StepOutcome::Continue
    );
    assert_eq!(
        runtime.cpu.control_transfer(),
        Some(x86_cpu::ControlTransfer::InterruptReturn)
    );
    state.retire_interrupt_return(&runtime.cpu.regs).unwrap();
    assert_eq!(runtime.cpu.regs, expected);
}

#[test]
fn protected_int1a_ticks_share_the_bios_clock_and_acknowledge_midnight_once() {
    let mut runtime = fixture();
    interrupt(&mut runtime, 86_399, 0x0001, true, (0, 0x18, 0x009d, true));
    assert_eq!(runtime.memory.read_u32(PhysAddr(0x46c)).unwrap(), 0x18009d);
    // A machine clock poll, also used in real mode, crosses midnight first.
    runtime
        .devices
        .update_clock(&mut runtime.memory, 86_400)
        .unwrap();
    assert_eq!(runtime.memory.read_u8(PhysAddr(0x470)).unwrap(), 1);
    interrupt(&mut runtime, 86_400, 0x0001, false, (1, 0, 0, false));
    assert_eq!(runtime.memory.read_u8(PhysAddr(0x470)).unwrap(), 0);
    interrupt(&mut runtime, 86_400, 0x0001, true, (0, 0, 0, true));
    interrupt(&mut runtime, 86_403, 0x0001, true, (0, 0, 0x36, true));
}

#[test]
fn protected_int1a_time_and_date_observe_bcd_without_consuming_the_midnight_receipt() {
    let mut runtime = fixture();
    runtime
        .devices
        .update_clock(&mut runtime.memory, 86_399)
        .unwrap();
    // 1970-01-02 12:34:56 UTC. Both reads return only CX:DX and clear carry.
    interrupt(
        &mut runtime,
        131_696,
        0x0201,
        true,
        (0x0201, 0x1234, 0x5600, false),
    );
    interrupt(
        &mut runtime,
        131_696,
        0x0401,
        true,
        (0x0401, 0x1970, 0x0102, false),
    );
    assert_eq!(runtime.memory.read_u8(PhysAddr(0x470)).unwrap(), 1);
    let mut real = Registers::default();
    runtime
        .devices
        .dispatch_interrupt(0x1a, &mut real, &mut runtime.memory, 131_696)
        .unwrap();
    assert_eq!(real.al(), 1);
    assert_eq!(runtime.memory.read_u8(PhysAddr(0x470)).unwrap(), 0);
}
