//! Execute guest comparisons and branches. Change code at the same address
//! without resetting either execution engine.
use guest_core::{GuestMemory, PhysAddr, Registers, memory::Memory};
use tear_pbt::{gens, property};
use x86_cpu::{Cpu, ExecutionEngine, StepOutcome};

fn pair() -> [Cpu; 2] {
    [ExecutionEngine::Jit, ExecutionEngine::Interpreter].map(|engine| {
        let mut cpu = Cpu::new(Registers::default());
        cpu.set_execution_engine(engine);
        cpu
    })
}

#[test]
fn all_short_conditions_after_cmp_and_code_rewrite() {
    let word = || gens::u32_range(0..=u32::MAX);
    property((word(), word()), |_, (a, b)| {
        let mut memory = Memory::with_size(1 << 20).unwrap();
        let mut cpus = pair();
        for bits in [8u32, 16, 32] {
            let mask = u32::MAX >> (32 - bits);
            let sign = 1 << (bits - 1);
            // Derive signed comparisons from the two input words, independently
            // of production shifts, signed_value, and the six arithmetic flags.
            let signed = |n: u32| i64::from(n ^ sign) - i64::from(sign);
            let cmp: &[u8] = match bits {
                8 => &[0x38, 0xd8],
                16 => &[0x39, 0xd8],
                _ => &[0x66, 0x39, 0xd8],
            };
            memory.write(PhysAddr(0), cmp).unwrap();
            for (x, y) in [
                (a & mask, b & mask),
                (a & mask, a & mask),
                (sign, 1),
                (sign - 1, mask),
            ] {
                let diff = signed(x) - signed(y);
                let overflow = !(-i64::from(sign)..i64::from(sign)).contains(&diff);
                let result = x.wrapping_sub(y) & mask;
                let negative = result & sign != 0;
                let parity = (result as u8).count_ones().is_multiple_of(2);
                let decisions = [
                    overflow,
                    !overflow,
                    x < y,
                    x >= y,
                    x == y,
                    x != y,
                    x <= y,
                    x > y,
                    negative,
                    !negative,
                    parity,
                    !parity,
                    signed(x) < signed(y),
                    signed(x) >= signed(y),
                    signed(x) <= signed(y),
                    signed(x) > signed(y),
                ];
                for (cc, taken) in decisions.into_iter().enumerate() {
                    memory
                        .write(PhysAddr(cmp.len() as u32), &[0x70 + cc as u8, 2])
                        .unwrap();
                    for cpu in &mut cpus {
                        cpu.regs = Registers {
                            eax: x,
                            ebx: y,
                            eflags: 0x403,
                            ..Default::default()
                        };
                        assert_eq!(cpu.step(&mut memory), Ok(StepOutcome::Continue));
                        let flags = cpu.regs.eflags;
                        assert_eq!(cpu.step(&mut memory), Ok(StepOutcome::Continue));
                        assert_eq!(
                            cpu.regs.eip,
                            cmp.len() as u32 + if taken { 4 } else { 2 },
                            "CMP{bits} {x:x} {y:x} cc={cc}"
                        );
                        assert_eq!(cpu.regs.eflags, flags);
                    }
                    assert_eq!(cpus[0].regs, cpus[1].regs);
                }
            }
        }
    })
    .runs(64)
    .check();
}

#[test]
fn loop_family_uses_address_size_and_preserves_flags() {
    property(gens::u32_range(0..=u32::MAX), |_, generated| {
        let mut memory = Memory::with_size(1 << 20).unwrap();
        let mut cpus = pair();
        for wide in [false, true] {
            let mask = if wide { u32::MAX } else { 0xffff };
            for opcode in 0xe0u8..=0xe3 {
                let image = [0x67, opcode, 2];
                let code = if wide { &image[..] } else { &image[1..] };
                memory.write(PhysAddr(0), code).unwrap();
                for n in [0, 1, 0x1_0000, 0x1_0001, u32::MAX, generated] {
                    for zf in [false, true] {
                        let expected = if opcode == 0xe3 {
                            n
                        } else {
                            (n & !mask) | (n.wrapping_sub(1) & mask)
                        };
                        let taken = match opcode {
                            0xe0 => (expected & mask) != 0 && !zf,
                            0xe1 => (expected & mask) != 0 && zf,
                            0xe2 => (expected & mask) != 0,
                            _ => (n & mask) == 0,
                        };
                        let input = Registers {
                            ecx: n,
                            eflags: 0x897 | (u32::from(zf) << 6),
                            ..Default::default()
                        };
                        for cpu in &mut cpus {
                            cpu.regs = input.clone();
                            assert_eq!(cpu.step(&mut memory), Ok(StepOutcome::Continue));
                            assert_eq!(
                                cpu.regs,
                                Registers {
                                    ecx: expected,
                                    eip: code.len() as u32 + if taken { 2 } else { 0 },
                                    ..input.clone()
                                }
                            );
                        }
                    }
                }
            }
        }
    })
    .runs(64)
    .check();
}

#[test]
fn signed_branch_after_code_rewrite() {
    let word = || gens::u16_range(0..=u16::MAX);
    property((word(), word()), |_, (a, b)| {
        let mut memory = Memory::with_size(1 << 20).unwrap();
        let mut jit = Cpu::new(Registers::default());
        jit.set_execution_engine(ExecutionEngine::Jit);
        let mut interpreter = Cpu::new(Registers::default());
        interpreter.set_execution_engine(ExecutionEngine::Interpreter);

        for opcode in [0x7e, 0x7f] {
            // cmp ax,bx / jle (or jg) +2
            memory.write(PhysAddr(0), &[0x39, 0xd8, opcode, 2]).unwrap();
            for i in 0..48 {
                let (left, right) = if i % 2 == 0 { (a, b) } else { (b, a) };
                let le = (left as i16) <= (right as i16);
                let taken = le == (opcode == 0x7e);
                for cpu in [&mut jit, &mut interpreter] {
                    cpu.regs = Registers {
                        eax: left.into(),
                        ebx: right.into(),
                        eflags: 2,
                        ..Default::default()
                    };
                    assert_eq!(cpu.step(&mut memory), Ok(StepOutcome::Continue));
                    assert_eq!(cpu.regs.eip, 2);
                    assert_eq!(cpu.step(&mut memory), Ok(StepOutcome::Continue));
                    assert_eq!(cpu.regs.eip, if taken { 6 } else { 4 });
                }
                assert_eq!(jit.regs, interpreter.regs);
            }
        }
        assert!(jit.jit_statistics().executed > 0);
        assert_eq!(jit.jit_statistics().failures, 0);
        assert_eq!(interpreter.jit_statistics().executed, 0);
    })
    .runs(64)
    .check();
}
