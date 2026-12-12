//! A guest INT 3 must resume after KERNEL.203, not inside its service gate.

use super::*;
use guest_core::Selector;

fn fixture(install_handler: bool) -> (Runtime, ExitHost) {
    let mut image = super::super::super::test_support::tiny_ne_executable();
    let code = [
        0x31, 0xdb, 0x89, 0xe5, // xor bx,bx (handler count), mov bp,sp
        0x9a, 0xff, 0xff, 0, 0, // call far KERNEL.DebugBreak
        0x39, 0xec, 0x75, 6, // cmp sp,bp, jne bad_stack
        0x89, 0xd8, 0xb4, 0x4c, 0xcd, 0x21, // exit with the count in BL
        0xb8, 0xff, 0x4c, 0xcd, 0x21, // bad_stack: exit 255
        0x43, 0xcf, // INT 3 handler: inc bx, iret
    ];
    let size = u16::try_from(code.len()).unwrap();
    image.resize(0x200, 0);
    for (offset, value) in [
        (0x44, 0x5a), // entry table after the import name
        (0x5e, 1),    // one module reference at 0x91
        (0x6a, 0x53), // import names
        (0x80, 1),
        (0x82, size),
        (0x84, 0x100), // relocations
        (0x86, size),
    ] {
        image[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    }
    image[0x93..0x9a].copy_from_slice(b"\x06KERNEL");
    image.extend(code);
    image.extend([1, 0, 3, 1, 5, 0, 1, 0, 203, 0]); // imported far pointer at CS:5

    let mut runtime = Runtime::load(&image, &[], br"C:\BREAK.NE").unwrap();
    let state = runtime.win16.as_mut().unwrap();
    let owner = state.tasks.current().unwrap();
    state
        .kernel_file_system
        .seed_owner(
            owner,
            Win16CanonicalPath {
                drive: 2,
                components: Vec::new(),
            },
        )
        .unwrap();
    let handler = install_handler.then(|| {
        state
            .selectors
            .pointer_from_raw(Selector(runtime.cpu.regs.cs), size - 2)
            .unwrap()
    });
    state.protected_dos_vectors.insert(3, handler);
    (
        runtime,
        ExitHost {
            exit_owner: Some(owner),
            ..Default::default()
        },
    )
}

#[test]
fn debug_break_iret_resumes_the_far_caller_once_with_its_original_stack() {
    let (mut runtime, mut host) = fixture(true);
    assert_eq!(runtime.run(&mut host, 64).unwrap(), 1);
    assert_eq!(host.exits, [1]);
}

#[test]
fn debug_break_missing_handler_releases_the_gate_before_reporting_the_gap() {
    let (mut runtime, mut host) = fixture(false);
    let cs = runtime.cpu.regs.cs;
    let sp = runtime.cpu.regs.sp();
    let failure = runtime.run_win16_inner(&mut host, 64).unwrap_err();
    assert_eq!(failure.kind(), Kind::CompatibilityGap);
    assert!(
        failure
            .to_string()
            .contains("interrupt 03h has no configured guest handler")
    );
    let state = runtime.win16.as_ref().unwrap();
    assert!(state.legacy_cpu_frames.is_empty());
    assert!(state.interrupt_returns.is_empty());
    let regs = &runtime.cpu.regs;
    assert_eq!((regs.cs, regs.ip(), regs.sp()), (cs, 9, sp));
    assert!(host.exits.is_empty());
}
