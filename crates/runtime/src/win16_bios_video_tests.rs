//! NE guests report registers through the DOS version observer after the ROM IRET.
use super::{ExitHost, Kind, fixture_program};
use crate::Runtime;
use guest_core::{GuestMemory, PhysAddr, Registers, Selector, io::NoPorts, real_address};
use win16_abi::AccessRights;

#[path = "win16_bios_vbe_tests.rs"]
mod vbe_tests;

const REPORT_BX: &[u8] = &[0xb8, 0x00, 0x30, 0xcd, 0x21];
const EXIT: &[u8] = &[0xb8, 0x25, 0x4c, 0xcd, 0x21];

#[test]
fn ne_video_page_switch_exposes_the_offscreen_cursor_and_text() {
    let code = [
        &[0x89, 0xe3][..],
        REPORT_BX,                                         // SP before BIOS calls
        &[0xbb, 0x1e, 0x01, 0xba, 0x04, 0x03],             // page 1, attribute 1Eh, row 3, col 4
        &[0xb4, 0x02, 0xcd, 0x10],                         // set cursor
        &[0xb9, 0x01, 0x00, 0xb8, b'A', 0x09, 0xcd, 0x10], // write one cell
        &[0xba, 0xff, 0xff, 0xb4, 0x03, 0xcd, 0x10],       // read cursor back into DX
        &[0x89, 0xd3],
        REPORT_BX,
        &[0xb8, 0x01, 0x05, 0xcd, 0x10], // display page 1
        &[0xbb, 0xaa, 0xff, 0xb8, 0x43, 0x06, 0x50, 0x9d], // BX sentinel, CF/ZF/IF/DF set
        &[0xb4, 0x0f, 0xcd, 0x10, 0x50, 0x53, 0x9c, 0x5b, 0xfc],
        REPORT_BX,
        &[0x5b],
        REPORT_BX,
        &[0x5b],
        REPORT_BX,                                         // FLAGS, page/BL, columns/mode
        &[0xb7, 0x01, 0xb4, 0x08, 0xcd, 0x10, 0x89, 0xc3], // read cell on page 1
        REPORT_BX,
        &[0x89, 0xe3],
        REPORT_BX,
        EXIT,
    ]
    .concat();
    let (mut runtime, _) = fixture_program(&code);
    let mut host = ExitHost {
        screens: Some(Vec::new()),
        ..Default::default()
    };
    assert_eq!(runtime.run(&mut host, 240).unwrap(), 37);
    let [sp_before, cursor, flags, page, mode, cell, sp_after] = host.callback_markers[..] else {
        panic!("guest did not reach all video returns")
    };
    assert_eq!(sp_before, sp_after);
    assert_eq!(flags & 0x0641, 0x0641);
    assert_eq!((cursor, page, mode, cell), (0x0304, 0x01aa, 0x5003, 0x1e41));
    assert_eq!(runtime.memory.read_u16(PhysAddr(0x452)).unwrap(), cursor);
    assert_eq!(runtime.memory.read_u8(PhysAddr(0x462)).unwrap(), 1);
    assert_eq!(runtime.memory.read_u16(PhysAddr(0x44e)).unwrap(), 0x1000);
    let index = 3 * 80 + 4;
    let screens = host.screens.unwrap();
    let screen = screens.last().expect("page change must display its text");
    assert_eq!((screen.cursor_column, screen.cursor_row), (4, 3));
    assert_eq!(
        (screen.cells[index].character, screen.cells[index].attribute),
        (b'A', 0x1e)
    );
    assert_eq!(
        runtime
            .memory
            .read_u16(PhysAddr(0xb8000 + 2 * index as u32))
            .unwrap(),
        0x0720
    );
}

#[test]
fn ne_video_table_writes_reject_a_readable_code_selector() {
    for ax in [0x1b00_u16, 0x4f00, 0x4f01] {
        let [lo, hi] = ax.to_le_bytes();
        let mut code = [
            &[0x0e, 0x07, 0xbf, 0, 0][..], // ES:DI = CS:0, readable but not writable
            &[0xb9, 1, 1, 0xbb, 0, 0],     // supported mode 101h and BX=0
            &[0xb8, lo, hi, 0xcd, 0x10],
            EXIT,
        ]
        .concat();
        code.resize(256, 0x90);
        let (mut runtime, owner) = fixture_program(&code);
        // A firmware fault triggers teardown before DOS can notify the host of exit.
        let mut host = ExitHost {
            exit_owner: Some(owner),
            screens: Some(Vec::new()),
            ..Default::default()
        };
        let error = runtime.run(&mut host, 64).unwrap_err();
        assert_eq!(error.kind(), Kind::GuestFault, "AX={ax:04X}: {error}");
        assert!(host.screens.unwrap().is_empty());
        assert_eq!(host.terminal_dos_calls, 0);
    }
}

