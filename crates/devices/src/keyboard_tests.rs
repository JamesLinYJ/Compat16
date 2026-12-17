use super::{BiosKeyboard, KeyStroke};
use crate::{DeviceError, DispatchOutcome};
use guest_core::{GuestMemory, MemoryError, PhysAddr, Registers};

struct Memory(Vec<u8>);

impl GuestMemory for Memory {
    fn len(&self) -> u32 {
        self.0.len() as u32
    }

    fn read(&self, address: PhysAddr, bytes: &mut [u8]) -> Result<(), MemoryError> {
        let start = address.0 as usize;
        let end = start
            .checked_add(bytes.len())
            .ok_or(MemoryError::AddressOverflow)?;
        let source = self.0.get(start..end).ok_or(MemoryError::OutOfBounds {
            address: address.0,
            length: bytes.len(),
        })?;
        bytes.copy_from_slice(source);
        Ok(())
    }

    fn write(&mut self, address: PhysAddr, bytes: &[u8]) -> Result<(), MemoryError> {
        let start = address.0 as usize;
        let end = start
            .checked_add(bytes.len())
            .ok_or(MemoryError::AddressOverflow)?;
        let destination = self.0.get_mut(start..end).ok_or(MemoryError::OutOfBounds {
            address: address.0,
            length: bytes.len(),
        })?;
        destination.copy_from_slice(bytes);
        Ok(())
    }
}

#[test]
fn extended_shift_status_combines_tracked_and_bda_flags() {
    let mut keyboard = BiosKeyboard::new();
    keyboard.set_shift_flags(0b1010_0101);
    let mut memory = Memory(vec![0; 0x100000]);
    memory.0[0x418] = 0b1000_1101; // SysRq, left Ctrl, plus ignored/reserved bits.
    memory.0[0x496] = 0b0000_0100; // Right Ctrl.
    let mut regs = Registers::default();
    regs.set_ah(0x12);

    keyboard
        .dispatch_int16(&mut regs, &mut memory, &mut DispatchOutcome::default())
        .unwrap();

    assert_eq!(regs.ax(), 0b1000_0101_1010_0101);
    assert_eq!(memory.0[0x417], 0b1010_0101);
}

#[test]
fn keyboard_functionality_query_reports_no_typematic_controls() {
    let mut keyboard = BiosKeyboard::new();
    let mut memory = Memory(vec![0; 0x100000]);
    let mut regs = Registers::default();
    regs.set_ah(0x09);

    keyboard
        .dispatch_int16(&mut regs, &mut memory, &mut DispatchOutcome::default())
        .unwrap();

    assert_eq!(regs.al(), 0x20);
}

#[test]
fn unsupported_keyboard_id_query_leaves_registers_unchanged() {
    let mut keyboard = BiosKeyboard::new();
    let mut memory = Memory(vec![0; 0x100000]);
    let mut regs = Registers::default();
    regs.set_ah(0x0a);
    regs.set_bx(0x8383);
    regs.eflags = 1;
    let before = regs.clone();

    keyboard
        .dispatch_int16(&mut regs, &mut memory, &mut DispatchOutcome::default())
        .unwrap();

    assert_eq!(regs, before);
}

#[test]
fn extended_shift_status_propagates_a_real_guest_memory_error() {
    let mut keyboard = BiosKeyboard::new();
    let mut memory = Memory(vec![0; 0x496]);
    let mut regs = Registers::default();
    regs.set_ah(0x12);

    let result = keyboard.dispatch_int16(&mut regs, &mut memory, &mut DispatchOutcome::default());

    assert!(matches!(
        result,
        Err(DeviceError::Memory(MemoryError::OutOfBounds {
            address: 0x496,
            length: 1
        }))
    ));
}

#[test]
fn syncing_keyboard_state_mirrors_the_standard_shift_byte() {
    let mut keyboard = BiosKeyboard::new();
    keyboard.set_shift_flags(0x5a);
    assert!(keyboard.push(KeyStroke {
        ascii: b'Q',
        scan: 0x10
    }));
    let mut memory = Memory(vec![0; 0x100000]);

    keyboard.sync_bda(&mut memory).unwrap();

    assert_eq!(memory.0[0x417], 0x5a);
}

