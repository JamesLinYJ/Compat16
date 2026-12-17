//! Accelerator measurements use the ordinary RAM provider with no MMIO.
use super::{Cpu, ExecutionEngine, GuestMemory, PhysAddr, Registers};
use guest_core::memory::Memory;
use std::{hint::black_box, time::Instant};

const START: u32 = 0x200;
const SRC: u32 = 0x2000;
const DST: u32 = 0x6000;

fn machine(engine: ExecutionEngine, code: &[u8]) -> (Cpu, Memory) {
    let mut ram = Memory::with_size(0x100000).unwrap();
    ram.write(PhysAddr(START), code).unwrap();
    let data: Vec<_> = (0..0x4000).map(|i| (i * 31 + 7) as u8).collect();
    ram.write(PhysAddr(SRC), &data).unwrap();
    ram.write(PhysAddr(DST), &data).unwrap();
    let mut cpu = Cpu::new(Registers {
        eax: 0x1234_5678,
        ebx: 0x8765_4321,
        ecx: 4096,
        esi: SRC,
        edi: DST,
        eip: START,
        eflags: 0x203,
        ..Registers::default()
    });
    cpu.reset_real_mode_segments_from_visible_registers()
        .unwrap();
    cpu.set_execution_engine(engine);
    (cpu, ram)
}

fn differential(
    code: &[u8],
    setup: impl Fn(&mut Cpu, &mut Memory),
    expected_elements: u64,
) -> (Cpu, Memory) {
    let [(actual, ram), (slow, reference)] = [ExecutionEngine::Jit, ExecutionEngine::Interpreter]
        .map(|engine| {
            let (mut cpu, mut ram) = machine(engine, code);
            setup(&mut cpu, &mut ram);
            let outcome = cpu.step(&mut ram.bus()).unwrap();
            assert_eq!(outcome, crate::StepOutcome::Continue);
            (cpu, ram)
        });
    assert_eq!(actual.regs, slow.regs, "{code:02x?}");
    assert_eq!(
        actual.intermediate_rep_boundary,
        slow.intermediate_rep_boundary
    );
    assert_eq!(actual.call_boundary_sequence, slow.call_boundary_sequence);
    assert_eq!(
        actual.jit_statistics().repeat_elements,
        expected_elements,
        "{code:02x?}"
    );
    assert_eq!(slow.jit_statistics().repeat_batches, 0);
    assert_eq!(
        ram.map_physical(PhysAddr(0), 0x10000).unwrap(),
        reference.map_physical(PhysAddr(0), 0x10000).unwrap()
    );
    (actual, ram)
}

#[test]
fn repeat_directions_widths_and_early_stop() {
    for address32 in [false, true] {
        for reverse in [false, true] {
            for (opcode, width) in [
                (0xa4, 1),
                (0xa5, 2),
                (0xa5, 4),
                (0xaa, 1),
                (0xab, 2),
                (0xab, 4),
                (0xac, 1),
                (0xad, 2),
                (0xad, 4),
                (0xa6, 1),
                (0xa7, 2),
                (0xa7, 4),
                (0xae, 1),
                (0xaf, 2),
                (0xaf, 4),
            ] {
                for prefix in [0xf2, 0xf3] {
                    let mut code = Vec::new();
                    if address32 {
                        code.push(0x67);
                    }
                    if width == 4 {
                        code.push(0x66);
                    }
                    code.extend([prefix, opcode]);
                    let compare = matches!(opcode, 0xa6 | 0xa7 | 0xae | 0xaf);
                    let count = if compare { 7 } else { 19 };
                    differential(
                        &code,
                        |cpu, ram| {
                            let high = if address32 { 0 } else { 0xbabe0000 };
                            cpu.regs.ecx = high | 19;
                            cpu.regs.esi = high | SRC;
                            cpu.regs.edi = high | DST;
                            cpu.regs.eax = 0x5a5a5a5a;
                            if reverse {
                                cpu.regs.eflags |= crate::DF;
                            }
                            for i in 0..19 {
                                let offset = if reverse { -(i * width) } else { i * width };
                                let left = if matches!(opcode, 0xae | 0xaf) {
                                    0x5a
                                } else {
                                    (i + 1) as u8
                                };
                                let equal = (prefix == 0xf3) ^ (i == 6);
                                let right = if compare && equal { left } else { left ^ 0xff };
                                ram.write(
                                    PhysAddr(SRC.wrapping_add_signed(offset)),
                                    &vec![left; width as usize],
                                )
                                .unwrap();
                                ram.write(
                                    PhysAddr(DST.wrapping_add_signed(offset)),
                                    &vec![right; width as usize],
                                )
                                .unwrap();
                            }
                        },
                        count,
                    );
                }
            }
        }
    }
}

