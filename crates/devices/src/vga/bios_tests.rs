use super::*;
use crate::{BiosDevices, DeviceError};
use guest_core::{GuestMemory, MemoryError, PhysAddr};

struct Memory(Vec<u8>);

impl Memory {
    fn new(size: usize) -> Self {
        Self(vec![0; size])
    }

    fn put(&mut self, address: u32, bytes: &[u8]) {
        let start = address as usize;
        self.0[start..start + bytes.len()].copy_from_slice(bytes);
    }
}

impl GuestMemory for Memory {
    fn len(&self) -> u32 {
        self.0.len() as u32
    }

    fn read(&self, address: PhysAddr, bytes: &mut [u8]) -> Result<(), MemoryError> {
        let start = usize::try_from(address.0).map_err(|_| MemoryError::AddressOverflow)?;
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
        let start = usize::try_from(address.0).map_err(|_| MemoryError::AddressOverflow)?;
        let end = start
            .checked_add(bytes.len())
            .ok_or(MemoryError::AddressOverflow)?;
        let target = self.0.get_mut(start..end).ok_or(MemoryError::OutOfBounds {
            address: address.0,
            length: bytes.len(),
        })?;
        target.copy_from_slice(bytes);
        Ok(())
    }
}

fn invoke(vga: &VgaDevice, regs: &mut Registers, memory: &mut Memory) -> Result<bool, DeviceError> {
    dispatch(vga, regs, memory)
}

fn write_word(memory: &mut Memory, offset: usize, value: u16) {
    memory.put((BDA_BASE as usize + offset) as u32, &value.to_le_bytes());
}

#[test]
fn overscan_is_distinct_from_attribute_mode_control() {
    let vga = VgaDevice::new();
    let mut memory = Memory::new(0x10_0000);
    let mode_control = vga.borrow().attribute[ATTRIBUTE_MODE_CONTROL];
    let mut regs = Registers::default();
    regs.set_ah(0x10);
    regs.set_al(0x01);
    regs.set_bh(0xc5);
    invoke(&vga, &mut regs, &mut memory).unwrap();

    assert_eq!(vga.borrow().attribute[ATTRIBUTE_OVERSCAN], 0x05);
    assert_eq!(vga.borrow().attribute[ATTRIBUTE_MODE_CONTROL], mode_control);

    regs.set_al(0x08);
    regs.set_bh(0xaa);
    invoke(&vga, &mut regs, &mut memory).unwrap();
    assert_eq!(regs.bh(), 0x05);

    let palette: Vec<u8> = (0..17).map(|value| 0x80 | value).collect();
    memory.put(0x300, &palette);
    regs.es = 0;
    regs.set_dx(0x300);
    regs.set_al(0x02);
    invoke(&vga, &mut regs, &mut memory).unwrap();
    assert_eq!(&vga.borrow().attribute[..16], &(0..16).collect::<Vec<_>>());
    assert_eq!(vga.borrow().attribute[ATTRIBUTE_OVERSCAN], 16);
    assert_eq!(vga.borrow().attribute[ATTRIBUTE_MODE_CONTROL], mode_control);

    regs.set_al(0x09);
    regs.set_dx(0x400);
    invoke(&vga, &mut regs, &mut memory).unwrap();
    assert_eq!(&memory.0[0x400..0x411], &(0..17).collect::<Vec<_>>());
}

#[test]
fn dac_blocks_wrap_index_and_keep_six_bit_components() {
    let vga = VgaDevice::new();
    let mut memory = Memory::new(0x10_0000);
    memory.put(0x300, &[0xff, 0x42, 0x81, 0x01, 0xc0, 0x7f]);

    let mut regs = Registers::default();
    regs.set_ah(0x10);
    regs.set_al(0x12);
    regs.set_bx(0x00ff);
    regs.set_cx(2);
    regs.set_dx(0x300);
    invoke(&vga, &mut regs, &mut memory).unwrap();
    assert_eq!(vga.borrow().palette[255], [0x3f, 0x02, 0x01]);
    assert_eq!(vga.borrow().palette[0], [0x01, 0x00, 0x3f]);

    regs.set_al(0x17);
    regs.set_dx(0x400);
    invoke(&vga, &mut regs, &mut memory).unwrap();
    assert_eq!(
        &memory.0[0x400..0x406],
        &[0x3f, 0x02, 0x01, 0x01, 0x00, 0x3f]
    );

    let before = vga.borrow().palette;
    regs.set_bx(0x0101);
    regs.set_dx(0x300);
    invoke(&vga, &mut regs, &mut memory).unwrap();
    assert_eq!(
        vga.borrow().palette,
        before,
        "out-of-range DAC index is ignored"
    );
}

