use super::*;

/// Check all AL values, including non-BCD inputs, for all AF/CF combinations.
/// A low borrow survives DAS even without the high 0x60 correction.
#[kani::proof]
fn daa_das() {
    let mut actual = registers();
    let mut expected = actual.clone();
    let subtract: bool = kani::any();
    let x = (actual.eax & 255) as i32;
    let low = x % 16 >= 10 || bit(actual.eflags, 4);
    let high = x >= 154 || bit(actual.eflags, 0);
    let delta = 6 * i32::from(low) + 96 * i32::from(high);
    let result = (if subtract { x - delta } else { x + delta }) as u32 & 255;
    let carry = high || (subtract && x < delta);
    let flags = (u32::from(low) << 4) | u32::from(carry) | szp(result, 1);
    expected.eax = (expected.eax & !255) | result;
    expected.eflags = merge(expected.eflags, 0xd5, flags);
    crate::decimal_adjust(&mut actual, subtract);
    assert!(actual == expected);
}

#[kani::proof]
fn aaa_aas() {
    let mut actual = registers();
    let mut expected = actual.clone();
    let subtract: bool = kani::any();
    let lo = actual.eax & 255;
    let hi = actual.eax >> 8;
    let adjust = bit(actual.eflags, 4) || lo % 16 >= 10;
    // Derive the two bytes separately, including a carry/borrow across AL.
    let (new_lo, new_hi) = if !adjust {
        (lo, hi)
    } else if subtract {
        (lo + 256 - 6, hi + 256 - 1 - u32::from(lo < 6))
    } else {
        (lo + 6, hi + 1 + u32::from(lo >= 250))
    };
    expected.eax = (expected.eax & !65535) | ((new_hi & 255) << 8) | (new_lo & 15);
    expected.eflags = merge(expected.eflags, 0x11, if adjust { 0x11 } else { 0 });
    crate::ascii_adjust(&mut actual, subtract);
    assert!(actual == expected);
}
