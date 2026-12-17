//! Run LAR/LSL through the Win16 resolver and the ordinary CPU decoder.
use super::*;
use guest_core::{GuestMemory, Registers, io::NoPorts, memory::Memory};
use x86_cpu::{Cpu, StepOutcome};

const INITIAL_AX: u32 = 0xa55a_1234;
const FLAGS: u32 = 0x0ad7;
const ZF: u32 = 1 << 6;

fn execute(
    selectors: &SelectorTable,
    memory: &mut Memory,
    code: u16,
    source: u16,
    bytes: &[u8],
) -> Result<Registers, CpuError> {
    memory.write(PhysAddr(0x2000), bytes).unwrap();
    let mut cpu = Cpu::new(Registers {
        cs: code,
        ds: source,
        ecx: u32::from(source),
        eax: INITIAL_AX,
        eflags: FLAGS,
        ..Registers::default()
    });
    let segments = Win16Segments {
        selectors,
        memory_len: memory.len(),
    };
    let outcome = cpu.step_with_context(&mut memory.bus(), &mut NoPorts, &segments)?;
    assert_eq!(outcome, StepOutcome::Continue);
    assert_eq!(cpu.regs.eip, bytes.len() as u32);
    Ok(cpu.regs)
}

#[test]
fn managed_lar_lsl_select_visible_descriptors_without_granting_memory_access() {
    let mut memory = Memory::new().unwrap();
    let mut selectors = SelectorTable::new().unwrap();
    let code = selectors
        .alloc_block(PhysAddr(0x2000), 32, AccessRights::code(), &memory)
        .unwrap()
        .raw()
        .0;
    let data = selectors
        .alloc_fixed_selector_descriptor(
            PhysAddr(0x4000),
            0x1234,
            AccessRights::read_write(),
            &memory,
        )
        .unwrap();
    selectors
        .set_selector_access_rights(data, 0x0103, &memory)
        .unwrap();
    let selector = data.raw().0;
    let reserved = selectors.reserve_unbacked().unwrap().raw().0;

    for (source, query, ax, flags) in [
        (code, &[0x0f, 0x02, 0xc1][..], 0xa55a_fa00, FLAGS),
        (selector | 3, &[0x0f, 0x02, 0xc1], 0xa55a_f300, FLAGS),
        (selector, &[0x66, 0x0f, 0x02, 0xc1], 0x0010_f300, FLAGS),
        (selector, &[0x0f, 0x03, 0xc1], 0xa55a_1233, FLAGS),
        (selector, &[0x66, 0x0f, 0x03, 0xc1], 0x1233, FLAGS),
        (0, &[0x0f, 0x02, 0xc1], INITIAL_AX, FLAGS & !ZF),
        (reserved, &[0x0f, 0x02, 0xc1], INITIAL_AX, FLAGS & !ZF),
        (selector | 4, &[0x0f, 0x03, 0xc1], INITIAL_AX, FLAGS & !ZF),
    ] {
        let regs = execute(&selectors, &mut memory, code, source, query).unwrap();
        assert_eq!((regs.eax, regs.eflags), (ax, flags));
    }

    // A temporarily suspended descriptor keeps its application type with P clear.
    selectors
        .suspend_allocation_views(PhysAddr(0x4000), 0x1234)
        .unwrap();
    assert!(selectors.reference(Selector(selector)).is_err());
    let regs = execute(&selectors, &mut memory, code, selector, &[0x0f, 0x02, 0xc1]).unwrap();
    assert_eq!((regs.eax, regs.eflags), (0xa55a_7300, FLAGS));
    // LAR AX,[0] must still fault when the source WORD itself is inaccessible.
    assert!(matches!(
        execute(
            &selectors,
            &mut memory,
            code,
            selector,
            &[0x0f, 0x02, 0x06, 0, 0]
        ),
        Err(CpuError::SegmentFault {
            access: SegmentAccess::Read,
            ..
        })
    ));
}

#[test]
fn managed_verr_verw_use_application_descriptor_type_and_preserve_other_flags() {
    let mut memory = Memory::new().unwrap();
    let mut selectors = SelectorTable::new().unwrap();
    let code = selectors
        .alloc_block(PhysAddr(0x2000), 32, AccessRights::code(), &memory)
        .unwrap()
        .raw()
        .0;
    let data = selectors
        .alloc_fixed_selector_descriptor(PhysAddr(0x4000), 16, AccessRights::read_write(), &memory)
        .unwrap();
    for (kind, readable, writable) in [
        (0x00, true, false),
        (0x02, true, true),
        (0x08, false, false),
        (0x0a, true, false),
    ] {
        selectors
            .set_selector_access_rights(data, kind, &memory)
            .unwrap();
        for (modrm, valid) in [(0xe1, readable), (0xe9, writable)] {
            let regs = execute(
                &selectors,
                &mut memory,
                code,
                data.raw().0,
                &[0x0f, 0x00, modrm],
            )
            .unwrap();
            assert_eq!(regs.eax, INITIAL_AX);
            assert_eq!(regs.eflags, if valid { FLAGS } else { FLAGS & !ZF });
        }
    }
    for modrm in [0xe1, 0xe9] {
        let regs = execute(&selectors, &mut memory, code, 0, &[0x0f, 0x00, modrm]).unwrap();
        assert_eq!((regs.eflags, regs.eax), (FLAGS & !ZF, INITIAL_AX));
    }
}