#[test]
fn pel_mask_and_grayscale_services_update_the_modeled_dac() {
    let vga = VgaDevice::new();
    let mut memory = Memory::new(0x10_0000);
    {
        let mut state = vga.borrow_mut();
        state.palette[7] = [63, 0, 0];
        state.palette[8] = [0, 63, 0];
        state.palette[9] = [0, 0, 63];
    }
    let mut regs = Registers::default();
    regs.set_ah(0x10);
    regs.set_al(0x1b);
    regs.set_bx(7);
    regs.set_cx(3);
    invoke(&vga, &mut regs, &mut memory).unwrap();
    assert_eq!(vga.borrow().palette[7], [18; 3]);
    assert_eq!(vga.borrow().palette[8], [37; 3]);
    assert_eq!(vga.borrow().palette[9], [6; 3]);

    regs.set_al(0x18);
    regs.set_bl(0x5a);
    invoke(&vga, &mut regs, &mut memory).unwrap();
    regs.set_al(0x19);
    regs.set_bl(0);
    invoke(&vga, &mut regs, &mut memory).unwrap();
    assert_eq!(regs.bl(), 0x5a);
}

#[test]
fn far_buffer_offsets_wrap_at_sixteen_bits() {
    let vga = VgaDevice::new();
    let mut memory = Memory::new(0x10_0000);
    let payload: Vec<u8> = (0..17).collect();
    memory.put(0x1_fff8, &payload[..8]);
    memory.put(0x1_0000, &payload[8..]);
    let mut regs = Registers::default();
    regs.set_ah(0x10);
    regs.set_al(0x02);
    regs.es = 0x1000;
    regs.set_dx(0xfff8);
    invoke(&vga, &mut regs, &mut memory).unwrap();
    assert_eq!(&vga.borrow().attribute[..16], &(0..16).collect::<Vec<_>>());
    assert_eq!(vga.borrow().attribute[ATTRIBUTE_OVERSCAN], 16);
}

#[test]
fn vga_presence_memory_and_functionality_queries_report_modeled_state() {
    let vga = VgaDevice::new();
    let mut memory = Memory::new(0x10_0000);

    let mut regs = Registers::default();
    regs.set_ah(0x1a);
    regs.set_al(0);
    invoke(&vga, &mut regs, &mut memory).unwrap();
    assert_eq!(regs.al(), 0x1a);
    assert_eq!(regs.bl(), 8);
    assert_eq!(regs.bh(), 0);

    regs.set_ah(0x12);
    regs.set_bl(0x10);
    regs.set_cx(0xffff);
    invoke(&vga, &mut regs, &mut memory).unwrap();
    assert_eq!(regs.bh(), 0);
    assert_eq!(regs.bl(), 3);
    assert_eq!(regs.cx(), 0);

    memory.put(BDA_BASE + 0x49, &[3]);
    write_word(&mut memory, 0x4c, 0x1000);
    write_word(&mut memory, 0x4e, 0x2000);
    memory.put(BDA_BASE + 0x50, &[1, 2, 3, 4]);
    write_word(&mut memory, 0x60, 0x0607);
    memory.put(BDA_BASE + 0x62, &[0]);
    write_word(&mut memory, 0x63, 0x03d4);
    {
        let mut state = vga.borrow_mut();
        state.cga_mode_control = 0x49;
        state.cga_color_control = 0x0f;
        state.attribute[ATTRIBUTE_MODE_CONTROL] |= 0x08;
    }

    regs.set_ah(0x1b);
    regs.set_bx(0);
    regs.es = 0x2000;
    regs.set_di(0x0100);
    invoke(&vga, &mut regs, &mut memory).unwrap();
    assert_eq!(regs.al(), 0x1b);
    let mut state = [0; STATE_BYTES];
    memory
        .read(real_address(0x2000, 0x0100), &mut state)
        .unwrap();
    assert_eq!(&state[0..4], &[0x00, 0x30, 0x00, 0xf0]);
    assert_eq!(state[4], 3);
    assert_eq!(u16::from_le_bytes([state[5], state[6]]), 80);
    assert_eq!(u16::from_le_bytes([state[7], state[8]]), 0x1000);
    assert_eq!(&state[11..15], &[1, 2, 3, 4]);
    assert_eq!(u16::from_le_bytes([state[27], state[28]]), 0x0607);
    assert_eq!(&state[30..34], &[0xd4, 0x03, 0x49, 0x0f]);
    assert_eq!(&state[34..37], &[25, 16, 0]);
    assert_eq!(&state[37..39], &[8, 0]);
    assert_eq!(u16::from_le_bytes([state[39], state[40]]), 16);
    assert_eq!(state[41], 8);
    assert_eq!(state[42], 2);
    assert_eq!(state[45], 0x20);
    assert_eq!(state[49], 3);

    let before = memory.0[0x20100..0x20140].to_vec();
    regs.set_bx(1);
    regs.set_al(0x6d);
    invoke(&vga, &mut regs, &mut memory).unwrap();
    assert_eq!(regs.al(), 0);
    assert_eq!(&memory.0[0x20100..0x20140], &before);
}

