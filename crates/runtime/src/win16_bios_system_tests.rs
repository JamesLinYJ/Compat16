//! Verify the register results after a Win16 guest returns through ROM IRET.
use super::{ExitHost, Kind, fixture_program};
use guest_core::{GuestMemory, PhysAddr};

// The exit host records BX at the DOS version call.
const REPORT_BX: &[u8] = &[0xb8, 0, 0x30, 0xcd, 0x21];
const EXIT: &[u8] = &[0xb8, 37, 0x4c, 0xcd, 0x21];

#[test]
fn ne_system_queries_read_guest_equipment_and_memory_and_return_carry() {
    let code = [
        &[0xcd, 0x11, 0x89, 0xc3][..],
        REPORT_BX, // report equipment word
        &[0xcd, 0x12, 0x89, 0xc3],
        REPORT_BX,                       // report conventional KiB
        &[0xf9, 0xb4, 0x88, 0xcd, 0x15], // STC before extended memory query
        &[0x50, 0x9c, 0x5b],
        REPORT_BX, // save AX and report FLAGS
        &[0x5b],
        REPORT_BX,
        EXIT,
    ]
    .concat();
    let (mut runtime, _) = fixture_program(&code);
    runtime.memory.write_u16(PhysAddr(0x410), 0x9621).unwrap();
    runtime.memory.write_u16(PhysAddr(0x413), 639).unwrap();
    let extended_kib = runtime.memory.len().saturating_sub(0x10_0000) / 1024;
    let mut host = ExitHost {
        screens: Some(Vec::new()),
        ..Default::default()
    };
    assert_eq!(runtime.run(&mut host, 120).unwrap(), 37);
    let [equipment, conventional, flags, extended] = host.callback_markers[..] else {
        panic!("missing system query result")
    };
    assert_eq!((equipment, conventional), (0x9621, 639));
    assert_eq!(flags & 1, 0);
    assert_eq!(u32::from(extended), extended_kib.min(u32::from(u16::MAX)));
    assert!(host.screens.unwrap().is_empty());
}

#[test]
fn ne_system_queries_do_not_expose_a_real_mode_memory_map_buffer() {
    // INT 15h/E820h uses ES:DI. The register-only bridge must not accept it.
    let code = [&[0xb8, 0x20, 0xe8, 0xcd, 0x15][..], EXIT].concat();
    let (mut runtime, owner) = fixture_program(&code);
    let mut host = ExitHost {
        exit_owner: Some(owner),
        ..Default::default()
    };
    let error = runtime.run(&mut host, 32).unwrap_err();
    assert_eq!(error.kind(), Kind::CompatibilityGap);
    assert_eq!(host.terminal_dos_calls, 0);
}
