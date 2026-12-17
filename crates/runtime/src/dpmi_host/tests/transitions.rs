use super::*;
use guest_core::io::{PortIo, PortWidth};

#[test]
fn version_reports_the_active_pair_of_virtual_controllers() {
    let (mut rt, mut s) = start();
    let mut installation_regs = Registers::default();
    installation_regs.set_ax(0x1687);
    assert!(installation(&mut installation_regs));
    assert_eq!(installation_regs.dx(), 0x100);
    for (port, vector, cascade) in [(0x20, 0x50, 4), (0xa0, 0x68, 2)] {
        rt.ports.write(port, PortWidth::Byte, 0x11).unwrap();
        for value in [vector, cascade, 1] {
            rt.ports.write(port + 1, PortWidth::Byte, value).unwrap();
        }
    }
    request(&mut rt, &mut s, 0x400).unwrap();
    assert_eq!(rt.cpu.regs.dx(), 0x5068);
    assert_eq!(rt.cpu.regs.ax(), installation_regs.dx());
    for ax in [4, 5, 0x700, 0x701, 0xa00, 0x7777] {
        assert_eq!(request(&mut rt, &mut s, ax), Err(0x8001));
    }
}

#[test]
fn virtual_interrupt_controls_report_the_previous_state() {
    let (mut rt, mut s) = start();
    rt.cpu.regs.eflags |= IF;
    for (call, prior, enabled) in [
        (0x900, 1, false),
        (0x902, 0, false),
        (0x901, 0, true),
        (0x902, 1, true),
    ] {
        request(&mut rt, &mut s, call).unwrap();
        assert_eq!(rt.cpu.regs.al(), prior);
        assert_eq!(rt.cpu.regs.eflags & IF != 0, enabled);
    }
}

#[test]
fn suspended_parent_callbacks_cannot_be_freed_by_the_child() {
    fn callback(rt: &mut Runtime, s: &mut Server) -> u16 {
        rt.cpu.regs.ds = rt.cpu.regs.cs;
        rt.cpu.regs.esi = 0x200;
        rt.cpu.regs.edi = 0x300;
        request(rt, s, 0x303).unwrap();
        rt.cpu.regs.dx()
    }
    let (mut rt, mut s) = start();
    let parent = callback(&mut rt, &mut s);
    start_client(&mut rt, &mut s);
    let child = callback(&mut rt, &mut s);
    assert_ne!(parent, child);
    rt.cpu.regs.set_dx(parent);
    assert_eq!(request(&mut rt, &mut s, 0x304), Err(0x8024));
    assert!(s.clients.iter().all(|c| c.callbacks[0].is_some()));
    rt.cpu.regs.set_dx(child);
    request(&mut rt, &mut s, 0x304).unwrap();
    assert_eq!(request(&mut rt, &mut s, 0x304), Err(0x8024));
    assert!(s.clients[0].callbacks[0].is_some());
}

#[test]
fn save_gate_and_raw_far_jumps_round_trip_with_bp_and_if_intact() {
    let mut code = entry(false);
    code.extend_from_slice(&[
        0xfa, 0xbd, 0x54, 0x12, // CLI, BP=1254h
        0x8c, 0x1e, 8, 3, 0x8c, 0x16, 10, 3, 0x8c, 0x0e, 12, 3, // save DS,SS,CS
        0xb8, 5, 3, 0xcd, 0x31, 0x89, 0x3e, 0, 3, 0x89, 0x36, 2, 3, 0xff, 0x1e, 0,
        3, // 0305h, CALL FAR
        0xb8, 6, 3, 0xcd, 0x31, 0x89, 0x3e, 0, 3, 0x89, 0x36, 2, 3, 0x89, 0x0e, 4, 3, 0x89, 0x1e,
        6, 3, // both switch pointers
        0xb8, 0, 0x10, 0x89, 0xc1, 0x89, 0xc2, 0xbb, 0, 0xf0, 0x89, 0xc6, 0xbf, 0, 2, 0xff, 0x2e,
        0, 3, // JMP FAR -> real
    ]);
    at(
        &mut code,
        0x200,
        &[
            0x45, 0xa1, 8, 3, 0x89, 0xc1, 0x8b, 0x16, 10, 3, 0xbb, 0, 0xf0, 0x8b, 0x36, 12, 3,
            0xbf, 0x30, 2, 0xff, 0x2e, 4, 3, // JMP FAR -> protected
        ],
    );
    at(
        &mut code,
        0x230,
        &[0xb8, 2, 9, 0xcd, 0x31, 0x01, 0xe8, 0xb4, 0x4c, 0xcd, 0x21],
    );
    let (_, host) = run(&code, 0x55);
    assert_eq!(host.calls, [(0x305, true), (0x306, true), (0x902, true)]);
}

#[test]
fn client_coprocessor_emulation_reflects_nm_and_can_restore_hardware() {
    let mut code = entry(false);
    code.extend_from_slice(&[
        0x0e, 0x59, 0xba, 0, 2, 0xbb, 7, 0, 0xb8, 3, 2, 0xcd, 0x31, 0xbb, 2, 0, 0xb8, 1, 0x0e,
        0xcd, 0x31, // enable #NM
        0x31, 0xf6, 0xdb, 0xe3, // FNINIT traps once
        0xbb, 1, 0, 0xb8, 1, 0x0e, 0xcd, 0x31, 0xdb, 0xe3, // physical x87 enabled
        0xb8, 0, 0x0e, 0xcd, 0x31, 0x01, 0xf0, 0xb4, 0x4c, 0xcd, 0x21,
    ]);
    at(
        &mut code,
        0x200,
        &[0x89, 0xe5, 0x83, 0x46, 6, 2, 0x46, 0xcb],
    );
    let (rt, _) = run(&code, 0x46);
    assert_eq!(rt.dpmi_statistics().unwrap().exceptions, 1);
}
