//! Resident per-client mappings. The only physical frames exposed by a
//! mapping service are emulated devices and live, pinned DOS allocations.
use super::*;
use dpmi::{Allocation, DpmiHandle};
use std::rc::Rc;
use x86_cpu::managed_pages::{ACCESSED, DIRTY, FRAME, ManagedPages, PAGE, PRESENT, USER, WRITE};

const RW: u32 = PRESENT | USER | WRITE;
pub(super) const ALIAS: u32 = 1 << 9;

pub(super) fn initial(end: u32, base: u32) -> Status<ManagedPages> {
    let mut map = ManagedPages::new(end).map_err(|_| 0x8012u16)?;
    for a in (0..0x110000).step_by(PAGE as usize) {
        let permissions = if (0xf0000..0x100000).contains(&a) {
            PRESENT | USER
        } else {
            RW
        };
        map.set(a, a | permissions).map_err(|_| 0x8012u16)?;
    }
    // System table accesses are supervisor reads. The client cannot alias
    // this LDT, the XMS arena or a suspended parent's linear allocations.
    for a in (base..base + CLIENT_BYTES).step_by(PAGE as usize) {
        let permissions = if a < base + dpmi::LDT_SIZE {
            PRESENT | WRITE
        } else {
            RW
        };
        map.set(a, a | permissions).map_err(|_| 0x8012u16)?;
    }
    Ok(map)
}

fn span(a: Allocation, offset: u32, count: u32) -> Status<u32> {
    let first = offset / PAGE;
    if count == 0
        || first
            .checked_add(count)
            .is_none_or(|end| end > a.size.div_ceil(PAGE))
    {
        return Err(0x8025);
    }
    Ok(a.linear.0 + first * PAGE)
}

fn attribute(pte: u32) -> u16 {
    if pte & PRESENT == 0 {
        return 0;
    }
    let kind = if pte & ALIAS == 0 { 1 } else { 2 };
    kind | if pte & WRITE != 0 { 8 } else { 0 } | 0x10 | (pte & (ACCESSED | DIRTY)) as u16
}

impl Client {
    pub(super) fn page(&mut self, a: u32, entry: u32) -> Status<()> {
        self.pages.set(a, entry).map_err(|_| 0x8025)
    }

    fn release_alias(&mut self, addr: u32, rt: &mut Runtime) -> Status<()> {
        if let Some(lease) = self.blocks.aliases.remove(&addr)
            && Rc::strong_count(&lease) == 1
        {
            rt.dos
                .release_block_lease(&mut rt.memory, &lease, false)
                .map_err(|_| 0x8002u16)?;
        }
        Ok(())
    }

    pub(super) fn release_aliases(
        &mut self,
        dos: &mut dos_kernel::DosKernel,
        ram: &mut Memory,
    ) -> Machine<()> {
        for lease in std::mem::take(&mut self.blocks.aliases).into_values() {
            if Rc::strong_count(&lease) == 1 {
                dos.release_block_lease(ram, &lease, false)
                    .map_err(runtime_error)?;
            }
        }
        Ok(())
    }

    /// Resize commits are guest-atomic, including the lock counts, pinned
    /// aliases and A/D bits. The allocator never overlaps old and moved extents.
    pub(super) fn remap(
        &mut self,
        rt: &mut Runtime,
        old: Option<Allocation>,
        new: Option<Allocation>,
        commit: bool,
    ) -> Status<()> {
        let old_count = old.map_or(0, |a| a.size.div_ceil(PAGE));
        let new_count = new.map_or(0, |a| a.size.div_ceil(PAGE));
        if let Some(old) = old {
            for i in 0..old_count {
                let src = old.linear.0 + i * PAGE;
                if let Some(new) = new.filter(|_| i < new_count) {
                    let dst = new.linear.0 + i * PAGE;
                    if src == dst {
                        continue;
                    }
                    let pte = self.pages.entry(src);
                    let updated = if pte & ALIAS != 0 || pte & PRESENT == 0 {
                        pte
                    } else {
                        dst | (pte & !FRAME)
                    };
                    self.page(dst, updated)?;
                    if let Some(count) = self.blocks.locks.remove(&(src / PAGE)) {
                        self.blocks.locks.insert(dst / PAGE, count);
                    }
                    if let Some(lease) = self.blocks.aliases.remove(&src) {
                        self.blocks.aliases.insert(dst, lease);
                    }
                } else {
                    self.blocks.locks.remove(&(src / PAGE));
                    self.release_alias(src, rt)?;
                }
                self.page(src, 0)?;
            }
        }
        if let Some(new) = new {
            for i in old_count..new_count {
                let a = new.linear.0 + i * PAGE;
                self.page(a, if commit { a | RW } else { 0 })?;
            }
        }
        Ok(())
    }

