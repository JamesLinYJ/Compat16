//! Side-effect-free segment certification. Guest page tables keep the checked walker.
use crate::{
    CpuExecutionMode, SegmentAccess, SegmentResolver,
    registers::{SegmentRegister, read_segment},
    system::{self, CpuSystem},
};
use guest_core::{PhysAddr, Registers};

/// Only certifies translation, never backing storage. Callers must ask the
/// memory provider to confirm an unobserved, contiguous RAM window as well.
pub(crate) fn range(
    system: &CpuSystem,
    regs: &Registers,
    resolver: &impl SegmentResolver,
    segment: SegmentRegister,
    offset: u32,
    length: usize,
    access: SegmentAccess,
) -> Option<PhysAddr> {
    if length == 0 {
        return None;
    }
    let pages = if system.cr0 & system::CR0_PG != 0 {
        if !system.architectural_context_initialized
            || system.cr3 != crate::managed_pages::ROOT
            || system.cpl != 3
        {
            return None;
        }
        Some(resolver.managed_pages()?)
    } else {
        None
    };
    let selector = read_segment(regs, segment);
    if !system.architectural_context_initialized {
        if system.cr0 & system::CR0_PE != 0 {
            return None;
        }
        return resolver.jit_range(selector, offset, length, access);
    }
    let cache = system.segment_cache(segment);
    if cache.selector != selector || cache.unusable {
        return None;
    }
    match system.execution_mode(regs.eflags)? {
        CpuExecutionMode::Protected => {
            let access = match access {
                SegmentAccess::Execute => system::SegmentAccess::InstructionFetch,
                SegmentAccess::Read if segment == SegmentRegister::Ss => {
                    system::SegmentAccess::StackRead
                }
                SegmentAccess::Write if segment == SegmentRegister::Ss => {
                    system::SegmentAccess::StackWrite
                }
                SegmentAccess::Read => system::SegmentAccess::Read,
                SegmentAccess::Write => system::SegmentAccess::Write,
            };
            cache
                .descriptor
                .check_access(
                    selector,
                    access,
                    system.cpl,
                    cache.access_rpl,
                    offset,
                    length,
                )
                .ok()?;
        }
        CpuExecutionMode::RealAddress => {
            if u64::from(offset) + length as u64 > u64::from(cache.descriptor.limit) + 1 {
                return None;
            }
        }
        CpuExecutionMode::Virtual8086 => return None,
    }
    let start = cache.descriptor.base.checked_add(offset)?;
    start.checked_add(u32::try_from(length - 1).ok()?)?;
    if let Some(pages) = pages {
        pages.hot_span(start, length, matches!(access, SegmentAccess::Write))
    } else {
        Some(PhysAddr(start))
    }
}
