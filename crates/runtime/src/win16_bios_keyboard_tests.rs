//! Win16 NE guests call the installed BIOS vector, execute its protected
//! IRET, and report their own AX/FLAGS through the ordinary DOS entry.
use super::{ExitHost, fixture_program};
use devices::keyboard::KeyStroke;
use guest_core::{GuestMemory, PhysAddr};

#[derive(Default)]
pub(super) struct KeyboardInput {
    polled_key: Option<KeyStroke>,
    blocking_key: Option<KeyStroke>,
    polls: usize,
    reads: usize,
}

impl KeyboardInput {
    pub(super) fn read(&mut self) -> KeyStroke {
        self.reads += 1;
        self.blocking_key
            .take()
            .expect("unexpected blocking keyboard read")
    }

    pub(super) fn poll(&mut self) -> Option<KeyStroke> {
        self.polls += 1;
        self.polled_key.take()
    }
}

const KEY_H: KeyStroke = KeyStroke {
    ascii: b'H',
    scan: 0x23,
};
const KEY_B: KeyStroke = KeyStroke {
    ascii: b'B',
    scan: 0x30,
};

// The exit fixture observes BX at the DOS version query. The guest captures
// its registers *after* INT 16h returned through the protected IRET.
const REPORT_BX: &[u8] = &[0xb8, 0x00, 0x30, 0xcd, 0x21];
const AX_TO_BX: &[u8] = &[0x89, 0xc3];
const EXIT: &[u8] = &[0xb8, 0x25, 0x4c, 0xcd, 0x21];

#[test]
fn ne_shift_queries_read_the_shared_bda_without_consuming_host_input() {
    let code = [
        &[0xb8, 0xa5, 0x02, 0xcd, 0x16][..],
        AX_TO_BX,
        REPORT_BX,
        &[0xb4, 0x12, 0xcd, 0x16],
        AX_TO_BX,
        REPORT_BX,
        EXIT,
    ]
    .concat();
    let (mut runtime, _) = fixture_program(&code);
    for (address, value) in [(0x417, 0x52), (0x418, 0x73), (0x496, 0x0c)] {
        runtime.memory.write_u8(PhysAddr(address), value).unwrap();
    }
    let mut host = ExitHost {
        keyboard: Some(KeyboardInput {
            polled_key: Some(KEY_H),
            ..Default::default()
        }),
        ..Default::default()
    };
    assert_eq!(runtime.run(&mut host, 128).unwrap(), 37);
    assert_eq!(host.callback_markers, [0x0252, 0x7f52]);
    let keyboard = host.keyboard.unwrap();
    assert_eq!(
        (keyboard.polls, keyboard.reads, keyboard.polled_key),
        (0, 0, Some(KEY_H))
    );
}

#[test]
fn ne_store_peek_and_read_preserve_the_raw_word_and_interrupt_frame() {
    let code = [
        &[0x89, 0xe3][..],
        REPORT_BX,                                         // mov bx,sp
        &[0xb9, 0xe0, 0x4b, 0xb8, 0xa5, 0x05, 0xcd, 0x16], // CX=4BE0h, AX=05A5h
        AX_TO_BX,
        REPORT_BX,
        &[0xb8, 0x43, 0x06, 0x50, 0x9d], // CF,ZF,IF,DF set
        &[0xb4, 0x01, 0xcd, 0x16, 0x50, 0x9c, 0x5b, 0xfc], // save AX, PUSHF/POP BX, CLD
        REPORT_BX,
        &[0x5b],
        REPORT_BX, // report classic flags and AX
        &[0xb4, 0x11, 0xcd, 0x16],
        AX_TO_BX,
        REPORT_BX,
        &[0xb4, 0x10, 0xcd, 0x16],
        AX_TO_BX,
        REPORT_BX,
        &[0x89, 0xe3],
        REPORT_BX,
        EXIT,
    ]
    .concat();
    let (mut runtime, _) = fixture_program(&code);
    let mut host = ExitHost {
        keyboard: Some(KeyboardInput {
            polled_key: Some(KEY_H),
            ..Default::default()
        }),
        ..Default::default()
    };
    assert_eq!(runtime.run(&mut host, 180).unwrap(), 37);
    let [
        sp_before,
        stored,
        flags,
        classic,
        enhanced_peek,
        enhanced_read,
        sp_after,
    ] = host.callback_markers[..]
    else {
        panic!("guest did not reach all BIOS returns")
    };
    assert_eq!(sp_after, sp_before);
    assert_eq!(stored, 0x0500);
    assert_eq!(flags & 0x0641, 0x0601); // clear ZF; preserve CF, IF and DF
    assert_eq!(
        (classic, enhanced_peek, enhanced_read),
        (0x4b00, 0x4be0, 0x4be0)
    );
    for addr in [0x41a, 0x41c] {
        assert_eq!(runtime.memory.read_u16(PhysAddr(addr)).unwrap(), 0x20);
    }
    let keyboard = host.keyboard.unwrap();
    assert_eq!(
        (keyboard.polls, keyboard.reads, keyboard.polled_key),
        (0, 0, Some(KEY_H))
    );
}

#[test]
fn ne_keyboard_polls_only_when_empty_and_waits_only_on_a_blocking_call() {
    let code = [
        &[0xb4, 0x11, 0xcd, 0x16][..],
        AX_TO_BX,
        REPORT_BX, // poll and peek H
        &[0xb4, 0x10, 0xcd, 0x16],
        AX_TO_BX,
        REPORT_BX, // consume the same H
        &[0xb4, 0x00, 0xcd, 0x16],
        AX_TO_BX,
        REPORT_BX,                                   // poll empty, wait for B
        &[0xb8, 0x03, 0x06, 0x50, 0x9d],             // CF,IF,DF set; ZF clear
        &[0xb4, 0x01, 0xcd, 0x16, 0x9c, 0x5b, 0xfc], // empty peek, save flags, CLD
        REPORT_BX,
        EXIT,
    ]
    .concat();
    let (mut runtime, _) = fixture_program(&code);
    let mut host = ExitHost {
        keyboard: Some(KeyboardInput {
            polled_key: Some(KEY_H),
            blocking_key: Some(KEY_B),
            ..Default::default()
        }),
        ..Default::default()
    };
    assert_eq!(runtime.run(&mut host, 160).unwrap(), 37);
    let [peek, read, waited, flags] = host.callback_markers[..] else {
        panic!("guest did not return from all four queries")
    };
    assert_eq!((peek, read, waited), (0x2348, 0x2348, 0x3042));
    assert_eq!(flags & 0x0641, 0x0641); // empty query sets ZF and restores caller control flags
    let keyboard = host.keyboard.unwrap();
    assert_eq!((keyboard.polls, keyboard.reads), (3, 1));
}