#[test]
fn repeat_comparisons_at_the_boundary_keep_last_flags_and_exact_progress() {
    for (opcode, prefix) in [(0xa6, 0xf3), (0xa6, 0xf2), (0xae, 0xf3), (0xae, 0xf2)] {
        for reverse in [false, true] {
            for stop in [Some(0), Some(4095), None] {
                let (cpu, _) = differential(
                    &[prefix, opcode],
                    |cpu, ram| {
                        cpu.regs.ecx = 4097;
                        cpu.regs.eax = 0x50;
                        if reverse {
                            cpu.regs.eflags |= crate::DF;
                            cpu.regs.esi += 4095;
                            cpu.regs.edi += 4095;
                        }
                        let continues = if prefix == 0xf3 { 0x50 } else { 0x81 };
                        ram.write(PhysAddr(SRC), &[0x50; 4096]).unwrap();
                        ram.write(PhysAddr(DST), &[continues; 4096]).unwrap();
                        if let Some(i) = stop {
                            let at = if reverse { 4095 - i } else { i };
                            ram.write(PhysAddr(DST + at), &[continues ^ 0xd1]).unwrap();
                        }
                    },
                    if stop == Some(0) { 1 } else { 4096 },
                );
                assert_eq!(cpu.intermediate_rep_boundary, stop.is_none());
                assert_eq!(cpu.regs.ecx, if stop == Some(0) { 4096 } else { 1 });
                assert_eq!(cpu.regs.eip, if stop.is_none() { START } else { START + 2 });
                assert_eq!(
                    cpu.regs.eflags & crate::ZF != 0,
                    (prefix == 0xf3) == stop.is_none()
                );
            }
        }
    }
}

#[test]
fn repeat_probe_preserves_completed_stores_before_a_later_fault() {
    let [fast, slow] = [ExecutionEngine::Jit, ExecutionEngine::Interpreter].map(|engine| {
        let (mut cpu, mut ram) = machine(engine, &[0xf3, 0xaa]);
        cpu.regs.es = 0xefff;
        cpu.regs.edi = 12; // Four writable bytes remain before the ROM window.
        cpu.regs.ecx = 16;
        cpu.reset_real_mode_segments_from_visible_registers()
            .unwrap();
        let fault = cpu.step(&mut ram.bus()).unwrap_err();
        assert_eq!(cpu.jit_statistics().repeat_batches, 0);
        assert_eq!(ram.map_physical(PhysAddr(0xefffc), 4).unwrap(), &[0x78; 4]);
        assert_eq!((cpu.regs.eip, cpu.regs.ecx, cpu.regs.edi), (START, 12, 16));
        (fault, cpu.regs)
    });
    assert_eq!(fast, slow);
}

#[test]
fn repeat_trap_flag_stops_after_one_store() {
    let [fast, slow] = [ExecutionEngine::Jit, ExecutionEngine::Interpreter].map(|engine| {
        let (mut cpu, mut ram) = machine(engine, &[0xf3, 0xaa]);
        cpu.regs.eflags |= crate::TF;
        let result = cpu.step(&mut ram.bus());
        assert_eq!(cpu.jit_statistics().repeat_batches, 0);
        assert_eq!(ram.map_physical(PhysAddr(DST), 2).unwrap(), &[0x78, 38]);
        assert_eq!((cpu.regs.ecx, cpu.regs.edi), (4095, DST + 1));
        (result, cpu.regs)
    });
    assert_eq!(fast, slow);
}

#[test]
fn repeat_obeys_budget_and_rechecks_the_next_instruction_image() {
    let (mut cpu, mut ram) = differential(&[0xf3, 0xaa], |cpu, _| cpu.regs.ecx = 4097, 4096);
    assert_eq!((cpu.regs.ecx, cpu.regs.eip), (1, START));
    assert!(cpu.intermediate_rep_boundary);
    ram.write(PhysAddr(START), &[0x40]).unwrap(); // INC AX replaces the remaining repeat.
    let before = cpu.regs.ax();
    cpu.step(&mut ram).unwrap();
    assert_eq!(cpu.regs.ax(), before.wrapping_add(1));
    assert_eq!((cpu.regs.ecx, cpu.regs.eip), (1, START + 1));
    assert!(!cpu.intermediate_rep_boundary);
}

