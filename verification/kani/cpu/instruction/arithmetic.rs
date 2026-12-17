//! Compose the ALU, register and flag lemmas at instruction boundaries.
//! All register indices are arbitrary, including exact and partial aliases.
use super::*;
use crate::{AluOp, alu_compute};

#[kani::proof]
#[kani::unwind(2)]
fn binary_writeback() {
    let mut actual = registers();
    let mut expected = actual.clone();
    let (dst, src, w) = (index(), index(), width());
    let (m, op, writes) = match kani::any::<u8>() {
        0 => (M::Add, AluOp::Add, true),
        1 => (M::Adc, AluOp::Adc, true),
        2 => (M::Sbb, AluOp::Sbb, true),
        3 => (M::Sub, AluOp::Sub, true),
        4 => (M::Cmp, AluOp::Cmp, false),
        5 => (M::And, AluOp::And, true),
        6 => (M::Or, AluOp::Or, true),
        7 => (M::Xor, AluOp::Xor, true),
        _ => (M::Test, AluOp::Test, false),
    };
    let ins = instruction(m, &[reg(dst, w), reg(src, w)]);
    let (x, y) = (
        read_register(&actual, dst, w),
        read_register(&actual, src, w),
    );
    let (r, change, flags) = alu_compute(&expected, op, x, y, w);
    if writes {
        write_register(&mut expected, dst, w, r);
    }
    expected.eflags = merge(expected.eflags, change, flags);
    assert!(transform!(execute_alu, actual, ins).is_ok());
    assert!(actual == expected);
}

#[kani::proof]
#[kani::unwind(2)]
fn unary_writeback() {
    let mut actual = registers();
    let mut expected = actual.clone();
    let (dst, w) = (index(), width());
    let x = read_register(&actual, dst, w);
    let m = [M::Inc, M::Dec, M::Neg, M::Not][usize::from(kani::any::<u8>() & 3)];
    let ins = instruction(m, &[reg(dst, w)]);
    let inc_dec = matches!(m, M::Inc | M::Dec);
    let value = if m == M::Not {
        !x
    } else {
        let (op, a, b) = match m {
            M::Inc => (AluOp::Add, x, 1),
            M::Dec => (AluOp::Sub, x, 1),
            _ => (AluOp::Sub, 0, x),
        };
        let (r, change, flags) = alu_compute(&expected, op, a, b, w);
        expected.eflags = merge(
            expected.eflags,
            if inc_dec { change & !1 } else { change },
            flags,
        );
        r
    };
    write_register(&mut expected, dst, w, value);
    if inc_dec {
        assert!(transform!(execute_inc_dec, actual, ins).is_ok());
    } else {
        assert!(transform!(execute_not_neg, actual, ins).is_ok());
    }
    assert!(actual == expected);
}

#[kani::proof]
#[kani::unwind(2)]
fn xadd() {
    let mut actual = registers();
    let mut expected = actual.clone();
    let (dst, src, w) = (index(), index(), width());
    let ins = instruction(M::Xadd, &[reg(dst, w), reg(src, w)]);
    let (x, y) = (
        read_register(&actual, dst, w),
        read_register(&actual, src, w),
    );
    let (r, change, flags) = alu_compute(&expected, AluOp::Add, x, y, w);
    if dst != src {
        write_register(&mut expected, src, w, x);
    }
    write_register(&mut expected, dst, w, r);
    expected.eflags = merge(expected.eflags, change, flags);
    assert!(transform!(execute_xadd, actual, ins).is_ok());
    assert!(actual == expected);
}

#[kani::proof]
#[kani::unwind(2)]
fn cmpxchg() {
    let mut actual = registers();
    let mut expected = actual.clone();
    let (dst, src, w) = (index(), index(), width());
    let ins = instruction(M::Cmpxchg, &[reg(dst, w), reg(src, w)]);
    let (x, y) = (
        read_register(&actual, dst, w),
        read_register(&actual, src, w),
    );
    let a = actual.eax & mask(w);
    let (_, change, flags) = alu_compute(&expected, AluOp::Cmp, a, x, w);
    if a == x {
        write_register(&mut expected, dst, w, y);
    } else {
        write_register(&mut expected, 0, w, x);
    }
    expected.eflags = merge(expected.eflags, change, flags);
    assert!(transform!(execute_cmpxchg, actual, ins).is_ok());
    assert!(actual == expected);
}

#[kani::proof]
#[kani::unwind(2)]
fn aad() {
    let mut actual = registers();
    let mut expected = actual.clone();
    let base = u32::from(kani::any::<u8>());
    let ins = instruction(M::Aad, &[Operand::Immediate(u64::from(base))]);
    let x = actual.eax;
    let r = ((x & 255) + ((x >> 8) & 255) * base) & 255;
    expected.eax = (x & !0xffff) | r;
    expected.eflags = (expected.eflags & !0xc4) | szp(r, 1);
    assert!(
        core::mem::ManuallyDrop::new(crate::execute::execute_ascii_base(&mut actual, &ins)).is_ok()
    );
    assert!(actual == expected);
}

#[kani::proof]
#[kani::unwind(2)]
fn aam() {
    let mut actual = registers();
    let mut expected = actual.clone();
    let base = kani::any::<u8>();
    let ins = instruction(M::Aam, &[Operand::Immediate(u64::from(base))]);
    let result =
        core::mem::ManuallyDrop::new(crate::execute::execute_ascii_base(&mut actual, &ins));
    if base == 0 {
        assert!(matches!(*result, Err(CpuError::DivideError)));
    } else {
        assert!(result.is_ok());
        let x = expected.eax as u8;
        let lo = u32::from(x % base);
        expected.eax = (expected.eax & !0xffff) | (u32::from(x / base) << 8) | lo;
        expected.eflags = (expected.eflags & !0xc4) | szp(lo, 1);
    }
    assert!(actual == expected);
}