#[test]
fn int16_keyboard_ring_preserves_adjacent_diskette_status() {
    let mut bios = crate::BiosDevices::new();
    let mut memory = Memory(vec![0; 0x500]);
    // BIOS data area 0040:003E and 003F hold diskette recalibration and motor status.
    memory.0[0x43e..0x440].copy_from_slice(&[0x01, 0x01]);
    let mut regs = Registers::default();
    regs.set_ah(0x05);
    regs.set_cx(0x1e61); // Store the 'a' keystroke.
    bios.dispatch_interrupt(0x16, &mut regs, &mut memory, 0)
        .unwrap();

    assert_eq!(regs.al(), 0);
    assert_eq!(&memory.0[0x41a..0x420], &[0x1e, 0, 0x20, 0, 0x61, 0x1e]);
    assert_eq!(&memory.0[0x43e..0x440], &[0x01, 0x01]);
}

#[test]
fn unclaimed_keyboard_extensions_preserve_registers_and_memory() {
    let mut keyboard = BiosKeyboard::new();
    let mut memory = Memory(vec![0xa5; 0x500]);
    for ax in [0x0300, 0x55fe, 0x5500, 0xabcd, 0xff00] {
        let mut regs = Registers::default();
        regs.set_ax(ax);
        regs.ebx = 0x1234_5678;
        regs.eflags = 0x0fd7;
        let before = regs.clone();
        let mut outcome = DispatchOutcome::default();
        keyboard
            .dispatch_int16(&mut regs, &mut memory, &mut outcome)
            .unwrap();
        assert_eq!(regs, before);
        assert!(outcome.actions.is_empty());
        assert!(memory.0.iter().all(|&byte| byte == 0xa5));
    }
}

#[test]
fn guest_writes_choose_queue_position_data_and_shift_flags() {
    let mut mem = Memory(vec![0; 0x100000]);
    let mut bios = crate::BiosDevices::new();
    bios.initialize(&mut mem).unwrap();
    let mut regs = Registers::default();
    mem.write_u8(PhysAddr(0x417), 0x70).unwrap();
    regs.set_ah(2);
    bios.dispatch_interrupt(0x16, &mut regs, &mut mem, 0)
        .unwrap();
    assert_eq!(regs.al(), 0x70);

    // Place two entries in a short relocated ring, across its wrap point.
    for (addr, word) in [
        (0x480, 0xa0),
        (0x482, 0xa8),
        (0x41a, 0xa6),
        (0x41c, 0xa2),
        (0x4a6, 0x8500),
        (0x4a0, 0xe00d),
    ] {
        mem.write_u16(PhysAddr(addr), word).unwrap();
    }
    regs.set_ah(0x11);
    bios.dispatch_interrupt(0x16, &mut regs, &mut mem, 0)
        .unwrap();
    assert_eq!(regs.ax(), 0x8500);
    assert_eq!(mem.read_u16(PhysAddr(0x41a)).unwrap(), 0xa6);

    regs.set_ah(1);
    bios.dispatch_interrupt(0x16, &mut regs, &mut mem, 0)
        .unwrap();
    assert_eq!(regs.ax(), 0x1c0d);
    assert_eq!(mem.read_u16(PhysAddr(0x41a)).unwrap(), 0xa0);
    assert_eq!(mem.read_u16(PhysAddr(0x4a0)).unwrap(), 0xe00d);
    mem.write_u16(PhysAddr(0x41a), 0xa2).unwrap();
    regs.set_ah(1);
    bios.dispatch_interrupt(0x16, &mut regs, &mut mem, 0)
        .unwrap();
    assert_ne!(regs.eflags & (1 << 6), 0);
    assert_eq!(mem.read_u16(PhysAddr(0x41a)).unwrap(), 0xa2);
}

