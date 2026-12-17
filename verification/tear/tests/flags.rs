// Exercise the same private ALU implementation as x86-cpu.
#[allow(dead_code)]
#[path = "../../../crates/cpu/src/flags.rs"]
mod flags;

use flags::{AluOp, alu_compute, apply_flags};
use guest_core::Registers;
use tear_pbt::{gens, property};

fn check(width: u8, lhs: u32, rhs: u32, before: u32) {
    let bits = 8 * width;
    let modulus = 1_i64 << bits;
    let mask = modulus - 1;
    let a = i64::from(lhs) & mask;
    let b = i64::from(rhs) & mask;
    let sign = modulus / 2;
    for (op, subtract, with_carry) in [
        (AluOp::Add, false, false),
        (AluOp::Adc, false, true),
        (AluOp::Sub, true, false),
        (AluOp::Sbb, true, true),
        (AluOp::Cmp, true, false),
    ] {
        let mut regs = Registers {
            eflags: before,
            ..Default::default()
        };
        let (result, changed, flags) = alu_compute(&regs, op, lhs, rhs, width);
        let carry = if with_carry { i64::from(before & 1) } else { 0 };
        let raw = if subtract {
            a - b - carry
        } else {
            a + b + carry
        };
        let value = raw.rem_euclid(modulus);
        let low = if subtract {
            (a & 15) - (b & 15) - carry
        } else {
            (a & 15) + (b & 15) + carry
        };
        let ov = (a ^ value) & (if subtract { a ^ b } else { !(a ^ b) }) & sign != 0;
        let parity = (0..8).fold(true, |even, i| even ^ (value & (1 << i) != 0));
        let expected = u32::from(!(0..modulus).contains(&raw))
            | (u32::from(parity) << 2)
            | (u32::from(!(0..16).contains(&low)) << 4)
            | (u32::from(value == 0) << 6)
            | (u32::from(value >= sign) << 7)
            | (u32::from(ov) << 11);
        apply_flags(&mut regs, changed, flags);
        if matches!(op, AluOp::Cmp) {
            let signed = |n: i64| (n ^ sign) - sign;
            assert_eq!(flags::condition(&regs, 14), signed(a) <= signed(b));
            assert_eq!(flags::condition(&regs, 15), signed(a) > signed(b));
        }
        assert_eq!(
            (result, changed, regs.eflags),
            (value as u32, 0x8d5, (before & !0x8d5) | expected | 2),
            "width={width} lhs={lhs:#x} rhs={rhs:#x} flags={before:#x} sub={subtract} carry={with_carry}"
        );
    }
}

#[test]
fn signed_branch_truth_table() {
    // Also cover flag combinations that CMP cannot produce, e.g. after POPF.
    for bits in 0..8 {
        let (zf, sf, of) = (bits & 4 != 0, bits & 2 != 0, bits & 1 != 0);
        let regs = Registers {
            eflags: 2 | (u32::from(zf) << 6) | (u32::from(sf) << 7) | (u32::from(of) << 11),
            ..Default::default()
        };
        let greater = matches!(bits, 0 | 3);
        assert_eq!(flags::condition(&regs, 14), !greater);
        assert_eq!(flags::condition(&regs, 15), greater);
    }
}

#[test]
fn all_byte_pairs() {
    for a in 0..=255 {
        for b in 0..=255 {
            for carry in 0..=1 {
                check(1, a, b, carry);
            }
        }
    }
}

#[test]
fn arithmetic_and_preserved_flags() {
    let word = || gens::u32_range(0..=u32::MAX);
    property((word(), word(), word()), |_, (a, b, before)| {
        for w in [1, 2, 4] {
            check(w, a, b, before);
        }
    })
    .runs(4096)
    .check();
}
