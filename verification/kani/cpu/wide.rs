//! Full-width accumulator products and quotient/remainder writeback.
//! Rust's primitive multiplication and division are part of the trusted
//! bit-vector semantics. Verify the selection, extension and packing around them.
use super::*;

fn pair(regs: &Registers, bytes: u8) -> u64 {
    let part = mask(bytes);
    if bytes == 1 {
        u64::from(regs.eax & 0xffff)
    } else {
        (u64::from(regs.edx & part) << (8 * bytes)) | u64::from(regs.eax & part)
    }
}

fn store(regs: &mut Registers, lo: u32, hi: u32, bytes: u8) {
    let m = mask(bytes);
    if bytes == 1 {
        regs.eax = (regs.eax & 0xffff_0000) | ((hi & 255) << 8) | (lo & 255);
    } else {
        regs.eax = (regs.eax & !m) | (lo & m);
        regs.edx = (regs.edx & !m) | (hi & m);
    }
}

fn product(bytes: u8, is_signed: bool) {
    let mut actual = registers();
    let mut expected = actual.clone();
    let rhs: u32 = kani::any();
    let bits = 8 * bytes;
    let full = if is_signed {
        (signed(actual.eax, bytes) * signed(rhs, bytes)) as u64
    } else {
        u64::from(actual.eax & mask(bytes)) * u64::from(rhs & mask(bytes))
    };
    let high = (full >> bits) as u32;
    let low = full as u32;
    let needed = if is_signed && signed(low, bytes) < 0 {
        mask(bytes)
    } else {
        0
    };
    let lost = high & mask(bytes) != needed;
    expected.eflags = merge(expected.eflags, 0x801, if lost { 0x801 } else { 0 });
    store(&mut expected, low, high, bytes);
    crate::execute_multiply(&mut actual, rhs, bytes, is_signed);
    assert!(actual == expected);
}

fn division(bytes: u8, is_signed: bool) {
    let mut actual = registers();
    let mut expected = actual.clone();
    let rhs: u32 = kani::any();
    let dividend = pair(&actual, bytes);
    let divisor = rhs & mask(bytes);
    let valid = if divisor == 0 {
        false
    } else if is_signed {
        let a = match bytes {
            1 => i64::from(dividend as i16),
            2 => i64::from(dividend as i32),
            _ => dividend as i64,
        };
        let b = signed(rhs, bytes);
        if a == i64::MIN && b == -1 {
            false
        } else {
            let q = a / b;
            if signed(q as u32, bytes) != q {
                false
            } else {
                store(&mut expected, q as u32, (a % b) as u32, bytes);
                true
            }
        }
    } else {
        let q = dividend / u64::from(divisor);
        if q >> (8 * bytes) != 0 {
            false
        } else {
            store(
                &mut expected,
                q as u32,
                (dividend % u64::from(divisor)) as u32,
                bytes,
            );
            true
        }
    };
    // Both permissible results own no resources. Inspect the variant directly
    // without expanding drop glue for unrelated, recursively boxed CPU errors.
    let result =
        core::mem::ManuallyDrop::new(crate::execute_divide(&mut actual, rhs, bytes, is_signed));
    if valid {
        assert!(result.is_ok());
    } else {
        assert!(matches!(*result, Err(crate::CpuError::DivideError)));
    }
    // Includes preservation on divide errors and the undefined flags policy.
    assert!(actual == expected);
}

macro_rules! wide {
    ($w:literal, $mul:ident, $imul:ident, $div:ident, $idiv:ident) => {
        #[kani::proof]
        fn $mul() {
            product($w, false);
        }
        #[kani::proof]
        fn $imul() {
            product($w, true);
        }
        #[kani::proof]
        #[kani::unwind(2)]
        #[kani::solver(z3)]
        fn $div() {
            division($w, false);
        }
        #[kani::proof]
        #[kani::unwind(2)]
        #[kani::solver(z3)]
        fn $idiv() {
            division($w, true);
        }
    };
}
wide!(1, mul8, imul8, div8, idiv8);
wide!(2, mul16, imul16, div16, idiv16);
wide!(4, mul32, imul32, div32, idiv32);
