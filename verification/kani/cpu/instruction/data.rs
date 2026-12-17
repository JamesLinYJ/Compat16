use super::*;

#[kani::proof]
#[kani::unwind(2)]
fn move_or_exchange() {
    let mut actual = registers();
    let mut expected = actual.clone();
    let (dst, src, w) = (index(), index(), width());
    let swap: bool = kani::any();
    let ins = instruction(
        if swap { M::Xchg } else { M::Mov },
        &[reg(dst, w), reg(src, w)],
    );
    write_register(&mut expected, dst, w, read_register(&actual, src, w));
    if swap {
        write_register(&mut expected, src, w, read_register(&actual, dst, w));
        assert!(transform!(execute_xchg, actual, ins).is_ok());
    } else {
        assert!(transform!(execute_mov, actual, ins).is_ok());
    }
    assert!(actual == expected);
}

#[kani::proof]
#[kani::unwind(2)]
fn movsx_movzx() {
    let mut actual = registers();
    let mut expected = actual.clone();
    let (dst, src, w) = (index(), index(), word());
    let from = if w == 4 && kani::any() { 2 } else { 1 };
    let extend: bool = kani::any();
    let ins = instruction(
        if extend { M::Movsx } else { M::Movzx },
        &[reg(dst, w), reg(src, from)],
    );
    let x = read_register(&actual, src, from);
    let fill = if extend && x > mask(from) / 2 {
        !mask(from)
    } else {
        0
    };
    write_register(&mut expected, dst, w, x | fill);
    assert!(transform!(execute_mov_extend, actual, ins).is_ok());
    assert!(actual == expected);
}

#[kani::proof]
#[kani::unwind(2)]
fn bswap() {
    let mut actual = registers();
    let mut expected = actual.clone();
    let dst = index();
    let ins = instruction(M::Bswap, &[reg(dst, 4)]);
    let [a, b, c, d] = read_register(&actual, dst, 4).to_le_bytes();
    write_register(&mut expected, dst, 4, u32::from_le_bytes([d, c, b, a]));
    assert!(crate::execute::execute_bswap(&mut actual, &ins).is_ok());
    assert!(actual == expected);
}