fn string_program(mode: u8, count: u16, text: &[u8]) -> Vec<u8> {
    let [lo, hi] = count.to_le_bytes();
    let mut code = [
        &[0x0e, 0x07, 0xbd, 0, 0][..], // ES:BP = CS:trailing string
        &[0xbb, 0x2f, 0, 0xb9, lo, hi, 0xba, 3, 1], // attribute 2Fh, row 1, column 3
        &[0xb8, mode, 0x13, 0xf9, 0xcd, 0x10], // STC, write string
        &[0x9c, 0x5b],
        REPORT_BX,
        &[0x89, 0xeb],
        REPORT_BX, // FLAGS, BP
        &[0xb7, 0, 0xb4, 3, 0xcd, 0x10, 0x89, 0xd3],
        REPORT_BX,
        EXIT,
    ]
    .concat();
    let offset = u16::try_from(code.len()).unwrap();
    code[3..5].copy_from_slice(&offset.to_le_bytes());
    code.extend_from_slice(text);
    code
}

#[test]
fn ne_video_string_reads_through_the_final_selector_byte_in_all_four_modes() {
    for mode in 0..4 {
        let text = if mode & 2 == 0 {
            &b"A\nBC"[..]
        } else {
            &b"A\x1e\n\x08B\x3cC\x4d"[..]
        };
        let code = string_program(mode, 4, text);
        let offset = (code.len() - text.len()) as u16;
        let (mut runtime, _) = fixture_program(&code);
        let mut host = ExitHost {
            screens: Some(Vec::new()),
            ..Default::default()
        };
        assert_eq!(runtime.run(&mut host, 120).unwrap(), 37);
        let [flags, bp, cursor] = host.callback_markers[..] else {
            panic!("missing string results")
        };
        let expected = if mode & 1 == 0 { 0 } else { 0x0206 };
        assert_eq!((flags & 1, bp, cursor), (1, offset, expected));
        assert_eq!(runtime.memory.read_u16(PhysAddr(0x450)).unwrap(), cursor);
        let screens = host.screens.unwrap();
        let screen = screens.last().expect("write must reach the visible page");
        assert_eq!(
            u16::from_le_bytes([screen.cursor_column, screen.cursor_row]),
            cursor
        );
        for (index, ch, attr) in [(83, b'A', 0x1e), (164, b'B', 0x3c), (165, b'C', 0x4d)] {
            let cell = screen.cells[index];
            let color = if mode & 2 == 0 { 0x2f } else { attr };
            assert_eq!((cell.character, cell.attribute), (ch, color), "mode {mode}");
            let word = runtime
                .memory
                .read_u16(PhysAddr(0xb8000 + 2 * index as u32))
                .unwrap();
            assert_eq!(word, u16::from_le_bytes([ch, color]));
        }
    }
}

#[test]
fn ne_video_string_truncated_attribute_faults_before_the_first_cell_or_cursor() {
    let code = string_program(3, 2, b"A\x1eB");
    let (mut runtime, owner) = fixture_program(&code);
    let mut host = ExitHost {
        exit_owner: Some(owner),
        screens: Some(Vec::new()),
        ..Default::default()
    };
    let error = runtime.run(&mut host, 64).unwrap_err();
    assert_eq!(error.kind(), Kind::GuestFault, "{error}");
    assert_eq!(
        runtime.memory.read_u16(PhysAddr(0xb8000 + 83 * 2)).unwrap(),
        0x0720
    );
    assert_eq!(runtime.memory.read_u16(PhysAddr(0x450)).unwrap(), 0);
    assert!(host.screens.unwrap().is_empty());
    assert_eq!(host.terminal_dos_calls, 0);
}

#[test]
fn ne_video_string_no_input_does_not_dereference_es_bp() {
    // The offset is outside CS. Page FFh ignores even a large nonempty
    // string. Page zero with CX=0 still honors AL bit zero.
    let code = [
        &[
            0x0e, 0x07, 0xbd, 0xff, 0xff, 0xbb, 7, 0xff, 0xb9, 0xff, 0xff,
        ][..],
        &[0xba, 6, 4, 0xb8, 3, 0x13, 0xcd, 0x10],
        &[0xb7, 0, 0xb9, 0, 0, 0xcd, 0x10],
        EXIT,
    ]
    .concat();
    let (mut runtime, _) = fixture_program(&code);
    let mut host = ExitHost {
        screens: Some(Vec::new()),
        ..Default::default()
    };
    assert_eq!(runtime.run(&mut host, 64).unwrap(), 37);
    assert_eq!(runtime.memory.read_u16(PhysAddr(0x450)).unwrap(), 0x0406);
    let screen = host.screens.unwrap().pop().unwrap();
    assert!(
        screen
            .cells
            .iter()
            .all(|cell| cell.character == b' ' && cell.attribute == 7)
    );
}

