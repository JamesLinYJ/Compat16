//! Linear blocks are page aligned. The backing allocator authenticates every
//! handle against the current client, including after a moving resize.
use super::*;
use dpmi::{DPMI_PAGE_SIZE as PAGE, DpmiError, DpmiHandle};
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Blocks {
    pub(super) aliases: BTreeMap<u32, std::rc::Rc<dos_kernel::DosBlockLease>>,
    pub(super) locks: BTreeMap<u32, u16>,
    pageable: BTreeSet<u32>,
    physical: BTreeMap<u32, u32>,
}

pub(super) fn error(e: DpmiError) -> u16 {
    match e {
        DpmiError::InvalidLinearAddress => 0x8025,
        DpmiError::GuestMemory(guest_core::MemoryError::AllocationFailed) => 0x8013,
        _ => e.dpmi_code(),
    }
}

fn pages(start: u32, len: u32) -> Status<std::ops::RangeInclusive<u32>> {
    let end = start
        .checked_add(len.checked_sub(1).ok_or(0x8025u16)?)
        .ok_or(0x8025u16)?;
    Ok(start / PAGE..=end / PAGE)
}

/// A video reservation and a working bus device must both be present.
/// Never expose private RAM, a transient WinG bitmap, or a host address.
pub(super) fn video_window(rt: &Runtime, first: u32, end: u32) -> Option<std::ops::Range<u32>> {
    use guest_core::arena::RegionKind;
    rt.arenas.regions().find_map(|region| {
        let window = region.base().0..region.end_exclusive().0;
        (region.kind() == RegionKind::VideoMemory
            && window.start.is_multiple_of(PAGE)
            && window.end.is_multiple_of(PAGE)
            && window.start <= first
            && first < end
            && end <= window.end
            && rt.memory.device_covers(region.base(), region.length()))
        .then_some(window)
    })
}

impl Client {
    fn map_physical(&mut self, rt: &Runtime, first: u32, len: u32) -> Status<()> {
        use x86_cpu::managed_pages::{PRESENT, USER, WRITE};
        if first < 0x100000 || len == 0 {
            return Err(0x8021);
        }
        let end = first.checked_add(len).ok_or(0x8003u16)?;
        let window = video_window(rt, first, end).ok_or(0x8003u16)?;
        // One identity mapping per device, even for overlapping subranges.
        // Return the requested byte offset unchanged in BX:CX.
        if self.blocks.physical.range(window.clone()).next().is_none() {
            for addr in window.step_by(PAGE as usize) {
                self.page(addr, addr | PRESENT | USER | WRITE | super::pages::ALIAS)?;
            }
        }
        let count = self.blocks.physical.entry(first).or_default();
        *count = count.checked_add(1).ok_or(0x8010u16)?;
        Ok(())
    }

    fn unmap_physical(&mut self, rt: &Runtime, first: u32) -> Status<()> {
        let count = self.blocks.physical.get_mut(&first).ok_or(0x8025u16)?;
        let window = video_window(rt, first, first.saturating_add(1)).ok_or(0x8025u16)?;
        *count -= 1;
        if *count == 0 {
            self.blocks.physical.remove(&first);
        }
        if self.blocks.physical.range(window.clone()).next().is_none() {
            for addr in window.step_by(PAGE as usize) {
                self.blocks.locks.remove(&(addr / PAGE));
                self.page(addr, 0)?;
            }
        }
        Ok(())
    }

    fn information(&self, r: &Registers, pool: &DpmiMemory, ram: &mut Memory) -> Status<()> {
        let stats = pool.stats();
        let free = stats.free_pages;
        let total = stats.total_pages;
        let locked = self.blocks.locks.len() as u32;
        let largest = stats.largest_free_block as u32;
        let mut image = [0u8; 128];
        let length = if r.ax() == 0x500 { 48 } else { 128 };
        let words: &[u32] = if length == 48 {
            &[
                largest,
                free,
                free,
                total,
                total.saturating_sub(locked),
                free,
                total,
                free,
                0,
                u32::MAX,
                u32::MAX,
                u32::MAX,
            ]
        } else {
            let allocated = stats.allocated_pages * PAGE;
            let local = pool
                .mappings_for(self.owner)
                .map(|m| m.size.div_ceil(PAGE) * PAGE)
                .sum::<u32>();
            &[
                allocated,
                allocated,
                free * PAGE,
                allocated,
                free * PAGE,
                local,
                free * PAGE,
                locked * PAGE,
                total * PAGE,
                (pool.arena_bounds().linear_end - 1) as u32,
                largest,
                PAGE,
                PAGE,
            ]
        };
        for (dst, v) in image.as_chunks_mut::<4>().0.iter_mut().zip(words) {
            dst.copy_from_slice(&v.to_le_bytes());
        }
        self.buffer(r).write(self, ram, &image[..length])
    }