#[test]
fn repeat_falls_back_for_zero_short_overlap_wrap_and_debug() {
    for n in [0, 1, 7, 8] {
        differential(
            &[0xf3, 0xaa],
            |cpu, _| cpu.regs.ecx = n,
            if n == 8 { 8 } else { 0 },
        );
    }
    let (_, ram) = differential(
        &[0xf3, 0xa4],
        |cpu, _| {
            cpu.regs.ecx = 64;
            cpu.regs.edi = SRC + 1;
        },
        0,
    );
    assert_eq!(ram.map_physical(PhysAddr(SRC), 65).unwrap(), &[7; 65]);
    differential(
        &[0xf3, 0xaa],
        |cpu, _| {
            cpu.regs.ecx = 16;
            cpu.regs.edi = 0xfff8;
        },
        0,
    );
    differential(
        &[0xf3, 0xab],
        |cpu, _| {
            cpu.regs.ecx = 16;
            // A disabled data match can still contribute to debug status.
            cpu.system.debug.control |= 1 << 16;
            cpu.system.debug.addresses[0] = DST;
        },
        0,
    );
}

#[test]
fn aliases_after_a20_and_segment_overrides_are_respected() {
    let (_, ram) = differential(
        &[0xf3, 0xa4],
        |cpu, mem| {
            mem.set_a20_enabled(false).unwrap();
            cpu.regs.es = 0xffff;
            cpu.regs.edi = SRC + 0x11;
            cpu.regs.ecx = 32;
            cpu.reset_real_mode_segments_from_visible_registers()
                .unwrap();
        },
        0,
    );
    assert_eq!(ram.map_physical(PhysAddr(SRC), 33).unwrap(), &[7; 33]);
    let (_, ram) = differential(
        &[0x64, 0xf3, 0xa4],
        |cpu, mem| {
            cpu.regs.fs = 0x20;
            cpu.regs.ecx = 16;
            mem.write(PhysAddr(SRC + 0x200), &[0x3c; 16]).unwrap();
            cpu.reset_real_mode_segments_from_visible_registers()
                .unwrap();
        },
        16,
    );
    assert_eq!(ram.map_physical(PhysAddr(DST), 16).unwrap(), &[0x3c; 16]);
}

#[test]
fn every_real_segment_survives_pe_until_an_explicit_protected_load() {
    use guest_core::{memory::ROM_START, real_address};

    fn load(memory: &mut Memory, address: PhysAddr, bytes: &[u8]) {
        if address.0 >= ROM_START {
            memory.initialize_rom(address, bytes).unwrap();
        } else {
            memory.write(address, bytes).unwrap();
        }
    }

    // Every CS, DS and SS value occurs once per engine. Four disjoint
    // paragraphs keep the code, table, destination and stack inside 1 MiB
    // even when a visible segment is FFFFh. Some cases land in the BIOS
    // ROM, so use a descriptor with the accessed bit set and a stack read.
    let mut ram = Memory::with_size(0x100000).unwrap();
    for engine in [ExecutionEngine::Interpreter, ExecutionEngine::Jit] {
        let mut cpu = Cpu::new(Registers {
            esp: 0,
            eax: 0x11,
            eflags: 2,
            ..Default::default()
        });
        cpu.set_execution_engine(engine);
        let initial = cpu.capture_context();
        for cs in 0..=u16::MAX {
            cpu.restore_context(&initial).unwrap();
            cpu.regs.cs = cs;
            cpu.regs.ds = cs ^ 0x8000;
            cpu.regs.ss = cs ^ 0x2000;
            cpu.reset_real_mode_segments_from_visible_registers()
                .unwrap();
            let table = real_address(cpu.regs.ds, 0);
            let target = real_address(cs ^ 0x4000, 0);
            let [g0, g1, g2, _] = table.0.to_le_bytes();
            let [b0, b1, b2, _] = target.0.to_le_bytes();
            let [lo, hi] = (!cs).to_le_bytes();
            load(
                &mut ram,
                table,
                &[
                    15, 0, g0, g1, g2, 0, lo, hi, // GDTR and data in unused null slot
                    0xff, 0xff, b0, b1, b2, 0x9b, 0, 0, // selector 8
                ],
            );
            load(
                &mut ram,
                real_address(cs, 0),
                &[
                    0x0f, 0x01, 0x16, 0, 0, // LGDT [0]
                    0x0f, 0x22, 0xc0, // MOV CR0,EAX
                    0xea, 0, 0, 8, 0, // JMP 8:0
                ],
            );
            load(&mut ram, real_address(cpu.regs.ss, 0), &cs.to_le_bytes());
            load(&mut ram, target, &[0x5b, 0xa1, 6, 0]); // POP BX, MOV AX,[6]
            for _ in 0..5 {
                assert_eq!(cpu.step(&mut ram).unwrap(), crate::StepOutcome::Continue);
            }
            assert_eq!(
                (
                    cpu.regs.cs,
                    cpu.regs.eip,
                    cpu.regs.bx(),
                    cpu.regs.ax(),
                    cpu.regs.esp
                ),
                (8, 4, cs, !cs, 2),
                "original CS={cs:04x}, engine={engine:?}"
            );
        }
    }
}

