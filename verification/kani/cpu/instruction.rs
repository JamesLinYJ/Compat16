//! Proofs start with normalized operands. Fetch, decoder metadata, privilege
//! admission and retirement are separate from the instruction transformer.
use super::*;
use crate::memory_access::{AccessSite, CpuMemoryAccess};
use crate::system::CpuSystem;
use crate::x86_decode::{DecodedInstruction, Gpr, NormalizedInstruction, Operand};
use crate::{CpuError, CpuModel, RealModeSegments, StepOutcome};
use crate::{read_register, write_register};
use guest_core::{GuestMemory, MemoryError, PhysAddr};
use x86_decoder::{Instruction, Mnemonic as M};

// Call a particular production handler when only its normalized operands
// matter. Any unexpected access to guest RAM fails the proof.
macro_rules! transform {
    ($handler:ident, $regs:ident, $ins:ident) => {{
        let mut system = CpuSystem::default();
        let mut memory = NoRam;
        let mut bus = CpuMemoryAccess::new(
            &mut memory,
            &RealModeSegments,
            &mut system,
            AccessSite {
                opcode: $ins.decoded.opcode,
                ip: $ins.decoded.start_ip,
                eflags: $regs.eflags,
            },
        );
        // The success value is (), so no owned resources need to be dropped.
        core::mem::ManuallyDrop::new(crate::execute::$handler(&mut $regs, &mut bus, &$ins))
    }};
}

#[path = "instruction/arithmetic.rs"]
mod arithmetic;
#[path = "instruction/bits.rs"]
mod bits;
#[path = "instruction/conditions.rs"]
mod conditions;
#[path = "instruction/data.rs"]
mod data;

struct NoRam;
impl GuestMemory for NoRam {
    fn len(&self) -> u32 {
        0
    }
    fn read(&self, _: PhysAddr, _: &mut [u8]) -> Result<(), MemoryError> {
        unreachable!()
    }
    fn write(&mut self, _: PhysAddr, _: &[u8]) -> Result<(), MemoryError> {
        unreachable!()
    }
}

fn reg(index: u8, width: u8) -> Operand {
    let high8 = width == 1 && index >= 4;
    Operand::Gpr(Gpr {
        index: if high8 { index - 4 } else { index },
        width,
        high8,
    })
}

fn index() -> u8 {
    kani::any::<u8>() & 7
}
fn word() -> u8 {
    if kani::any() { 2 } else { 4 }
}
fn width() -> u8 {
    if kani::any() { 1 } else { word() }
}

fn instruction(mnemonic: M, operands: &[Operand]) -> NormalizedInstruction {
    // Preserve the individual enum tags across translation. A bulk copy of
    // three large operands otherwise expands irrelevant memory-bus paths.
    let other = Operand::Other;
    let list = match operands {
        [] => [other; 5],
        [a] => [*a, other, other, other, other],
        [a, b] => [*a, *b, other, other, other],
        [a, b, c] => [*a, *b, *c, other, other],
        _ => unreachable!(),
    };
    NormalizedInstruction {
        decoded: DecodedInstruction {
            instruction: Instruction::default(),
            opcode: 0,
            operand32: false,
            x87_opcode: None,
            start_ip: 0x100,
            next_ip: 0x102,
        },
        mnemonic,
        operands: list,
        operand_count: operands.len() as u8,
        memory_width: 0,
        repeated: None,
    }
}

fn run(regs: &mut Registers, ins: &NormalizedInstruction) -> u32 {
    let mut ip = ins.decoded.next_ip;
    let mut pending_debug = false;
    let mut system = CpuSystem::reset_for_registers(regs);
    let mut memory = NoRam;
    let mut bus = CpuMemoryAccess::new(
        &mut memory,
        &RealModeSegments,
        &mut system,
        AccessSite {
            opcode: ins.decoded.opcode,
            ip: ins.decoded.start_ip,
            eflags: regs.eflags,
        },
    );
    let outcome = core::mem::ManuallyDrop::new(crate::execute::execute_instruction(
        regs,
        &mut bus,
        ins,
        &mut ip,
        &mut pending_debug,
        CpuModel::PentiumProCompat,
    ));
    assert!(matches!(*outcome, Ok(StepOutcome::Continue)));
    assert!(!pending_debug);
    ip
}

#[kani::proof]
#[kani::unwind(2)]
fn inc_ax() {
    let mut actual = registers();
    let mut expected = actual.clone();
    let ax = expected.eax as u16;
    let value = ax.wrapping_add(1);
    let flags = szp(u32::from(value), 2)
        | (u32::from(ax & 15 == 15) << 4)
        | (u32::from(ax == 0x7fff) << 11);
    expected.eax = (expected.eax & 0xffff_0000) | u32::from(value);
    expected.eflags = merge(expected.eflags, 0x8d4, flags);
    let i = instruction(M::Inc, &[reg(0, 2)]);
    assert!(run(&mut actual, &i) == i.decoded.next_ip);
    assert!(actual == expected);
}

// Keep each inline dispatch mnemonic constant so symbolic execution only
// visits the relevant arm. All GPR data and flags remain symbolic.
fn inline_effect(m: M) {
    let mut actual = registers();
    let mut expected = actual.clone();
    let f = actual.eflags;
    let a = actual.eax;
    match m {
        M::Clc => expected.eflags &= !1,
        M::Stc => expected.eflags |= 1,
        M::Cmc => expected.eflags ^= 1,
        M::Cld => expected.eflags &= !0x400,
        M::Std => expected.eflags |= 0x400,
        M::Sahf => expected.eflags = merge(f, 0xd5, a >> 8),
        M::Lahf => expected.eax = (a & !0xff00) | (((f & 0xd5) | 2) << 8),
        M::Cbw => expected.eax = (a & !0xff00) | if bit(a, 7) { 0xff00 } else { 0 },
        M::Cwde => expected.eax = (a & 0xffff) | if bit(a, 15) { 0xffff0000 } else { 0 },
        M::Cwd => expected.edx = (actual.edx & !0xffff) | if bit(a, 15) { 0xffff } else { 0 },
        M::Cdq => expected.edx = if bit(a, 31) { u32::MAX } else { 0 },
        M::Nop | M::Pause => {}
        _ => unreachable!(),
    }
    let ins = instruction(m, &[]);
    assert!(run(&mut actual, &ins) == ins.decoded.next_ip);
    assert!(actual == expected);
}

macro_rules! implicit {
    ($($name:ident => $m:ident),+ $(,)?) => {$(
        #[kani::proof]
        #[kani::unwind(2)]
        fn $name() { inline_effect(M::$m); }
    )+};
}
implicit!(
    clc => Clc, stc => Stc, cmc => Cmc, cld => Cld, std_direction => Std,
    sahf => Sahf, lahf => Lahf, cbw => Cbw, cwde => Cwde, cwd => Cwd, cdq => Cdq,
    nop => Nop, pause => Pause,
);
