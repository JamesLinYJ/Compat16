use super::*;

fn test_and_modify(immediate: bool) {
    let mut actual = registers();
    let mut expected = actual.clone();
    let (dst, src, w) = (index(), index(), word());
    let m = [M::Bt, M::Bts, M::Btr, M::Btc][usize::from(kani::any::<u8>() & 3)];
    let (offset, operand) = if immediate {
        let imm = kani::any::<u8>();
        (u32::from(imm), Operand::Immediate(u64::from(imm)))
    } else {
        (read_register(&actual, src, w), reg(src, w))
    };
    let ins = instruction(m, &[reg(dst, w), operand]);
    let x = read_register(&actual, dst, w);
    let pos = offset % (8 * u32::from(w));
    let old = bit(x, pos);
    let flip = match m {
        M::Bt => false,
        M::Bts => !old,
        M::Btr => old,
        _ => true,
    };
    if flip {
        write_register(&mut expected, dst, w, x ^ (1 << pos));
    }
    expected.eflags = merge(expected.eflags, 1, u32::from(old));
    assert!(transform!(execute_bit, actual, ins).is_ok());
    assert!(actual == expected);
}

#[kani::proof]
#[kani::unwind(2)]
fn scan() {
    let mut actual = registers();
    let mut expected = actual.clone();
    let (dst, src, w) = (index(), index(), word());
    let reverse = kani::any::<bool>();
    let ins = instruction(
        if reverse { M::Bsr } else { M::Bsf },
        &[reg(dst, w), reg(src, w)],
    );
    let x = read_register(&actual, src, w);
    assert!(transform!(execute_bit_scan, actual, ins).is_ok());
    expected.eflags = merge(expected.eflags, 0x40, u32::from(x == 0) << 6);
    // At zero the destination is architecturally undefined. Compat16 preserves it.
    if x != 0 {
        let i = read_register(&actual, dst, w);
        assert!(i < u32::from(w) * 8);
        assert!(bit(x, i));
        if reverse {
            assert!(x >> i == 1);
        } else {
            assert!(x & ((1 << i) - 1) == 0);
        }
        write_register(&mut expected, dst, w, i);
    }
    assert!(actual == expected);
}

fn double_shift(immediate: bool, w: u8, left: bool) {
    let mut actual = registers();
    let mut expected = actual.clone();
    let (dst, src) = (index(), index());
    let (count, op) = if immediate {
        let n = kani::any::<u8>();
        (u32::from(n), Operand::Immediate(u64::from(n)))
    } else {
        (actual.ecx, reg(1, 1))
    };
    let ins = instruction(
        if left { M::Shld } else { M::Shrd },
        &[reg(dst, w), reg(src, w), op],
    );
    let x = read_register(&actual, dst, w);
    let y = read_register(&actual, src, w);
    let bits = 8 * u32::from(w);
    let n = count % 32;
    // The emulator preserves both the register and flags for undefined counts.
    if n > 0 && n <= bits {
        let (r, carry) = if left {
            ((x << n) | (y >> (bits - n)), bit(x, bits - n))
        } else {
            ((x >> n) | (y << (bits - n)), bit(x, n - 1))
        };
        let of = bit(x ^ r, bits - 1);
        let flags = szp(r, w) | u32::from(carry) | (u32::from(of) << 11);
        expected.eflags = merge(expected.eflags, if n == 1 { 0x8c5 } else { 0xc5 }, flags);
        write_register(&mut expected, dst, w, r);
    }
    assert!(transform!(execute_double_shift, actual, ins).is_ok());
    assert!(actual == expected);
}

// Fix the operand form at translation time. Both the encoded registers
// and the value of an immediate are still universally quantified.
#[kani::proof]
#[kani::unwind(2)]
fn bt_reg() {
    test_and_modify(false);
}
#[kani::proof]
#[kani::unwind(2)]
fn bt_imm() {
    test_and_modify(true);
}
macro_rules! double {
    ($name:ident,$imm:literal,$w:literal,$left:literal) => {
        #[kani::proof]
        #[kani::unwind(2)]
        fn $name() {
            double_shift($imm, $w, $left);
        }
    };
}
double!(shld16_cl, false, 2, true);
double!(shld32_cl, false, 4, true);
double!(shld16_imm, true, 2, true);
double!(shld32_imm, true, 4, true);
double!(shrd16_cl, false, 2, false);
double!(shrd32_cl, false, 4, false);
double!(shrd16_imm, true, 2, false);
double!(shrd32_imm, true, 4, false);