#[test]
fn static_functionality_table_and_mode_metadata_are_truthful() {
    let table = functionality_table();
    assert_eq!(table[0] & (1 << 3), 1 << 3, "mode 03h is implemented");
    assert_eq!(table[1] & (1 << 0), 0, "mode 08h is not advertised");
    assert_eq!(
        table[7],
        1 << 2,
        "implemented VGA text modes use 400-line cells"
    );
    assert_eq!(table[0x0a] & 0x80, 0, "color paging is not implemented");
    assert_eq!(
        table[0x0a] & (1 << 1),
        0,
        "persistent summing is not implemented"
    );

    assert_eq!(mode_color_count(modes::mode_info(0x0f).unwrap()), 2);
    assert_eq!(mode_color_count(modes::mode_info(0x11).unwrap()), 2);
    assert_eq!(mode_page_count(modes::mode_info(0x0d).unwrap()), 8);
    assert_eq!(mode_page_count(modes::mode_info(0x0e).unwrap()), 4);
    assert_eq!(mode_page_count(modes::mode_info(0x0f).unwrap()), 2);
    assert_eq!(mode_page_count(modes::mode_info(0x13).unwrap()), 1);
}

#[test]
fn unsupported_ah10_subfunctions_leave_registers_and_state_unchanged() {
    let vga = VgaDevice::new();
    let mut memory = Memory::new(0x10_0000);
    let mut regs = Registers {
        eax: 0x1234_10fe,
        ebx: 0x5678_9abc,
        ..Default::default()
    };
    let before_regs = regs.clone();
    let before_generation = vga.generation();
    let before_state = vga.borrow().clone();
    invoke(&vga, &mut regs, &mut memory).unwrap();
    assert_eq!(regs, before_regs);
    assert_eq!(vga.borrow().generation, before_generation);
    assert_eq!(vga.borrow().attribute, before_state.attribute);
    assert_eq!(vga.borrow().palette, before_state.palette);
}

#[test]
fn runtime_unknown_vbe_function_returns_failure_without_reading_or_writing_the_buffer() {
    let mut memory = Memory::new(0x10_0000);
    let mut bios = BiosDevices::new();
    bios.initialize(&mut memory).unwrap();

    // Deliberately invalid VBE output address proves this absent extension
    // returns its failure status without attempting an information-block write.
    let mut regs = Registers {
        eax: 0x4321_4ffe,
        ebx: 0x8765_4321,
        ecx: 0x1357_2468,
        edx: 0x2468_1357,
        esi: 0xdead_beef,
        edi: 0xbeef_dead,
        es: 0xffff,
        eflags: 0x0000_0ad7,
        ..Default::default()
    };
    let mut expected_regs = regs.clone();
    expected_regs.set_ax(0x014f);
    let before_memory = memory.0.clone();

    bios.dispatch_interrupt(0x10, &mut regs, &mut memory, 0)
        .unwrap();

    assert_eq!(regs, expected_regs);
    assert_eq!(memory.0, before_memory);
}