#[test]
fn query_only_functions_tolerate_invalid_guest_ring() {
    let mut mem = Memory(vec![0x57; 0x500]);
    let mut bios = crate::BiosDevices::new();
    for ah in [2, 9, 0x0a, 0x12, 0xff] {
        let mut regs = Registers::default();
        regs.set_ah(ah);
        bios.dispatch_interrupt(0x16, &mut regs, &mut mem, 0)
            .unwrap();
        assert!(mem.0.iter().all(|&b| b == 0x57));
    }
    let mut regs = Registers::default();
    regs.set_ah(0x11);
    assert!(matches!(
        bios.dispatch_interrupt(0x16, &mut regs, &mut mem, 0),
        Err(DeviceError::InvalidRequest {
            interrupt: 0x16,
            function: 0x11,
            ..
        })
    ));
}

#[test]
fn staged_host_key_follows_an_independent_guest_flush() {
    let mut mem = Memory(vec![0; 0x100000]);
    let mut bios = crate::BiosDevices::new();
    bios.initialize(&mut mem).unwrap();
    let a = KeyStroke {
        ascii: b'a',
        scan: 0x1e,
    };
    let b = KeyStroke {
        ascii: b'b',
        scan: 0x30,
    };
    assert!(bios.push_key_to_bda(a, &mut mem).unwrap());
    mem.write_u16(PhysAddr(0x41a), 0x20).unwrap();
    assert!(bios.push_key(b));
    let mut regs = Registers::default();
    regs.set_ah(0x10);
    bios.dispatch_interrupt(0x16, &mut regs, &mut mem, 0)
        .unwrap();
    assert_eq!(regs.ax(), b.bios_word());
    assert!(bios.keys_empty(&mut mem).unwrap());
}

#[test]
fn explicit_sync_of_an_attached_keyboard_preserves_unseen_guest_data() {
    let mut mem = Memory(vec![0; 0x100000]);
    let mut bios = crate::BiosDevices::new();
    bios.initialize(&mut mem).unwrap();
    mem.write_u16(PhysAddr(0x41c), 0x22).unwrap();
    mem.write_u16(PhysAddr(0x41e), 0x1e61).unwrap();
    mem.write_u16(PhysAddr(0x420), 0x3062).unwrap();
    mem.write_u8(PhysAddr(0x417), 0x40).unwrap();
    let mut regs = Registers::default();
    regs.set_ah(0x11);
    bios.dispatch_interrupt(0x16, &mut regs, &mut mem, 0)
        .unwrap();
    let saved = mem.0.clone();
    bios.sync_keyboard_bda(&mut mem).unwrap();
    assert_eq!(mem.0, saved);

    assert!(bios.push_key(KeyStroke {
        ascii: b'c',
        scan: 0x2e
    }));
    bios.sync_keyboard_bda(&mut mem).unwrap();
    bios.sync_keyboard_bda(&mut mem).unwrap();
    assert_eq!(mem.read_u16(PhysAddr(0x420)).unwrap(), 0x3062);
    assert_eq!(mem.read_u16(PhysAddr(0x422)).unwrap(), 0x2e63);
    assert_eq!(mem.read_u16(PhysAddr(0x41c)).unwrap(), 0x24);
    assert_eq!(mem.read_u8(PhysAddr(0x417)).unwrap(), 0x40);
}

#[test]
fn shared_keyboard_sync_and_its_clone_publish_independent_edits() {
    fn require_shared<T: Send + Sync>() {}
    require_shared::<BiosKeyboard>();
    let mut mem = Memory(vec![0; 0x100000]);
    let mut bios = crate::BiosDevices::new();
    bios.initialize(&mut mem).unwrap();
    assert!(bios.push_key(KeyStroke {
        ascii: b'A',
        scan: 0x1e
    }));
    let copy = bios.keyboard.clone();
    let mut copy_mem = Memory(mem.0.clone());
    bios.sync_keyboard_bda(&mut mem).unwrap();
    std::thread::scope(|scope| {
        scope
            .spawn(|| copy.sync_bda(&mut copy_mem))
            .join()
            .unwrap()
            .unwrap();
    });
    assert_eq!(mem.0, copy_mem.0);
    assert_eq!(mem.read_u16(PhysAddr(0x41e)).unwrap(), 0x1e41);
    assert_eq!(mem.read_u16(PhysAddr(0x41c)).unwrap(), 0x20);
}

