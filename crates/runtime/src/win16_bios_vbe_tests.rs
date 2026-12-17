//! Execute INT 10h and its ROM IRET using protected buffers above 1 MiB.
use super::*;
use devices::video::ConsoleSnapshot;

const BASE: u32 = 0x70_0000;
const OK: u16 = 0x004f;
const FAIL: u16 = 0x014f;

fn call(
    runtime: &mut Runtime,
    [ax, bx, cx, dx]: [u16; 4],
    es: u16,
    di: u16,
    (returned_ax, returned_bx): (u16, u16),
) -> Vec<ConsoleSnapshot> {
    let mut expected = enter_video(runtime, ax, bx, cx, es, dx);
    runtime.cpu.regs.set_di(di);
    expected.set_di(di);
    expected.set_ax(returned_ax);
    expected.set_bx(returned_bx);
    let mut host = ExitHost {
        screens: Some(Vec::new()),
        ..Default::default()
    };
    return_from_video(runtime, expected, &mut host);
    host.screens.unwrap()
}

fn word(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap())
}

#[test]
fn ne_video_controller_embeds_dereferenceable_far_pointers_at_the_segment_end() {
    let (mut runtime, _) = fixture_program(&[0xcd, 0x10, 0x90]);
    let es = video_selector(&mut runtime, BASE, 0x10000, AccessRights::read_write());
    let alias = real_address(es, 0xff00);
    let decoy = runtime.memory.map_physical(alias, 256).unwrap().to_vec();
    runtime
        .memory
        .write(PhysAddr(0x60_ff00), &[0xce; 256])
        .unwrap();
    assert!(call(&mut runtime, [0x4f00, 3, 4, 5], es, 0xff00, (OK, 3)).is_empty());
    let block = runtime
        .memory
        .map_physical(PhysAddr(BASE + 0xff00), 256)
        .unwrap();
    assert_eq!(&block[..6], b"VESA\x02\x01");
    let selectors = &runtime.win16.as_ref().unwrap().selectors;
    for (field, displacement, expected) in [
        (6, 0xff40, &b"Emulated VGA\0"[..]),
        (
            14,
            0xff60,
            &b"\x01\x01\x03\x01\x05\x01\x11\x01\x14\x01\x17\x01\xff\xff"[..],
        ),
    ] {
        let (segment, offset) = (word(block, field + 2), word(block, field));
        assert_eq!((segment, offset), (es, displacement));
        let far = selectors
            .pointer_from_raw(Selector(segment), offset)
            .unwrap();
        let mut data = vec![0; expected.len()];
        selectors.read(&runtime.memory, far, &mut data).unwrap();
        assert_eq!(data, expected);
    }
    assert_eq!(
        runtime
            .memory
            .map_physical(PhysAddr(0x60_ff00), 256)
            .unwrap(),
        &[0xce; 256]
    );
    assert_eq!(runtime.memory.map_physical(alias, 256).unwrap(), decoy);

    call(&mut runtime, [0x4f01, 3, 0x111, 5], es, 0xff00, (OK, 3));
    let block = runtime
        .memory
        .map_physical(PhysAddr(BASE + 0xff00), 256)
        .unwrap();
    // WinASegment is a physical paragraph. WinFuncPtr is absent.
    assert_eq!((word(block, 8), &block[12..16]), (0xa000, &[0; 4][..]));
    assert_eq!(
        (word(block, 18), word(block, 20), block[25]),
        (640, 480, 16)
    );
}

#[test]
fn ne_video_functionality_returns_the_live_read_only_rom_alias() {
    let (mut runtime, _) = fixture_program(&[0xcd, 0x10, 0x90]);
    let es = video_selector(&mut runtime, BASE, 0x10000, AccessRights::read_write());
    runtime.memory.write_u16(PhysAddr(0x450), 0x0306).unwrap();
    call(&mut runtime, [0x1b00, 0, 0, 7], es, 0xffc0, (0x1b1b, 0));
    let block = runtime
        .memory
        .map_physical(PhysAddr(BASE + 0xffc0), 64)
        .unwrap();
    let state = runtime.win16.as_ref().unwrap();
    let rom = state
        .runtime_selector_aliases
        .bios_rom(&state.selectors)
        .unwrap();
    assert_eq!((word(block, 2), word(block, 0)), (rom.raw().0, 0x3000));
    assert_eq!((block[4], word(block, 5), word(block, 11)), (3, 80, 0x0306));
    let far = state
        .selectors
        .pointer_from_raw(Selector(word(block, 2)), word(block, 0))
        .unwrap();
    let mut actual = [0; 16];
    state
        .selectors
        .read(&runtime.memory, far, &mut actual)
        .unwrap();
    assert_eq!(actual, devices::vga::bios::functionality_table());
    assert!(
        state
            .selectors
            .translate(far, win16_abi::Access::Write, 1, &runtime.memory)
            .is_err()
    );

    // A replacement with identical geometry and raw selector is still stale.
    let state = runtime.win16.as_mut().unwrap();
    let replacement = state
        .selectors
        .rebind(
            rom,
            PhysAddr(0xf0000),
            0x10000,
            AccessRights::read_only(),
            &runtime.memory,
        )
        .unwrap();
    assert_eq!(replacement.raw(), rom.raw());
    assert_ne!(replacement.generation(), rom.generation());
    runtime.memory.write(PhysAddr(BASE), &[0xce; 64]).unwrap();
    enter_video(&mut runtime, 0x1b00, 0, 0, es, 0);
    runtime.cpu.regs.set_di(0);
    let error = runtime
        .intercept_win16_firmware_service(&mut ExitHost::default())
        .unwrap_err();
    assert_eq!(error.kind(), Kind::GuestFault);
    assert_eq!(
        runtime.memory.map_physical(PhysAddr(BASE), 64).unwrap(),
        &[0xce; 64]
    );
}

