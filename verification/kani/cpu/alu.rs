use super::*;
use crate::{AluOp, alu_compute};

/// Widened unsigned residue and independent sign/half-carry tests.
/// Subtraction uses a signed difference to represent underflow directly.
fn arithmetic(bytes: u8, op: AluOp) {
    let mut regs = registers();
    let x: u32 = kani::any();
    let y: u32 = kani::any();
    let a = x & mask(bytes);
    let b = y & mask(bytes);
    let sub = matches!(op, AluOp::Sub | AluOp::Cmp | AluOp::Sbb);
    let c = i64::from(matches!(op, AluOp::Adc | AluOp::Sbb) && bit(regs.eflags, 0));
    let rhs = i64::from(b) + c;
    let raw = i64::from(a) + if sub { -rhs } else { rhs };
    let r = raw as u32 & mask(bytes);
    let cf = raw < 0 || raw > i64::from(mask(bytes));
    let half = i64::from(b & 15) + c;
    let af = if sub {
        i64::from(a & 15) < half
    } else {
        i64::from(a & 15) + half > 15
    };
    let sign = u32::from(bytes) * 8 - 1;
    let of = bit(a ^ r, sign) && (bit(a ^ b, sign) == sub);
    let value = szp(r, bytes) | u32::from(cf) | (u32::from(af) << 4) | (u32::from(of) << 11);
    let (actual, change, flags) = alu_compute(&regs, op, x, y, bytes);
    assert!(actual == r);
    assert!(change == 0x8d5);
    assert!(flags == value);
    let old = regs.eflags;
    crate::apply_flags(&mut regs, change, flags);
    assert!(regs.eflags == merge(old, 0x8d5, value));
    if matches!(op, AluOp::Cmp) {
        let sa = signed(a, bytes);
        let sb = signed(b, bytes);
        assert!(crate::condition(&regs, 2) == (a < b));
        assert!(crate::condition(&regs, 4) == (a == b));
        assert!(crate::condition(&regs, 6) == (a <= b));
        assert!(crate::condition(&regs, 12) == (sa < sb));
        assert!(crate::condition(&regs, 14) == (sa <= sb));
    }
}

fn logic(bytes: u8) {
    let mut regs = registers();
    let a: u32 = kani::any();
    let b: u32 = kani::any();
    let (op, r) = match kani::any::<u8>() & 3 {
        0 => (AluOp::And, !(!a | !b)),
        1 => (AluOp::Or, !(!a & !b)),
        2 => (AluOp::Test, a & b),
        _ => (AluOp::Xor, (a | b) & !(a & b)),
    };
    let old = regs.eflags;
    let (actual, change, flags) = alu_compute(&regs, op, a, b, bytes);
    assert!(actual == r & mask(bytes));
    assert!(change == 0x8c5);
    assert!(flags == szp(r, bytes));
    crate::apply_flags(&mut regs, change, flags);
    // AF is undefined by the ISA. Its preservation is a Compat16 policy.
    assert!(regs.eflags == merge(old, 0x8c5, szp(r, bytes)));
}

macro_rules! prove_alu {
    ($w:literal, $add:ident, $adc:ident, $sub:ident, $sbb:ident, $cmp:ident, $logic:ident) => {
        #[kani::proof]
        fn $add() {
            arithmetic($w, AluOp::Add);
        }
        #[kani::proof]
        fn $adc() {
            arithmetic($w, AluOp::Adc);
        }
        #[kani::proof]
        fn $sub() {
            arithmetic($w, AluOp::Sub);
        }
        #[kani::proof]
        fn $sbb() {
            arithmetic($w, AluOp::Sbb);
        }
        #[kani::proof]
        fn $cmp() {
            arithmetic($w, AluOp::Cmp);
        }
        #[kani::proof]
        fn $logic() {
            logic($w);
        }
    };
}
prove_alu!(1, add8, adc8, sub8, sbb8, cmp8, logic8);
prove_alu!(2, add16, adc16, sub16, sbb16, cmp16, logic16);
prove_alu!(4, add32, adc32, sub32, sbb32, cmp32, logic32);