#[test]
fn runtime_unimplemented_int10_probe_preserves_registers_and_guest_memory() {
    let mut memory = Memory::new(0x10_0000);
    let mut bios = BiosDevices::new();
    bios.initialize(&mut memory).unwrap();

    let mut regs = Registers {
        eax: 0xcafe_6b77,
        ebx: 0x1234_5678,
        ecx: 0x8765_4321,
        edx: 0x1357_2468,
        esi: 0xabcd_ef01,
        edi: 0x1020_3040,
        eflags: 0x0000_0ad7,
        ..Default::default()
    };
    let before_regs = regs.clone();
    let before_memory = memory.0.clone();

    bios.dispatch_interrupt(0x10, &mut regs, &mut memory, 0)
        .unwrap();

    assert_eq!(regs, before_regs);
    assert_eq!(memory.0, before_memory);
}

#[test]
fn runtime_invalid_video_mode_is_ignored_without_changing_vga_or_memory() {
    let mut memory = Memory::new(0x10_0000);
    let mut bios = BiosDevices::new();
    bios.initialize(&mut memory).unwrap();
    let before_vga = bios.video.vga().borrow().clone();

    let mut regs = Registers {
        eax: 0x9876_007f,
        ebx: 0x1234_5678,
        eflags: 0x0000_0ad7,
        ..Default::default()
    };
    let before_regs = regs.clone();
    let before_memory = memory.0.clone();

    bios.dispatch_interrupt(0x10, &mut regs, &mut memory, 0)
        .unwrap();

    assert_eq!(regs, before_regs);
    assert_eq!(memory.0, before_memory);
    let current_vga = bios.video.vga().borrow();
    assert_eq!(current_vga.bios_mode, before_vga.bios_mode);
    assert_eq!(current_vga.generation, before_vga.generation);
    assert_eq!(current_vga.vram, before_vga.vram);
    drop(current_vga);

    // The normal current-mode query still exposes the unchanged real mode.
    regs.set_ah(0x0f);
    bios.dispatch_interrupt(0x10, &mut regs, &mut memory, 0)
        .unwrap();
    assert_eq!(regs.al(), 3);
}

#[test]
fn runtime_existing_palette_service_still_executes_through_bios_dispatch() {
    let mut memory = Memory::new(0x10_0000);
    let mut bios = BiosDevices::new();
    bios.initialize(&mut memory).unwrap();
    let mut regs = Registers::default();
    regs.set_ah(0x10);
    regs.set_al(0x18);
    regs.set_bl(0x5a);

    bios.dispatch_interrupt(0x10, &mut regs, &mut memory, 0)
        .unwrap();
    assert_eq!(bios.video.vga().borrow().pel_mask, 0x5a);

    regs.set_al(0x19);
    regs.set_bl(0);
    bios.dispatch_interrupt(0x10, &mut regs, &mut memory, 0)
        .unwrap();
    assert_eq!(regs.bl(), 0x5a);
}

#[test]
fn runtime_real_palette_buffer_memory_fault_is_still_reported() {
    let mut memory = Memory::new(0x10_0000);
    let mut bios = BiosDevices::new();
    bios.initialize(&mut memory).unwrap();
    let before_memory = memory.0.clone();
    let before_attribute = bios.video.vga().borrow().attribute;

    let mut regs = Registers::default();
    regs.set_ah(0x10);
    regs.set_al(0x02);
    regs.es = 0xffff;
    regs.set_dx(0xfff8);

    let result = bios.dispatch_interrupt(0x10, &mut regs, &mut memory, 0);

    assert!(matches!(result, Err(DeviceError::Memory(_))));
    assert_eq!(memory.0, before_memory);
    assert_eq!(bios.video.vga().borrow().attribute, before_attribute);
}

