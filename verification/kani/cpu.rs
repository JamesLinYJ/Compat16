//! Kani checks the production interpreter. Use architectural masks and
//! independent fixed-width expressions in the reference calculations.
use guest_core::Registers;

#[path = "cpu/adjust.rs"]
mod adjust;
#[path = "cpu/alu.rs"]
mod alu;
#[path = "cpu/instruction.rs"]
mod instruction;
#[path = "cpu/registers.rs"]
mod register_proofs;
#[path = "cpu/shifts.rs"]
mod shifts;
#[path = "cpu/wide.rs"]
mod wide;

fn registers() -> Registers {
    Registers {
        eax: kani::any(),
        ecx: kani::any(),
        edx: kani::any(),
        ebx: kani::any(),
        esp: kani::any(),
        ebp: kani::any(),
        esi: kani::any(),
        edi: kani::any(),
        eip: kani::any(),
        eflags: kani::any(),
        cs: kani::any(),
        ds: kani::any(),
        ss: kani::any(),
        es: kani::any(),
        fs: kani::any(),
        gs: kani::any(),
    }
}

fn mask(bytes: u8) -> u32 {
    match bytes {
        1 => 0xff,
        2 => 0xffff,
        4 => 0xffff_ffff,
        _ => unreachable!(),
    }
}

fn signed(x: u32, bytes: u8) -> i64 {
    match bytes {
        1 => i64::from(x as i8),
        2 => i64::from(x as i16),
        4 => i64::from(x as i32),
        _ => unreachable!(),
    }
}

fn bit(x: u32, index: u32) -> bool {
    (x >> index) & 1 == 1
}

fn even_low_byte(x: u32) -> bool {
    let a = x ^ (x >> 4);
    let b = a ^ (a >> 2);
    (b ^ (b >> 1)) & 1 == 0
}

fn szp(x: u32, bytes: u8) -> u32 {
    let truncated = x & mask(bytes);
    (u32::from(even_low_byte(x)) << 2)
        | (u32::from(truncated == 0) << 6)
        | (u32::from(signed(truncated, bytes) < 0) << 7)
}

fn merge(old: u32, change: u32, value: u32) -> u32 {
    (old ^ ((old ^ value) & change)) | 2
}

#[kani::proof]
fn eflags_selected_bits() {
    let mut regs = registers();
    let mut expected = regs.clone();
    let change = kani::any();
    let value = kani::any();
    crate::apply_flags(&mut regs, change, value);
    expected.eflags = merge(expected.eflags, change, value);
    assert!(regs == expected);
}

#[kani::proof]
fn condition_codes() {
    let regs = registers();
    let code: u8 = kani::any();
    let f = regs.eflags;
    let positive = match (code >> 1) & 7 {
        0 => bit(f, 11),
        1 => bit(f, 0),
        2 => bit(f, 6),
        3 => f & 0x41 != 0,
        4 => bit(f, 7),
        5 => bit(f, 2),
        6 => matches!(f & 0x880, 0x080 | 0x800),
        _ => !matches!(f & 0x8c0, 0 | 0x880),
    };
    assert!(crate::condition(&regs, code) == (positive ^ (code & 1 != 0)));
}

#[kani::proof]
fn widths_and_szp() {
    let bytes = match kani::any::<u8>() {
        0 => 1,
        1 => 2,
        _ => 4,
    };
    let x: u32 = kani::any();
    assert!(crate::width_mask(bytes) == mask(bytes));
    assert!(crate::flags::sign_bit(bytes) == (mask(bytes) ^ (mask(bytes) >> 1)));
    assert!(crate::signed_value(x, bytes) == signed(x, bytes));
    assert!(crate::flags::parity_even(x as u8) == even_low_byte(x));
    let mut regs = registers();
    let mut expected = regs.clone();
    crate::update_szp(&mut regs, x, bytes);
    expected.eflags = (expected.eflags & !0xc4) | szp(x, bytes);
    assert!(regs == expected);
}