fn video_selector(runtime: &mut Runtime, base: u32, size: u32, rights: AccessRights) -> u16 {
    runtime
        .win16
        .as_mut()
        .unwrap()
        .selectors
        .alloc_block(PhysAddr(base), size, rights, &runtime.memory)
        .unwrap()
        .raw()
        .0
}

fn enter_video(runtime: &mut Runtime, ax: u16, bx: u16, cx: u16, es: u16, dx: u16) -> Registers {
    let mut expected = Registers {
        eax: 0xaabb_0000 | u32::from(ax),
        ebx: 0xbbbb_0000 | u32::from(bx),
        ecx: 0xcccc_0000 | u32::from(cx),
        edx: 0xdddd_0000 | u32::from(dx),
        esi: 0x5151_2323,
        edi: 0x6161_2424,
        esp: 0x7777_0080,
        ebp: 0x8181_2571,
        eip: 0,
        eflags: 0xed7,
        es,
        ..runtime.cpu.regs.clone()
    };
    runtime.cpu.regs = expected.clone();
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
        x86_cpu::StepOutcome::Interrupt(0x10)
    );
    state
        .begin_software_interrupt(0x10, &mut runtime.cpu, &mut runtime.memory)
        .unwrap();
    expected.set_ip(2);
    expected
}

fn palette_call(runtime: &mut Runtime, ax: u16, bx: u16, cx: u16, es: u16, dx: u16) {
    let expected = enter_video(runtime, ax, bx, cx, es, dx);
    return_from_video(runtime, expected, &mut ExitHost::default());
}

