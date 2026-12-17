//! Compare the interpreter's one-bit loop with a single shift or rotation of
//! a packed bit vector. The masked count fits in five bits, so 33 unwinds
//! include the back edge and loop exit even for 31 iterations.
use super::*;

fn rotate(value: u64, bits: u32, count: u32, right: bool) -> u64 {
    let n = count % bits;
    let left = if right { bits - n } else { n };
    ((value << left) | (value >> (bits - left))) & ((1_u64 << bits) - 1)
}

fn check(bytes: u8, op: u8) {
    let mut regs = registers();
    let before = regs.clone();
    let input: u32 = kani::any();
    let raw_count: u8 = kani::any();
    let (result, change, flags) = crate::execute_shift(&mut regs, input, bytes, op, raw_count);
    assert!(regs == before);
    let n = u32::from(raw_count) % 32;
    let bits = u32::from(bytes) * 8;
    let x = input & mask(bytes);
    let through = matches!(op, 2 | 3);
    if n == 0 || (through && n % (bits + 1) == 0) {
        assert!(result == x && change == 0);
        return;
    }

    let (reference, cf) = match op {
        0 | 1 => {
            let r = rotate(u64::from(x), bits, n, op == 1) as u32;
            (r, bit(r, if op == 1 { bits - 1 } else { 0 }))
        }
        2 | 3 => {
            let ring = u64::from(x) | (u64::from(before.eflags & 1) << bits);
            let r = rotate(ring, bits + 1, n, op == 3);
            (r as u32 & mask(bytes), r >> bits != 0)
        }
        4 | 6 => {
            let wide = u64::from(x) << n;
            (wide as u32 & mask(bytes), (wide >> bits) & 1 != 0)
        }
        5 => (x >> n, bit(x, n - 1)),
        7 => {
            let extended = signed(input, bytes);
            (
                (extended >> n) as u32 & mask(bytes),
                (extended >> (n - 1)) & 1 != 0,
            )
        }
        _ => unreachable!(),
    };
    assert!(result == reference);
    let mut expected = u32::from(cf);
    let mut written = 1;
    if op >= 4 {
        written |= 0xc4;
        expected |= szp(reference, bytes);
    }
    // All multi-bit OF values, and AF for shifts, follow the runtime's
    // preserve policy. SHL/SHR with n >= bits use the loop's last bit.
    if n == 1 {
        let of = match op {
            1 => bit(x, 0) ^ bit(x, bits - 1),
            3 => bit(before.eflags, 0) ^ bit(x, bits - 1),
            _ => bit(x ^ reference, bits - 1),
        };
        written |= 0x800;
        expected |= u32::from(of) << 11;
    }
    assert!(change == written);
    assert!(flags & written == expected);
    crate::apply_flags(&mut regs, change, flags);
    assert!(regs.eflags == merge(before.eflags, written, expected));
}

macro_rules! shifts {
    ($w:literal, $($name:ident = $op:literal),+) => {
        $(
            #[kani::proof]
            #[kani::unwind(33)]
            fn $name() { check($w, $op); }
        )+
    }
}
shifts!(
    1,
    rol8 = 0,
    ror8 = 1,
    rcl8 = 2,
    rcr8 = 3,
    shl8 = 4,
    shr8 = 5,
    sal8 = 6,
    sar8 = 7
);
shifts!(
    2,
    rol16 = 0,
    ror16 = 1,
    rcl16 = 2,
    rcr16 = 3,
    shl16 = 4,
    shr16 = 5,
    sal16 = 6,
    sar16 = 7
);
shifts!(
    4,
    rol32 = 0,
    ror32 = 1,
    rcl32 = 2,
    rcr32 = 3,
    shl32 = 4,
    shr32 = 5,
    sal32 = 6,
    sar32 = 7
);
