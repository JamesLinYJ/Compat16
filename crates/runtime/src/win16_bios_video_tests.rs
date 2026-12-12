//! NE guests report registers through the DOS version observer after the ROM IRET.
use super::{ExitHost, Kind, fixture_program};
use guest_core::{GuestMemory, PhysAddr};

const REPORT_BX: &[u8] = &[0xb8, 0x00, 0x30, 0xcd, 0x21];
const EXIT: &[u8] = &[0xb8, 0x25, 0x4c, 0xcd, 0x21];

#[test]
fn ne_video_page_switch_exposes_the_offscreen_cursor_and_text() {
    let code = [
        &[0x89, 0xe3][..], REPORT_BX,                        // SP before BIOS calls
        &[0xbb, 0x1e, 0x01, 0xba, 0x04, 0x03],               // page 1, attribute 1Eh, row 3, col 4
        &[0xb4, 0x02, 0xcd, 0x10],                           // set cursor
        &[0xb9, 0x01, 0x00, 0xb8, b'A', 0x09, 0xcd, 0x10],  // write one cell
        &[0xba, 0xff, 0xff, 0xb4, 0x03, 0xcd, 0x10],         // read cursor back into DX
        &[0x89, 0xd3], REPORT_BX,
        &[0xb8, 0x01, 0x05, 0xcd, 0x10],                     // display page 1
        &[0xbb, 0xaa, 0xff, 0xb8, 0x43, 0x06, 0x50, 0x9d],  // BX sentinel, CF/ZF/IF/DF set
        &[0xb4, 0x0f, 0xcd, 0x10, 0x50, 0x53, 0x9c, 0x5b, 0xfc],
        REPORT_BX, &[0x5b], REPORT_BX, &[0x5b], REPORT_BX,   // FLAGS, page/BL, columns/mode
        &[0xb7, 0x01, 0xb4, 0x08, 0xcd, 0x10, 0x89, 0xc3], // read cell on page 1
        REPORT_BX, &[0x89, 0xe3], REPORT_BX, EXIT,
    ].concat();
    let (mut runtime, _) = fixture_program(&code);
    let mut host = ExitHost { screens: Some(Vec::new()), ..Default::default() };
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
    assert_eq!((screen.cells[index].character, screen.cells[index].attribute), (b'A', 0x1e));
    assert_eq!(runtime.memory.read_u16(PhysAddr(0xb8000 + 2 * index as u32)).unwrap(), 0x0720);
}

#[test]
fn ne_video_pointer_services_require_selector_translation() {
    // AH=13h uses ES:BP, AX=1012h uses ES:DX, and AX=4F00h uses ES:DI.
    for ax in [0x1301_u16, 0x1012, 0x4f00] {
        let [lo, hi] = ax.to_le_bytes();
        let code = [
            &[0xb9, 1, 0, 0xbb, 0, 0, 0xba, 0, 0][..], // count one, page zero, origin
            &[0xb8, lo, hi, 0xcd, 0x10], EXIT,
        ].concat();
        let (mut runtime, owner) = fixture_program(&code);
        // A firmware fault triggers teardown before DOS can notify the host of exit.
        let mut host = ExitHost {
            exit_owner: Some(owner), screens: Some(Vec::new()), ..Default::default()
        };
        let error = runtime.run(&mut host, 64).unwrap_err();
        assert_eq!(error.kind(), Kind::CompatibilityGap, "AX={ax:04X}: {error}");
        assert!(host.screens.unwrap().is_empty());
        assert_eq!(host.terminal_dos_calls, 0);
    }
}
