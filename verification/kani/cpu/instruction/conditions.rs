use super::*;

const JUMP: [M; 16] = [
    M::Jo,
    M::Jno,
    M::Jb,
    M::Jae,
    M::Je,
    M::Jne,
    M::Jbe,
    M::Ja,
    M::Js,
    M::Jns,
    M::Jp,
    M::Jnp,
    M::Jl,
    M::Jge,
    M::Jle,
    M::Jg,
];
const SET: [M; 16] = [
    M::Seto,
    M::Setno,
    M::Setb,
    M::Setae,
    M::Sete,
    M::Setne,
    M::Setbe,
    M::Seta,
    M::Sets,
    M::Setns,
    M::Setp,
    M::Setnp,
    M::Setl,
    M::Setge,
    M::Setle,
    M::Setg,
];
const MOVE: [M; 16] = [
    M::Cmovo,
    M::Cmovno,
    M::Cmovb,
    M::Cmovae,
    M::Cmove,
    M::Cmovne,
    M::Cmovbe,
    M::Cmova,
    M::Cmovs,
    M::Cmovns,
    M::Cmovp,
    M::Cmovnp,
    M::Cmovl,
    M::Cmovge,
    M::Cmovle,
    M::Cmovg,
];

// The predicate and the general register read/write functions have their
// own independent proofs. Check how each instruction uses them.
#[kani::proof]
#[kani::unwind(2)]
fn setcc() {
    let mut actual = registers();
    let mut expected = actual.clone();
    let cc = kani::any::<u8>() & 15;
    let dst = index();
    let ins = instruction(SET[usize::from(cc)], &[reg(dst, 1)]);
    let taken = crate::condition(&actual, cc);
    write_register(&mut expected, dst, 1, u32::from(taken));
    assert!(transform!(execute_setcc, actual, ins).is_ok());
    assert!(actual == expected);
}

#[kani::proof]
#[kani::unwind(2)]
fn cmovcc() {
    let mut actual = registers();
    let mut expected = actual.clone();
    let cc = kani::any::<u8>() & 15;
    let (dst, src, w) = (index(), index(), word());
    let ins = instruction(MOVE[usize::from(cc)], &[reg(dst, w), reg(src, w)]);
    if crate::condition(&actual, cc) {
        write_register(&mut expected, dst, w, read_register(&actual, src, w));
    }
    assert!(transform!(execute_cmov, actual, ins).is_ok());
    assert!(actual == expected);
}

#[kani::proof]
#[kani::unwind(2)]
fn jcc_decode() {
    let cc = kani::any::<u8>() & 15;
    assert!(crate::execute::jump_condition_code(JUMP[usize::from(cc)]) == Some(cc));
}

fn near_branch(m: M) {
    let mut actual = registers();
    // Real-mode target, no VM flag and no code fetch.
    actual.eflags &= !0x20000;
    let expected = actual.clone();
    let target = u32::from(kani::any::<u16>());
    let taken = match m {
        M::Jcxz => actual.ecx & 0xffff == 0,
        M::Jecxz => actual.ecx == 0,
        M::Jle => crate::condition(&actual, 14),
        M::Jg => crate::condition(&actual, 15),
        _ => unreachable!(),
    };
    let ins = instruction(
        m,
        &[Operand::NearBranch {
            target: u64::from(target),
            width: 2,
        }],
    );
    assert!(run(&mut actual, &ins) == if taken { target } else { ins.decoded.next_ip });
    assert!(actual == expected);
}

#[kani::proof]
#[kani::unwind(2)]
fn jcxz() {
    near_branch(M::Jcxz);
}
#[kani::proof]
#[kani::unwind(2)]
fn jecxz() {
    near_branch(M::Jecxz);
}
#[kani::proof]
#[kani::unwind(2)]
fn jle() {
    near_branch(M::Jle);
}
#[kani::proof]
#[kani::unwind(2)]
fn jg() {
    near_branch(M::Jg);
}