#[test]
fn real_mode_segments_keep_their_address_bits_across_the_protected_far_jump() {
    use crate::{CpuObservedStepOutcome, RealModeSegments};
    use guest_core::{io::NoPorts, real_address};

    for engine in [ExecutionEngine::Interpreter, ExecutionEngine::Jit] {
        for low in 0..=3 {
            for target in 8..=11 {
                let cs = 0x1420 | low;
                let mut ram = Memory::with_size(0x100000).unwrap();
                let mut cpu = Cpu::new(Registers {
                    cs,
                    ds: 0x1253,
                    ss: 0x1322,
                    esp: 0x400,
                    eax: 0x11,
                    eflags: 2,
                    ..Default::default()
                });
                cpu.set_execution_engine(engine);
                cpu.reset_real_mode_segments_from_visible_registers()
                    .unwrap();
                ram.write(
                    real_address(cs, 0),
                    &[
                        0x0f, 0x01, 0x16, 0x00, 0x02, // LGDT [0200h]
                        0x0f, 0x22, 0xc0, // MOV CR0,EAX
                        0xea, 0x00, 0x01, target, 0, // JMP selector:0100h
                    ],
                )
                .unwrap();
                ram.write(real_address(cpu.regs.ds, 0x200), &[15, 0, 0, 0x30, 0, 0])
                    .unwrap();
                // DPL 0, readable non-conforming code, base 20000h, 64 KiB.
                ram.write(PhysAddr(0x3008), &[0xff, 0xff, 0, 0, 2, 0x9a, 0, 0])
                    .unwrap();
                ram.write(PhysAddr(0x20100), &[0x50, 0x5b, 0xa1, 0, 3])
                    .unwrap();
                ram.write(real_address(cpu.regs.ds, 0x300), &[0x34, 0x12])
                    .unwrap();
                for _ in 0..2 {
                    cpu.step(&mut ram).unwrap();
                }
                assert_eq!((cpu.regs.cs, cpu.regs.eip), (cs, 8));
                assert_eq!(
                    cpu.architectural_execution_mode(),
                    Some(crate::CpuExecutionMode::Protected)
                );
                if target != 8 {
                    // The incoming selector DOES have an RPL and must fault.
                    let outcome = cpu
                        .step_with_context_observing_events(
                            &mut ram,
                            &mut NoPorts,
                            &RealModeSegments,
                        )
                        .unwrap();
                    let CpuObservedStepOutcome::EventDeferred(event) = outcome else {
                        panic!("expected #GP")
                    };
                    let event = event.observation();
                    assert_eq!(
                        (event.vector, event.error_code, event.saved_ip),
                        (13, Some(8), 8)
                    );
                } else {
                    cpu.step(&mut ram).unwrap();
                    assert_eq!((cpu.regs.cs, cpu.regs.eip), (8, 0x100));
                    let mut preview = [0; 15];
                    assert_eq!(cpu.diagnostic_instruction_bytes(&ram, &mut preview), 15);
                    assert_eq!(&preview[..5], &[0x50, 0x5b, 0xa1, 0, 3]);
                    for _ in 0..3 {
                        cpu.step(&mut ram).unwrap();
                    }
                    assert_eq!(
                        (cpu.regs.bx(), cpu.regs.ax(), cpu.regs.esp),
                        (0x11, 0x1234, 0x400)
                    );
                }
            }
        }
    }
}

