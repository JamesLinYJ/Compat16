//! Initialize only the private frames used by a client. Host reservations
//! have no physical cost until a commit. The VM's ordinary RAM grows up to
//! the highest materialized frame, within the existing arena.
use super::*;
use dpmi::{Allocation, DpmiError, DpmiHandle, LinearMapping};
use guest_core::MemoryError;
use x86_cpu::managed_pages::{ManagedPages, PAGE, PRESENT};

pub(super) struct Backing<'a> {
    ram: &'a mut Memory,
    first: u32,
    end: u32,
}

impl<'a> Backing<'a> {
    pub(super) fn new(ram: &'a mut Memory, pool: &DpmiMemory) -> Self {
        let limits = pool.arena_bounds();
        Self {
            ram,
            first: limits.physical_start.0,
            end: limits.physical_end as u32,
        }
    }

    fn ensure(&mut self, start: u32, len: u32) -> Result<(), MemoryError> {
        let end = start.checked_add(len).ok_or(MemoryError::AddressOverflow)?;
        if start < self.first || end > self.end {
            return Err(MemoryError::InvalidMapping);
        }
        if end > self.ram.size_bytes() {
            let used = self.ram.size_bytes().saturating_sub(self.first);
            let next = end
                .next_multiple_of(65536)
                .max(self.first + used * 2)
                .min(self.end);
            self.ram.grow_owned_to(next)?;
        }
        Ok(())
    }

    pub(super) fn clear(&mut self, start: u32, len: u32) -> Result<(), MemoryError> {
        if len == 0 {
            return Ok(());
        }
        // grow_owned_to already initialized the new tail to zero.
        let reused = len.min(self.ram.size_bytes().saturating_sub(start));
        self.ensure(start, len)?;
        if reused != 0 {
            self.ram.zero_ram(PhysAddr(start), reused as usize)?;
        }
        Ok(())
    }

    pub(super) fn allocate(
        &mut self,
        pool: &mut DpmiMemory,
        owner: OwnerId,
        fixed: Option<LinearAddr>,
        size: u32,
        commit: bool,
    ) -> Status<Allocation> {
        pool.allocate_with(owner, fixed, size, |m, cap| {
            if commit {
                self.clear(m.physical.0, cap)
                    .map_err(DpmiError::GuestMemory)?;
            }
            Ok(())
        })
        .map_err(linear::error)
    }

    pub(super) fn resize(
        &mut self,
        pool: &mut DpmiMemory,
        c: &Client,
        handle: DpmiHandle,
        size: u32,
        commit: bool,
    ) -> Status<Allocation> {
        pool.resize_with(c.owner, handle, size, |old, new, capacity| {
            self.stage(&c.pages, old, new, capacity, commit)
                .map_err(DpmiError::GuestMemory)
        })
        .map_err(linear::error)
    }

    fn stage(
        &mut self,
        pages: &ManagedPages,
        old: LinearMapping,
        new: LinearMapping,
        capacity: u32,
        commit: bool,
    ) -> Result<(), MemoryError> {
        let src = old.physical.0;
        let dst = new.physical.0;
        let private =
            |offset| pages.entry(old.linear.0 + offset) & (PRESENT | pages::ALIAS) == PRESENT;
        if src != dst {
            // Copy contiguous runs once. Uncommitted pages and device/DOS
            // aliases have no owned contents. Their PTEs move separately.
            let mut i = 0;
            while i < old.size {
                if !private(i) {
                    i += PAGE;
                    continue;
                }
                let start = i;
                i += PAGE;
                while i < old.size && private(i) {
                    i += PAGE;
                }
                let bytes = old.size.min(i) - start;
                self.ensure(dst + start, bytes)?;
                self.ram
                    .copy_ram(PhysAddr(src + start), PhysAddr(dst + start), bytes as usize)?;
            }
        }
        let tail = old.size.next_multiple_of(PAGE);
        if tail != old.size && private(tail - PAGE) {
            self.clear(dst + old.size, tail - old.size)?;
        }
        if commit {
            self.clear(dst + tail, capacity - tail)?;
        }
        Ok(())
    }
}