#[test]
fn video_queries_and_rejected_probes_do_not_publish_cached_bda_fields() {
    let mut memory = Memory::new(0x10_0000);
    let mut bios = BiosDevices::new();
    bios.initialize(&mut memory).unwrap();
    write_word(&mut memory, 0x52, 0x0304);
    write_word(&mut memory, 0x4a, 132);
    memory.put(BDA_BASE + 0x84, &[42, 8]);
    let before = memory.0.clone();

    for (ax, bx) in [
        (0x0300, 0),
        (0x0800, 0),
        (0x0f00, 0),
        (0x1019, 0),
        (0x1a00, 0),
        (0x4f03, 0),
        (0x4f04, 0),
        (0x4f02, 0x4003),
        (0x4ffe, 0),
        (0x007f, 0),
        (0x0200, 0xff00),
        (0x05ff, 0),
        (0x6b77, 0),
    ] {
        let mut regs = Registers::default();
        regs.set_ax(ax);
        regs.set_bx(bx);
        bios.dispatch_interrupt(0x10, &mut regs, &mut memory, 0)
            .unwrap();
        assert!(
            memory.0 == before,
            "AX={ax:04x} BX={bx:04x} changed guest memory"
        );
    }
}

#[test]
fn text_services_publish_only_their_own_bda_words() {
    let mut memory = Memory::new(0x10_0000);
    let mut bios = BiosDevices::new();
    bios.initialize(&mut memory).unwrap();
    write_word(&mut memory, 0x54, 0x0102); // Cursor on an unrelated page.
    write_word(&mut memory, 0x4a, 132);
    let mut expected = memory.0[0x400..0x500].to_vec();
    let mut regs = Registers::default();
    regs.set_bh(1);
    regs.set_dx(0x0304);
    regs.set_ah(0x02);
    bios.dispatch_interrupt(0x10, &mut regs, &mut memory, 0)
        .unwrap();
    expected[0x52..0x54].copy_from_slice(&[4, 3]);
    assert_eq!(&memory.0[0x400..0x500], expected);

    regs.set_ax(0x0501);
    bios.dispatch_interrupt(0x10, &mut regs, &mut memory, 0)
        .unwrap();
    expected[0x4e..0x50].copy_from_slice(&0x1000u16.to_le_bytes());
    expected[0x62] = 1;
    assert_eq!(&memory.0[0x400..0x500], expected);

    regs.set_ax(0x0100);
    regs.set_cx(0x060c);
    bios.dispatch_interrupt(0x10, &mut regs, &mut memory, 0)
        .unwrap();
    expected[0x60..0x62].copy_from_slice(&0x060cu16.to_le_bytes());
    assert_eq!(&memory.0[0x400..0x500], expected);

    regs.set_ax(0x0e41);
    bios.dispatch_interrupt(0x10, &mut regs, &mut memory, 0)
        .unwrap();
    expected[0x52] = 5;
    assert_eq!(&memory.0[0x400..0x500], expected);
}

#[test]
fn palette_read_into_a_bda_buffer_keeps_the_returned_bytes() {
    let mut memory = Memory::new(0x10_0000);
    let mut bios = BiosDevices::new();
    bios.initialize(&mut memory).unwrap();
    let mut regs = Registers::default();
    regs.set_ax(0x1010);
    regs.set_dh(0x11);
    regs.set_cx(0x2233);
    bios.dispatch_interrupt(0x10, &mut regs, &mut memory, 0)
        .unwrap();

    regs.set_ax(0x1017);
    regs.es = 0x0040;
    regs.set_dx(0x0052);
    regs.set_cx(1);
    bios.dispatch_interrupt(0x10, &mut regs, &mut memory, 0)
        .unwrap();
    assert_eq!(&memory.0[0x452..0x455], &[0x11, 0x22, 0x33]);
}

