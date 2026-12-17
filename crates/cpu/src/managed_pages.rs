//! Fast translation for a machine-owned, resident address space.
//!
//! Unlike a guest CR3, this table cannot be modified by guest memory writes.
//! The CPU borrows it from its resolver for one dispatch. Page changes need
//! no TLB invalidation because every new dispatch checks the live entries.
//! The ordinary i486 page walker remains authoritative for guest-owned CR3s.
use crate::{CpuError, CpuExecutionMode, SegmentResolver};
use guest_core::{MemoryError, PhysAddr};
use std::cell::Cell;

pub const PAGE: u32 = 4096;
pub const PRESENT: u32 = 1;
pub const WRITE: u32 = 2;
pub const USER: u32 = 4;
pub const ACCESSED: u32 = 1 << 5;
pub const DIRTY: u32 = 1 << 6;
pub const FRAME: u32 = !(PAGE - 1);
/// A non-RAM root value. A caller accidentally omitting the resolver cannot
/// silently read page tables from the IVT or from an ordinary guest block.
pub const ROOT: u32 = 0xffff_f000;

pub struct ManagedPages {
    entries: Box<[Cell<u32>]>,
}

impl ManagedPages {
    pub fn new(bytes: u32) -> Result<Self, MemoryError> {
        let count = bytes.div_ceil(PAGE) as usize;
        let mut entries = Vec::new();
        entries
            .try_reserve_exact(count)
            .map_err(|_| MemoryError::AllocationFailed)?;
        entries.resize_with(count, Cell::default);
        Ok(Self {
            entries: entries.into_boxed_slice(),
        })
    }

    #[inline]
    pub fn entry(&self, linear: u32) -> u32 {
        self.entries
            .get((linear / PAGE) as usize)
            .map_or(0, Cell::get)
    }

    pub fn set(&mut self, linear: u32, pte: u32) -> Result<(), MemoryError> {
        if linear & !FRAME != 0 {
            return Err(MemoryError::InvalidMapping);
        }
        self.entries
            .get_mut((linear / PAGE) as usize)
            .ok_or(MemoryError::InvalidMapping)?
            .set(pte);
        Ok(())
    }

    /// The error bit distinguishes protection violations from absent pages.
    #[inline]
    pub(crate) fn access(
        &self,
        linear: u32,
        user: bool,
        write: bool,
        wp: bool,
    ) -> Result<PhysAddr, bool> {
        let page = self.entries.get((linear / PAGE) as usize).ok_or(false)?;
        let pte = page.get();
        let required =
            PRESENT | if user { USER } else { 0 } | if write && (user || wp) { WRITE } else { 0 };
        if pte & required != required {
            return Err(pte & PRESENT != 0);
        }
        let used = ACCESSED | if write { DIRTY } else { 0 };
        if pte & used != used {
            page.set(pte | used);
        }
        Ok(PhysAddr((pte & FRAME) | (linear & !FRAME)))
    }

    /// Check a single client page without recording an access. Host calls
    /// use this to preflight all destinations before changing any bytes.
    pub fn probe_client(&self, linear: u32, write: bool) -> Option<PhysAddr> {
        let pte = self.entry(linear);
        let mask = PRESENT | USER | if write { WRITE } else { 0 };
        (pte & mask == mask).then_some(PhysAddr((pte & FRAME) | (linear & !FRAME)))
    }

    /// Translate one client access, marking accessed/dirty as for user code.
    pub fn access_client(&self, linear: u32, write: bool) -> Option<PhysAddr> {
        self.access(linear, true, write, true).ok()
    }

    /// Validate non-speculative, contiguous client buffers for a host call.
    pub fn client_buffer(&self, linear: u32, len: usize, write: bool) -> Option<PhysAddr> {
        let last = linear.checked_add(u32::try_from(len.saturating_sub(1)).ok()?)?;
        let start = self.access(linear, true, write, true).ok()?;
        let mut page = linear / PAGE;
        while page < last / PAGE {
            page += 1;
            let addr = page * PAGE;
            if self.access(addr, true, write, true).ok()?.0 != start.0.checked_add(addr - linear)? {
                return None;
            }
        }
        Some(start)
    }

    /// Speculation never sets A/D. The first access to a cold page goes
    /// through the checked CPU and sets those bits at the correct boundary.
    pub(crate) fn hot_span(&self, start: u32, len: usize, write: bool) -> Option<PhysAddr> {
        let last = start.checked_add(u32::try_from(len.checked_sub(1)?).ok()?)?;
        let mask = PRESENT | USER | ACCESSED | if write { WRITE | DIRTY } else { 0 };
        let first = self.entry(start);
        if first & mask != mask {
            return None;
        }
        let address = (first & FRAME) | (start & !FRAME);
        let mut page = start / PAGE;
        while page < last / PAGE {
            page += 1;
            let addr = page * PAGE;
            let pte = self.entry(addr);
            if pte & mask != mask || pte & FRAME != address.checked_add(addr - start)? {
                return None;
            }
        }
        Some(PhysAddr(address))
    }
}

impl SegmentResolver for ManagedPages {
    fn resolve(&self, _segment: u16, _offset: u32, _address32: bool) -> Result<PhysAddr, CpuError> {
        // Requires architectural segment caches. No legacy projection.
        Err(MemoryError::InvalidMapping.into())
    }
    fn managed_pages(&self) -> Option<&ManagedPages> {
        Some(self)
    }
    fn protected_mode(&self) -> bool {
        true
    }
    fn execution_mode(&self) -> Option<CpuExecutionMode> {
        Some(CpuExecutionMode::Protected)
    }
    fn current_privilege_level(&self) -> Option<u8> {
        Some(3)
    }
}