fn return_from_video(runtime: &mut Runtime, expected: Registers, host: &mut ExitHost) {
    // A chaining hook can clear live CF after pushing FLAGS. These calls
    // return no status flags, so IRET must still restore the saved CF.
    runtime.cpu.regs.set_carry(false);
    runtime.memory.set_a20_enabled(false).unwrap();
    assert_eq!(
        runtime.intercept_win16_firmware_service(host).unwrap(),
        Some((0x10, dos_kernel::DosAction::Continue))
    );
    runtime.memory.set_a20_enabled(true).unwrap();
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
fn ne_video_palette_tables_use_protected_addresses_and_preserve_registers_on_iret() {
    let (mut runtime, _) = fixture_program(&[0xcd, 0x10, 0x90]);
    let source = video_selector(&mut runtime, 0x70_0000, 0x1_0000, AccessRights::read_only());
    let target = video_selector(&mut runtime, 0x71_0000, 0x31, AccessRights::read_write());
    let attributes = std::array::from_fn::<_, 17, _>(|i| 0xc0 | i as u8);
    runtime
        .memory
        .write(PhysAddr(0x70_ffef), &attributes)
        .unwrap();
    runtime
        .memory
        .write(PhysAddr(0x71_001f), &[0xaa; 19])
        .unwrap();
    let alias = real_address(target, 0x20);
    let original = runtime.memory.map_physical(alias, 17).unwrap().to_vec();
    // The 17th byte is overscan. BX/CX do not constrain either attribute call.
    palette_call(&mut runtime, 0x1002, 0xffff, 0, source, 0xffef);
    palette_call(&mut runtime, 0x1009, 0xffff, 0xffff, target, 0x20);
    assert_eq!(
        runtime
            .memory
            .map_physical(PhysAddr(0x71_0020), 17)
            .unwrap(),
        attributes.map(|value| value & 63)
    );
    assert_eq!(runtime.memory.read_u8(PhysAddr(0x71_001f)).unwrap(), 0xaa);
    assert_eq!(runtime.memory.read_u8(PhysAddr(0x71_0031)).unwrap(), 0xaa);

    // DAC index wraps from 255 to 0, but the six-byte memory span ends at FFFFh.
    runtime
        .memory
        .write(PhysAddr(0x70_fffa), &[0xff, 0x42, 0x81, 0x01, 0xc0, 0x7f])
        .unwrap();
    palette_call(&mut runtime, 0x1012, 255, 2, source, 0xfffa);
    palette_call(&mut runtime, 0x1017, 255, 2, target, 0x20);
    assert_eq!(
        runtime.memory.map_physical(PhysAddr(0x71_0020), 7).unwrap(),
        &[63, 2, 1, 1, 0, 63, 6]
    );
    palette_call(&mut runtime, 0x1017, 0, 1, target, 0x2e);
    assert_eq!(
        runtime.memory.map_physical(PhysAddr(0x71_002e), 3).unwrap(),
        &[1, 0, 63]
    );
    assert_eq!(runtime.memory.map_physical(alias, 17).unwrap(), original);
}

#[test]
fn ne_video_dac_noops_never_resolve_es() {
    let (mut runtime, _) = fixture_program(&[0xcd, 0x10, 0x90]);
    let before = runtime.devices.video.vga().generation();
    for ax in [0x1012, 0x1017] {
        palette_call(&mut runtime, ax, 255, 0, 0, 0xffff);
        palette_call(&mut runtime, ax, 256, 0xffff, 0, 0xffff);
    }
    assert_eq!(runtime.devices.video.vga().generation(), before);
}

#[test]
fn ne_video_palette_faults_leave_table_memory_vga_and_frame_untouched() {
    let (mut runtime, _) = fixture_program(&[0xcd, 0x10, 0x90]);
    let short = video_selector(&mut runtime, 0x70_0000, 16, AccessRights::read_write());
    let tiled = video_selector(
        &mut runtime,
        0x70_0000,
        0x2_0000,
        AccessRights::read_write(),
    );
    let read_only = video_selector(&mut runtime, 0x70_0000, 17, AccessRights::read_only());
    let no_read = video_selector(
        &mut runtime,
        0x70_0000,
        17,
        AccessRights::new(false, false, true),
    );
    runtime
        .memory
        .write(PhysAddr(0x70_0000), &[0xaa; 17])
        .unwrap();
    runtime
        .memory
        .write(PhysAddr(0x70_fffb), &[0xbb; 6])
        .unwrap();
    enter_video(&mut runtime, 0x1002, 0, 2, short, 0);
    let state = runtime.win16.as_ref().unwrap();
    let stack = state
        .selectors
        .pointer_from_raw(Selector(runtime.cpu.regs.ss), runtime.cpu.regs.sp())
        .unwrap();
    let frame = state
        .selectors
        .translate(stack, win16_abi::Access::Read, 6, &runtime.memory)
        .unwrap();
    let saved = runtime.memory.map_physical(frame, 6).unwrap().to_vec();
    let generation = runtime.devices.video.vga().generation();
    for (ax, es, dx, cx) in [
        (0x1002, short, 0, 0),
        (0x1009, short, 0, 0),
        (0x1012, tiled, 0xfffb, 2),
        (0x1017, tiled, 0xfffb, 2),
        (0x1012, tiled, 0, 0xffff),
        (0x1017, tiled, 0, 0xffff),
        (0x1002, no_read, 0, 1),
        (0x1009, read_only, 0, 1),
        (0x1012, no_read, 0, 1),
        (0x1017, read_only, 0, 1),
        (0x1012, 0, 0, 1),
        (0x1017, 0, 0, 1),
    ] {
        runtime.cpu.regs.set_ax(ax);
        runtime.cpu.regs.es = es;
        runtime.cpu.regs.set_dx(dx);
        runtime.cpu.regs.set_cx(cx);
        let before = runtime.cpu.regs.clone();
        let error = runtime
            .intercept_win16_firmware_service(&mut ExitHost::default())
            .unwrap_err();
        assert_eq!(error.kind(), Kind::GuestFault, "AX={ax:04X}: {error}");
        assert_eq!(runtime.cpu.regs, before);
        assert_eq!(runtime.devices.video.vga().generation(), generation);
        assert_eq!(
            runtime
                .memory
                .map_physical(PhysAddr(0x70_0000), 17)
                .unwrap(),
            &[0xaa; 17]
        );
        assert_eq!(
            runtime.memory.map_physical(PhysAddr(0x70_fffb), 6).unwrap(),
            &[0xbb; 6]
        );
        assert_eq!(runtime.memory.map_physical(frame, 6).unwrap(), saved);
    }

    // Even a valid palette cannot take effect if a chained caller supplies
    // just five bytes of the required six-byte return frame.
    runtime.cpu.regs.ss = short;
    runtime.cpu.regs.set_sp(11);
    runtime.cpu.regs.set_ax(0x1002);
    runtime.cpu.regs.es = read_only;
    runtime.cpu.regs.set_dx(0);
    let error = runtime
        .intercept_win16_firmware_service(&mut ExitHost::default())
        .unwrap_err();
    assert_eq!(error.kind(), Kind::GuestFault);
    assert_eq!(runtime.devices.video.vga().generation(), generation);
}