#[test]
fn code_preview_crosses_real_page_mappings_without_accessed_bits_or_faults() {
    let (mut cpu, mut ram) = machine(ExecutionEngine::Jit, &[0x90]);
    cpu.system.cr0 |= crate::system::CR0_PG | crate::system::CR0_PE;
    cpu.system.cr3 = 0x3000;
    cpu.system.cr2 = 0x12345678;
    cpu.regs.eip = 0xffd;
    ram.write_u32(PhysAddr(0x3000), 0x4001).unwrap();
    ram.write_u32(PhysAddr(0x4000), 0x7001).unwrap();
    ram.write_u32(PhysAddr(0x4004), 0x5001).unwrap();
    ram.write(PhysAddr(0x7ffd), &[1, 2, 3]).unwrap();
    ram.write(PhysAddr(0x5000), &[4; 12]).unwrap();
    let mut bytes = [0; 15];
    assert_eq!(cpu.diagnostic_instruction_bytes(&ram, &mut bytes), 15);
    assert_eq!(bytes, [1, 2, 3, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4]);
    for (address, entry) in [(0x3000, 0x4001), (0x4000, 0x7001), (0x4004, 0x5001)] {
        assert_eq!(ram.read_u32(PhysAddr(address)).unwrap(), entry);
    }
    ram.write_u32(PhysAddr(0x4004), 0).unwrap();
    assert_eq!(cpu.diagnostic_instruction_bytes(&ram, &mut bytes), 3);
    assert_eq!(cpu.system.cr2, 0x12345678);
    cpu.system.cpl = 3;
    assert_eq!(cpu.diagnostic_instruction_bytes(&ram, &mut bytes), 0);
}

#[test]
fn cached_fetch_revalidates_immediates_and_instruction_length() {
    let (mut cpu, mut ram) = machine(ExecutionEngine::Jit, &[0xb8, 0x01, 0x02]);
    for _ in 0..12 {
        cpu.regs.eip = START;
        cpu.step(&mut ram).unwrap();
    }
    assert_eq!(cpu.jit_statistics().plain_fetch_hits, 11);
    ram.write(PhysAddr(START + 2), &[0x40]).unwrap();
    cpu.regs.eip = START;
    cpu.step(&mut ram).unwrap();
    assert_eq!(cpu.regs.ax(), 0x4001);
    ram.write(PhysAddr(START), &[0x48]).unwrap();
    cpu.regs.eip = START;
    cpu.step(&mut ram).unwrap();
    assert_eq!((cpu.regs.ax(), cpu.regs.eip), (0x4000, START + 1));
    assert_eq!(cpu.jit_statistics().plain_fetch_hits, 11);
}

fn time_pair(label: &str, code: &[u8], steps: u32, reset: bool) {
    let mut pair = [ExecutionEngine::Jit, ExecutionEngine::Interpreter].map(|e| machine(e, code));
    let initial = pair[0].0.regs.clone();
    let mut samples = [[0u128; 5]; 2];
    for round in 0..=5 {
        for index in if round % 2 == 0 { [0, 1] } else { [1, 0] } {
            let (cpu, ram) = &mut pair[index];
            let start = Instant::now();
            for _ in 0..steps {
                if reset {
                    cpu.regs = initial.clone();
                }
                black_box(cpu.step(ram).unwrap());
            }
            if round != 0 {
                samples[index][round - 1] = start.elapsed().as_nanos();
            }
        }
        assert_eq!(pair[0].0.regs, pair[1].0.regs);
        let [a, b] = pair.each_ref().map(|(_, ram)| {
            let mut bytes = vec![0; 0x4000];
            ram.read(PhysAddr(DST), &mut bytes).unwrap();
            bytes
        });
        assert_eq!(a, b);
    }
    let [jit, interpreter] = samples.map(|mut s| {
        s.sort_unstable();
        s[2]
    });
    eprintln!(
        "CPU_UNIT {label} steps={steps} jit_ns={jit} interpreter_ns={interpreter} speedup={:.2}",
        interpreter as f64 / jit as f64
    );
}