#[test]
fn published_push_pop_pairs_advance_both_cursors_and_keep_inactive_words() {
    let mut mem = Memory(vec![0; 0x100000]);
    let mut bios = crate::BiosDevices::new();
    bios.initialize(&mut mem).unwrap();
    for ascii in 1..=17 {
        let key = KeyStroke { ascii, scan: 0x1e };
        assert!(bios.push_key(key));
        assert_eq!(bios.keyboard.pop(), Some(key));
    }
    bios.sync_keyboard_bda(&mut mem).unwrap();
    assert_eq!(&mem.0[0x41a..0x41e], &[0x20, 0, 0x20, 0]);
    assert_eq!(mem.read_u16(PhysAddr(0x41e)).unwrap(), 0x1e11);
    assert_eq!(mem.read_u16(PhysAddr(0x43c)).unwrap(), 0x1e10);
    let saved = mem.0.clone();
    bios.sync_keyboard_bda(&mut mem).unwrap();
    assert_eq!(mem.0, saved);
}

#[test]
fn classic_filter_publishes_a_deferred_word_before_requesting_host_input() {
    let mut mem = Memory(vec![0; 0x100000]);
    let mut bios = crate::BiosDevices::new();
    bios.initialize(&mut mem).unwrap();
    assert!(bios.push_key(KeyStroke {
        ascii: b'A',
        scan: 0x1e
    }));
    // The guest made its two-slot ring full after the producer staged A.
    mem.write_u16(PhysAddr(0x482), 0x22).unwrap();
    mem.write_u16(PhysAddr(0x41c), 0x20).unwrap();
    mem.write_u16(PhysAddr(0x41e), 0x8500).unwrap();
    let mut regs = Registers::default();
    regs.set_ah(0x01);
    bios.dispatch_interrupt(0x16, &mut regs, &mut mem, 0)
        .unwrap();
    assert_eq!(regs.eflags & (1 << 6), 0);
    assert_eq!(regs.ax(), 0x1e41);
    assert_eq!(&mem.0[0x41a..0x41e], &[0x20, 0, 0x1e, 0]);
}

#[test]
fn an_unobserved_guest_word_is_read_by_the_bios() {
    let mut mem = Memory(vec![0; 0x100000]);
    let mut bios = crate::BiosDevices::new();
    bios.initialize(&mut mem).unwrap();
    for (addr, word) in [(0x41c, 0x22), (0x41e, 0x1e61), (0x420, 0x3062)] {
        mem.write_u16(PhysAddr(addr), word).unwrap();
    }
    let mut regs = Registers::default();
    regs.set_ah(0x10);
    bios.dispatch_interrupt(0x16, &mut regs, &mut mem, 0)
        .unwrap();
    assert_eq!(regs.ax(), 0x1e61);
    assert_eq!(bios.keyboard.peek(), None);
    regs.set_ah(0x11);
    bios.dispatch_interrupt(0x16, &mut regs, &mut mem, 0)
        .unwrap();
    assert_eq!(regs.ax(), 0x3062);
    assert_eq!(
        bios.keyboard.peek(),
        Some(KeyStroke {
            ascii: b'b',
            scan: 0x30
        })
    );
}

#[test]
fn detached_export_fits_the_conventional_bda_and_preserves_empty_cursor_position() {
    let mut keyboard = BiosKeyboard::new();
    let key = KeyStroke {
        ascii: b'a',
        scan: 0x1e,
    };
    assert!(keyboard.push(key));
    assert_eq!(keyboard.pop(), Some(key));
    let mut small = Memory(vec![0; 0x43e]);
    keyboard.sync_bda(&mut small).unwrap();
    assert_eq!(&small.0[0x41a..0x41e], &[0x20, 0, 0x20, 0]);

    let mut mem = Memory(vec![0; 0x500]);
    mem.write_u8(PhysAddr(0x417), 0x70).unwrap();
    let mut regs = Registers::default();
    regs.set_ah(0x11);
    keyboard
        .dispatch_int16(&mut regs, &mut mem, &mut DispatchOutcome::default())
        .unwrap();
    assert_ne!(regs.eflags & (1 << 6), 0);
    assert_eq!(&mem.0[0x41a..0x41e], &[0x20, 0, 0x20, 0]);
    assert_eq!(mem.read_u8(PhysAddr(0x417)).unwrap(), 0x70);
}