#[test]
fn ne_video_invalid_probes_and_empty_state_requests_never_touch_null_es() {
    let (mut runtime, _) = fixture_program(&[0xcd, 0x10, 0x90]);
    for (ax, cx, dx, returned) in [
        (0x1b00, 0, 0, 0x1b00),
        (0x4f01, 1, 0, FAIL),
        (0x4f09, 1, 0, FAIL),
        (0x4f04, 16, 1, FAIL),
        (0x4f04, 1, 3, FAIL),
        (0x4f04, 0, 1, OK),
        (0x4f04, 0, 2, OK),
    ] {
        assert!(
            call(
                &mut runtime,
                [ax, 0xffff, cx, dx],
                0,
                0xffff,
                (returned, 0xffff)
            )
            .is_empty()
        );
    }
}

#[test]
fn ne_video_state_restore_validates_the_saved_image_even_for_a_subset() {
    let (mut runtime, _) = fixture_program(&[0xcd, 0x10, 0x90]);
    let es = video_selector(&mut runtime, BASE, 0x10000, AccessRights::read_write());
    let bx = 0xfc40; // 15 blocks of 64 bytes, ending at FFFFh.
    let address = PhysAddr(BASE + u32::from(bx));
    assert!(call(&mut runtime, [0x4f04, 7, 7, 0], 0, 0, (OK, 15)).is_empty());
    call(&mut runtime, [0x0200, 0, 0, 0x0304], 0, 0, (0x0200, 0));
    assert!(call(&mut runtime, [0x4f04, bx, 7, 1], es, 0, (OK, bx)).is_empty());
    assert_eq!(runtime.memory.map_physical(address, 4).unwrap(), b"NTVB");
    call(&mut runtime, [0x0200, 0, 0, 0x0506], 0, 0, (0x0200, 0));
    let source = video_selector(&mut runtime, BASE, 0x10000, AccessRights::read_only());
    let screens = call(&mut runtime, [0x4f04, bx, 7, 2], source, 0, (OK, bx));
    let screen = screens.last().unwrap();
    assert_eq!((screen.cursor_column, screen.cursor_row), (4, 3));
    assert_eq!(runtime.memory.read_u16(PhysAddr(0x450)).unwrap(), 0x0304);

    // Even a smaller DAC-only request needs the complete saved image.
    let short = video_selector(&mut runtime, BASE, 0xffff, AccessRights::read_only());
    enter_video(&mut runtime, 0x4f04, bx, 4, short, 2);
    let generation = runtime.devices.video.vga().generation();
    let pending = runtime.cpu.regs.clone();
    let error = runtime
        .intercept_win16_firmware_service(&mut ExitHost::default())
        .unwrap_err();
    assert_eq!(error.kind(), Kind::GuestFault);
    assert_eq!(runtime.cpu.regs, pending);
    assert_eq!(runtime.devices.video.vga().generation(), generation);
    // An accessible but malformed header instead reports VBE failure.
    runtime.memory.write_u8(address, 0).unwrap();
    runtime.cpu.regs.es = es;
    assert!(
        runtime
            .intercept_win16_firmware_service(&mut ExitHost::default())
            .unwrap()
            .is_some()
    );
    assert_eq!(runtime.cpu.regs.ax(), FAIL);
    assert_eq!(runtime.devices.video.vga().generation(), generation);
}

#[test]
fn ne_video_truncated_table_and_state_saves_leave_all_destination_bytes_untouched() {
    let (mut runtime, _) = fixture_program(&[0xcd, 0x10, 0x90]);
    let es = video_selector(&mut runtime, BASE, 0x20000, AccessRights::read_write());
    let guard = PhysAddr(BASE + 0xfc00);
    runtime.memory.write(guard, &[0xe7; 1025]).unwrap();
    enter_video(&mut runtime, 0x1b00, 0, 0, es, 0);
    for (ax, bx, cx, di) in [
        (0x1b00, 0, 0, 0xffc1),
        (0x4f00, 0, 0, 0xff01),
        (0x4f01, 0, 0x101, 0xff01),
        (0x4f04, 0xfc41, 7, 0),
    ] {
        runtime.cpu.regs.set_ax(ax);
        runtime.cpu.regs.set_bx(bx);
        runtime.cpu.regs.set_cx(cx);
        runtime.cpu.regs.set_di(di);
        runtime.cpu.regs.set_dx(1);
        let pending = runtime.cpu.regs.clone();
        let error = runtime
            .intercept_win16_firmware_service(&mut ExitHost::default())
            .unwrap_err();
        assert_eq!(error.kind(), Kind::GuestFault, "AX={ax:04X}: {error}");
        assert_eq!(runtime.cpu.regs, pending);
        assert_eq!(
            runtime.memory.map_physical(guard, 1025).unwrap(),
            &[0xe7; 1025]
        );
    }
}