#[test]
#[ignore = "explicit repeated-string and instruction fetch throughput"]
fn acceleration_measurement() {
    // Eight register operations plus a direct branch back to the first byte.
    time_pair(
        "fetch",
        &[
            0x01, 0xd8, 0x11, 0xc1, 0x31, 0xd3, 0x29, 0xca, 0x40, 0x49, 0x0f, 0x95, 0xc2, 0x66,
            0x0f, 0xb6, 0xdc, 0xeb, 0xed,
        ],
        90_000,
        false,
    );
    time_pair("movsb", &[0xf3, 0xa4], 16, true);
    time_pair("stosd", &[0x66, 0xf3, 0xab], 16, true);
    time_pair("lodsw", &[0xf3, 0xad], 16, true);
    time_pair("cmpsb", &[0xf3, 0xa6], 16, true);
    time_pair("scasd", &[0x66, 0xf2, 0xaf], 16, true);
}

#[test]
fn loop_buffer_rechecks_modified_bytes_before_resuming() {
    let (mut cpu, mut ram) = super::plain_loop(ExecutionEngine::Jit);
    for _ in 0..4 {
        assert_eq!(cpu.try_run_integer_loop(&ram, 60).unwrap(), Some(60));
    }
    let before = cpu.regs.clone();
    let hits = cpu.jit_statistics().loop_buffer_hits;
    assert!(hits >= 3);
    ram.write(PhysAddr(0), &[0x48]).unwrap();
    assert_eq!(cpu.try_run_integer_loop(&ram, 60).unwrap(), None);
    assert_eq!(cpu.regs, before);
    assert_eq!(cpu.jit_statistics().loop_buffer_hits, hits);
    cpu.step(&mut ram).unwrap();
    assert_eq!(cpu.regs.ax(), before.ax().wrapping_sub(1));
}

#[test]
fn both_cache_ways_reuse_decodes_and_rewrites_replace_the_right_ir() {
    let (mut cpu, mut ram) = machine(ExecutionEngine::Jit, &[0x40]);
    let a = START;
    let b = START + 0x1000;
    let c = START + 0x2000;
    ram.write(PhysAddr(b), &[0x48]).unwrap();
    ram.write(PhysAddr(c), &[0x90]).unwrap();
    let initial = cpu.regs.ax();
    for address in [a, b, a, b, a, c, a] {
        cpu.regs.eip = address;
        cpu.step(&mut ram).unwrap();
    }
    assert_eq!(cpu.regs.ax(), initial + 2);
    assert_eq!(cpu.jit_statistics().plain_fetch_hits, 4);
    // C evicted B. A's replacement must not leave the translated INC behind.
    ram.write(PhysAddr(a), &[0x48]).unwrap();
    for address in [a, a, b] {
        cpu.regs.eip = address;
        cpu.step(&mut ram).unwrap();
    }
    assert_eq!(cpu.regs.ax(), initial - 1);
    assert_eq!(cpu.jit_statistics().plain_fetch_hits, 5);
}

#[test]
#[ignore = "explicit scalar bus transfer timings"]
fn bus_measurement() {
    // MOV AX,[SI], ADD [DI],AX, MOV [DI],AX, JMP back. No REP or loop API.
    time_pair(
        "scalar_bus",
        &[0x8b, 0x04, 0x01, 0x05, 0x89, 0x05, 0xeb, 0xf8],
        100_000,
        false,
    );
}

#[test]
#[ignore = "explicit instruction cache conflict timings"]
fn fetch_conflict_measurement() {
    let (mut cpu, mut ram) = machine(ExecutionEngine::Jit, &[0x40]);
    ram.write(PhysAddr(START + 0x1000), &[0x48]).unwrap();
    let initial = cpu.regs.eax;
    let mut samples = [0u128; 7];
    for time in &mut samples {
        let start = Instant::now();
        for i in 0..100_000 {
            cpu.regs.eip = START + (i & 1) * 0x1000;
            black_box(cpu.step(&mut ram).unwrap());
        }
        *time = start.elapsed().as_nanos();
        assert_eq!(cpu.regs.eax, initial);
    }
    samples.sort_unstable();
    eprintln!(
        "CPU_CONFLICT steps=100000 median_ns={} hits={}",
        samples[3],
        cpu.jit_statistics().plain_fetch_hits
    );
}