    fn change_attribute(
        &mut self,
        rt: &mut Runtime,
        pool: &DpmiMemory,
        a: u32,
        attr: u16,
    ) -> Status<()> {
        let old = self.pages.entry(a);
        let kind = attr & 7;
        if !matches!(kind, 0 | 1 | 3) || attr & !0x7f != 0 {
            return Err(0x8021);
        }
        if kind == 3 && old & PRESENT == 0 {
            return Err(0x8002);
        }
        if kind == 0 {
            if self.blocks.locks.contains_key(&(a / PAGE)) {
                return Err(0x8002);
            }
            self.release_alias(a, rt)?;
            return self.page(a, 0);
        }
        let mut pte = old;
        if kind == 1 && (old & ALIAS != 0 || old & PRESENT == 0) {
            Backing::new(&mut rt.memory, pool)
                .clear(a, PAGE)
                .map_err(|_| 0x8013u16)?;
            self.release_alias(a, rt)?;
            pte = a | PRESENT | USER;
        }
        if attr & 8 != 0 {
            pte |= WRITE;
        } else {
            pte &= !WRITE;
        }
        if attr & 0x10 != 0 {
            pte = (pte & !(ACCESSED | DIRTY)) | (u32::from(attr) & (ACCESSED | DIRTY));
        }
        self.page(a, pte)
    }

    fn attributes(
        &mut self,
        r: &mut Registers,
        rt: &mut Runtime,
        pool: &DpmiMemory,
        a: Allocation,
    ) -> Status<()> {
        let get = r.ax() == 0x506;
        let count = r.ecx;
        if !get {
            r.ecx = 0;
        }
        let addr = span(a, r.ebx, count)?;
        let n = count as usize * 2;
        let buf = Pointer::new(r.es, r.edx);
        if get {
            let mut bytes = Vec::new();
            bytes.try_reserve_exact(n).map_err(|_| 0x8013u16)?;
            for i in 0..count {
                bytes
                    .extend_from_slice(&attribute(self.pages.entry(addr + i * PAGE)).to_le_bytes());
            }
            buf.write(self, &mut rt.memory, &bytes)?;
        } else {
            // Snapshot the input. An attribute update can uncommit its own buffer.
            let mut bytes = Vec::new();
            bytes.try_reserve_exact(n).map_err(|_| 0x8013u16)?;
            bytes.resize(n, 0);
            buf.read(self, &rt.memory, &mut bytes)?;
            for i in 0..count {
                let offset = i as usize * 2;
                let attr = u16::from_le_bytes([bytes[offset], bytes[offset + 1]]);
                self.change_attribute(rt, pool, addr + i * PAGE, attr)?;
                r.ecx += 1;
            }
        }
        Ok(())
    }

