//! Bounded code and data windows for the JIT.
use crate::{Cpu, SegmentAccess, SegmentResolver, registers::SegmentRegister};
use guest_core::PhysAddr;

pub(super) fn range(
    cpu: &Cpu,
    resolver: &impl SegmentResolver,
    segment: SegmentRegister,
    offset: u32,
    length: usize,
    access: SegmentAccess,
) -> Option<PhysAddr> {
    crate::memory_access::plain::range(
        &cpu.system,
        &cpu.regs,
        resolver,
        segment,
        offset,
        length,
        access,
    )
}

pub(super) fn code(
    cpu: &Cpu,
    resolver: &impl SegmentResolver,
    ip: u32,
    requested: usize,
) -> Option<(PhysAddr, usize)> {
    // Shrinking is metadata-only. An unavailable future byte never becomes
    // an early architectural fault or an extra provider read.
    let mut length = requested;
    while length > 0 {
        if let Some(address) = range(
            cpu,
            resolver,
            SegmentRegister::Cs,
            ip,
            length,
            SegmentAccess::Execute,
        ) {
            return Some((address, length));
        }
        length /= 2;
    }
    None
}