    fn region(&mut self, r: &Registers, pool: &DpmiMemory, ram: &mut Memory) -> Status<()> {
        let first = pair(r.bx(), r.cx());
        let size = pair(r.si(), r.di());
        let range = pages(first, size)?;
        let conventional = *range.end() < 0x100000 / PAGE;
        let ax = r.ax();
        if matches!(ax, 0x602 | 0x603) {
            let set = ax == 0x602;
            if !conventional {
                return Err(0x8025);
            }
            if range
                .clone()
                .any(|p| self.blocks.pageable.contains(&p) == set)
            {
                return Err(0x8002);
            }
            for p in range {
                if set {
                    self.blocks.pageable.insert(p);
                } else {
                    self.blocks.pageable.remove(&p);
                }
            }
            return Ok(());
        }
        use x86_cpu::managed_pages::{PRESENT, USER};
        if range
            .clone()
            .any(|p| self.pages.entry(p * PAGE) & (PRESENT | USER) != (PRESENT | USER))
        {
            return Err(0x8025);
        }
        match ax {
            0x600 => {
                if range
                    .clone()
                    .any(|p| self.blocks.locks.get(&p) == Some(&u16::MAX))
                {
                    return Err(0x8017);
                }
                for p in range {
                    *self.blocks.locks.entry(p).or_default() += 1;
                }
            }
            0x601 => {
                if range.clone().any(|p| !self.blocks.locks.contains_key(&p)) {
                    return Err(0x8002);
                }
                for p in range {
                    let value = self.blocks.locks.get_mut(&p).ok_or(0x8002u16)?;
                    *value -= 1;
                    if *value == 0 {
                        self.blocks.locks.remove(&p);
                    }
                }
            }
            0x702 => {} // Advisory on a fully resident host.
            0x703 => {
                // Discard only whole private pages owned by this client. The
                // page table can also contain a resident provider's frames.
                let first_page = first.div_ceil(PAGE);
                let end_page = (u64::from(first) + u64::from(size)) / u64::from(PAGE);
                for owned in pool.mappings_for(self.owner) {
                    let start = owned.linear.0 / PAGE;
                    let end = start + owned.size.div_ceil(PAGE);
                    for p in start.max(first_page)..end.min(end_page as u32) {
                        if self.pages.entry(p * PAGE) & super::pages::ALIAS != 0
                            || self.blocks.locks.contains_key(&p)
                        {
                            continue;
                        }
                        ram.zero_ram(PhysAddr(p * PAGE), PAGE as usize)
                            .map_err(|_| 0x8025u16)?;
                    }
                }
            }
            _ => return Err(0x8001),
        }
        Ok(())
    }

    pub(super) fn memory_call(
        &mut self,
        r: &mut Registers,
        pool: &mut DpmiMemory,
        rt: &mut Runtime,
    ) -> Status<()> {
        let handle = DpmiHandle(pair(r.si(), r.di()));
        let size = pair(r.bx(), r.cx());
        match r.ax() {
            0x0500 | 0x050b => return self.information(r, pool, &mut rt.memory),
            0x0504..=0x0509 => return self.linear_call(r, pool, rt),
            0x0501 | 0x0503 => {
                let old = if r.ax() == 0x503 {
                    Some(pool.lookup(self.owner, handle).map_err(error)?)
                } else {
                    None
                };
                let mut backing = Backing::new(&mut rt.memory, pool);
                let a = if r.ax() == 0x501 {
                    backing.allocate(pool, self.owner, None, size, true)
                } else {
                    backing.resize(pool, self, handle, size, true)
                }?;
                self.remap(rt, old, Some(a), true)?;
                r.set_bx((a.linear.0 >> 16) as u16);
                r.set_cx(a.linear.0 as u16);
                r.set_si((a.handle.0 >> 16) as u16);
                r.set_di(a.handle.0 as u16);
            }
            0x0502 => {
                let a = pool.lookup(self.owner, handle).map_err(error)?;
                pool.free(self.owner, handle).map_err(error)?;
                self.remap(rt, Some(a), None, false)?;
            }
            0x050a => {
                let a = pool.lookup(self.owner, handle).map_err(error)?;
                r.set_bx((a.linear.0 >> 16) as u16);
                r.set_cx(a.linear.0 as u16);
                r.set_si((a.size >> 16) as u16);
                r.set_di(a.size as u16);
            }
            0x0600..=0x0603 | 0x0702 | 0x0703 => return self.region(r, pool, &mut rt.memory),
            0x0604 => {
                r.set_bx(0);
                r.set_cx(PAGE as u16);
            }
            0x0800 => return self.map_physical(rt, size, handle.0),
            0x0801 => return self.unmap_physical(rt, size),
            _ => return Err(0x8001),
        }
        Ok(())
    }
}