    fn map_aliases(&mut self, r: &Registers, rt: &mut Runtime, a: Allocation) -> Status<()> {
        if (r.ebx | r.edx) & !FRAME != 0 {
            return Err(0x8025);
        }
        let start = span(a, r.ebx, r.ecx)?;
        let size = r.ecx * PAGE;
        let end = r.edx.checked_add(size).ok_or(0x8003u16)?;
        let lease = if r.ax() == 0x508 {
            if super::linear::video_window(rt, r.edx, end).is_none() {
                return Err(0x8003);
            }
            None
        } else {
            if end > 0xa0000 {
                return Err(0x8003);
            }
            let extent = rt
                .dos
                .owned_block_containing_range(&mut rt.memory, PhysAddr(r.edx), size as usize)
                .map_err(|_| 0x8003u16)?
                .filter(|e| e.owner_psp_segment() == self.psp)
                .ok_or(0x8003u16)?;
            let seg = extent.data_segment();
            let offset = r.edx - (u32::from(seg) << 4);
            let lease = rt
                .dos
                .pin_owned_block_range(
                    &mut rt.memory,
                    seg,
                    self.psp,
                    offset as usize,
                    size as usize,
                )
                .map_err(|_| 0x8003u16)?
                .ok_or(0x8003u16)?;
            Some(Rc::new(lease))
        };
        for i in 0..r.ecx {
            let dst = start + i * PAGE;
            self.release_alias(dst, rt)?;
            if let Some(lease) = &lease {
                self.blocks.aliases.insert(dst, lease.clone());
            }
            self.page(dst, (r.edx + i * PAGE) | RW | ALIAS)?;
        }
        Ok(())
    }

    fn resize_selectors(
        &self,
        r: &Registers,
        rt: &Runtime,
        old: Allocation,
    ) -> Status<Vec<(u16, Descriptor)>> {
        let mut changes = Vec::new();
        if r.edx & 2 == 0 || r.edi == 0 {
            return Ok(changes);
        }
        if r.edi > 8192 {
            return Err(0x8021);
        }
        let src = Pointer::new(r.es, r.ebx);
        changes
            .try_reserve_exact(r.edi as usize)
            .map_err(|_| 0x8013u16)?;
        for i in 0..r.edi {
            let mut raw = [0; 2];
            src.advance(2 * i)?.read(self, &rt.memory, &mut raw)?;
            let sel = u16::from_le_bytes(raw);
            let d = self.ldt.client(sel)?;
            let key = if d.access & 0xc == 4 {
                if d.limit == u32::MAX || (!d.wide() && d.limit >= 0xffff) {
                    continue;
                }
                d.base.wrapping_add(d.limit).wrapping_add(1)
            } else {
                d.base
            };
            if key.wrapping_sub(old.linear.0) < old.size {
                changes.push((sel, d));
            }
        }
        Ok(changes)
    }

    pub(super) fn linear_call(
        &mut self,
        r: &mut Registers,
        pool: &mut DpmiMemory,
        rt: &mut Runtime,
    ) -> Status<()> {
        let handle = DpmiHandle(r.esi);
        let old = if r.ax() == 0x504 {
            None
        } else {
            Some(pool.lookup(self.owner, handle).map_err(|e| {
                if r.ax() == 0x507 {
                    r.ecx = 0;
                }
                linear::error(e)
            })?)
        };
        let mut changes = Vec::new();
        let a = match r.ax() {
            0x504 => {
                if r.edx & !1 != 0 {
                    return Err(0x8021);
                }
                let fixed = (r.ebx != 0).then_some(LinearAddr(r.ebx));
                Backing::new(&mut rt.memory, pool).allocate(
                    pool,
                    self.owner,
                    fixed,
                    r.ecx,
                    r.edx & 1 != 0,
                )
            }
            0x505 => {
                if r.edx & !3 != 0 {
                    return Err(0x8021);
                }
                changes = self.resize_selectors(r, rt, old.ok_or(0x8023u16)?)?;
                Backing::new(&mut rt.memory, pool).resize(pool, self, handle, r.ecx, r.edx & 1 != 0)
            }
            0x506 | 0x507 => return self.attributes(r, rt, pool, old.ok_or(0x8023u16)?),
            0x508 | 0x509 => return self.map_aliases(r, rt, old.ok_or(0x8023u16)?),
            _ => return Err(0x8001),
        }?;
        self.remap(rt, old, Some(a), r.edx & 1 != 0)?;
        if let Some(old) = old
            && old.linear != a.linear
        {
            for (sel, mut d) in changes {
                d.base = d.base.wrapping_add(a.linear.0.wrapping_sub(old.linear.0));
                self.ldt.change(&mut rt.memory, sel, Use::Client, d)?;
            }
        }
        r.ebx = a.linear.0;
        r.esi = a.handle.0;
        Ok(())
    }
}