#[test]
fn successful_legacy_and_vbe_mode_sets_republish_the_full_text_layout() {
    let mut memory = Memory::new(0x10_0000);
    let mut bios = BiosDevices::new();
    bios.initialize(&mut memory).unwrap();
    let startup = memory.0[0x400..0x500].to_vec();
    for ax in [0x0003, 0x4f02] {
        memory.0[0x449..0x465].fill(0xa5);
        memory.0[0x484..0x486].fill(0xa5);
        let mut regs = Registers::default();
        regs.set_ax(ax);
        regs.set_bx(3);
        bios.dispatch_interrupt(0x10, &mut regs, &mut memory, 0)
            .unwrap();
        assert_eq!(&memory.0[0x400..0x500], startup);
    }
}

#[test]
fn bios_text_uses_the_live_cursor_without_moving_scanout_until_page_selection() {
    let mut memory = Memory::new(0x10_0000);
    let mut bios = BiosDevices::new();
    bios.initialize(&mut memory).unwrap();
    write_word(&mut memory, 0x52, 0x0304);
    write_word(&mut memory, 0x60, 0x260e);
    let mut regs = Registers::default();
    regs.set_bx(0x012e);
    regs.set_ah(3);
    bios.dispatch_interrupt(0x10, &mut regs, &mut memory, 0)
        .unwrap();
    assert_eq!((regs.dx(), regs.cx()), (0x0304, 0x260e));
    regs.set_cx(1);
    for ax in [0x0951, 0x0a57, 0x0800] {
        regs.set_ax(ax);
        bios.dispatch_interrupt(0x10, &mut regs, &mut memory, 0)
            .unwrap();
    }
    assert_eq!(regs.ax(), 0x2e57);
    assert_eq!(bios.video.cursor(), (0, 0));
    regs.set_ax(0x0501);
    bios.dispatch_interrupt(0x10, &mut regs, &mut memory, 0)
        .unwrap();
    assert_eq!(bios.video.cursor(), (4, 3));
    regs.set_ax(0x0e58);
    bios.dispatch_interrupt(0x10, &mut regs, &mut memory, 0)
        .unwrap();
    assert_eq!(&memory.0[0x452..0x454], &[5, 3]);
    assert_eq!(&memory.0[0xb91e8..0xb91ea], b"X\x2e");
    write_word(&mut memory, 0x52, 0x0050); // Column 80 must not alias the next row.
    let before = memory.0.clone();
    regs.set_ax(0x0951);
    bios.dispatch_interrupt(0x10, &mut regs, &mut memory, 0)
        .unwrap();
    assert!(memory.0 == before);
}

#[test]
fn bios_mode_reads_live_fields_and_restores_only_the_no_clear_bit() {
    let mut memory = Memory::new(0x10_0000);
    let mut bios = BiosDevices::new();
    bios.initialize(&mut memory).unwrap();
    let mut regs = Registers::default();
    regs.set_bx(0xffaa);
    memory.put(0x449, &[1, 132, 1]);
    memory.put(0x462, &[2]);
    memory.put(0x487, &[0x83]);
    regs.set_ax(0x0f00);
    bios.dispatch_interrupt(0x10, &mut regs, &mut memory, 0)
        .unwrap();
    assert_eq!((regs.ax(), regs.bx()), (0x8481, 0x02aa));
    regs.set_bx(0);
    regs.es = 0x2000;
    regs.set_cx(2);
    for (ax, dl, control) in [(0x0083, 0, 0x83), (0x4f04, 1, 0x83), (0x0003, 0, 3)] {
        regs.set_ax(ax);
        regs.set_dl(dl);
        bios.dispatch_interrupt(0x10, &mut regs, &mut memory, 0)
            .unwrap();
        if ax == 0x4f04 {
            assert_eq!(regs.ax(), 0x004f);
        }
        assert_eq!(memory.0[0x487], control);
    }
    memory.put(0x487, &[5]);
    regs.set_ax(0x4f04);
    regs.set_dl(2);
    bios.dispatch_interrupt(0x10, &mut regs, &mut memory, 0)
        .unwrap();
    assert_eq!(regs.ax(), 0x004f);
    assert_eq!(memory.0[0x487], 0x85);
    regs.set_ax(0x0f00);
    bios.dispatch_interrupt(0x10, &mut regs, &mut memory, 0)
        .unwrap();
    assert_eq!(regs.ax(), 0x5083);
}
