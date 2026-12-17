//! Per-client IA-32 LDT. Ownership is host metadata. Only the eight-byte
//! architectural records are visible to the processor's descriptor walker.
use guest_core::{GuestMemory, PhysAddr};
use std::collections::BTreeMap;

pub const LDT_SIZE: u32 = 65536;
const SLOTS: usize = LDT_SIZE as usize / 8;
const FIRST: usize = 16; // 000Dh alone may request indices 0..15.
pub type Status<T> = Result<T, u16>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    Client,
    Dos,
    Segment,
    Host,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Descriptor {
    pub base: u32,
    pub limit: u32,
    pub access: u8,
    pub flags: u8,
}

impl Descriptor {
    pub fn data(base: u32, limit: u32, wide: bool) -> Self {
        Self {
            base,
            limit,
            access: 0xf2,
            flags: if wide { 0x40 } else { 0 },
        }
    }

    pub fn code(base: u32, limit: u32, wide: bool) -> Self {
        Self {
            access: 0xfa,
            ..Self::data(base, limit, wide)
        }
    }

    pub fn wide(self) -> bool {
        self.flags & 0x40 != 0
    }
    pub fn present(self) -> bool {
        self.access & 0x80 != 0
    }
    pub fn executable(self) -> bool {
        self.access & 8 != 0
    }
    pub fn writable(self) -> bool {
        self.access & 0x0a == 2
    }

    pub fn with_limit(mut self, limit: u32) -> Status<Self> {
        if limit > 0xfffff && limit & 0xfff != 0xfff {
            return Err(0x8021);
        }
        self.flags = (self.flags & 0x7f) | if limit > 0xfffff { 0x80 } else { 0 };
        self.limit = limit;
        Ok(self)
    }

    pub fn with_rights(self, rights: u16) -> Status<Self> {
        let mut raw = self.bytes();
        raw[5] = rights as u8;
        raw[6] = (raw[6] & 0xf) | (((rights >> 8) as u8) & 0xf0);
        Self::from_bytes(raw)
    }

    pub fn from_bytes(raw: [u8; 8]) -> Status<Self> {
        let access = raw[5];
        let flags = raw[6] & 0xf0;
        if access & 0x70 != 0x70
            || (access & 0x80 != 0
                && (flags & 0x20 != 0 || (access & 8 != 0 && access & 0xe != 0xa)))
        {
            return Err(0x8021);
        }
        let base = u32::from_le_bytes([raw[2], raw[3], raw[4], raw[7]]);
        let low = u32::from_le_bytes([raw[0], raw[1], raw[6] & 0xf, 0]);
        let limit = if flags & 0x80 == 0 {
            low
        } else {
            (low << 12) | 0xfff
        };
        Ok(Self {
            base,
            limit,
            access,
            flags,
        })
    }

    pub fn bytes(self) -> [u8; 8] {
        let [a, b, c, d] = self.base.to_le_bytes();
        let low = if self.flags & 0x80 == 0 {
            self.limit
        } else {
            self.limit >> 12
        };
        let [x, y, z, _] = low.to_le_bytes();
        [x, y, a, b, c, self.access, (z & 0xf) | self.flags, d]
    }

    /// Resolve a caller buffer. The runtime checks the underlying pages too.
    pub fn range(self, offset: u32, len: usize, write: bool) -> Status<PhysAddr> {
        if !self.present()
            || (write && !self.writable())
            || (self.executable() && self.access & 2 == 0)
        {
            return Err(0x8022);
        }
        let last = offset
            .checked_add(u32::try_from(len.saturating_sub(1)).map_err(|_| 0x8025u16)?)
            .ok_or(0x8025u16)?;
        if self.access & 0xc == 4 {
            if offset <= self.limit || (!self.wide() && last > 0xffff) {
                return Err(0x8025);
            }
        } else if last > self.limit {
            return Err(0x8025);
        }
        let base = self.base.wrapping_add(offset);
        base.checked_add(last - offset).ok_or(0x8025u16)?;
        Ok(PhysAddr(base))
    }
}

#[derive(Clone, Copy)]
struct Slot {
    usage: Use,
    descriptor: Descriptor,
}

pub struct Descriptors {
    base: PhysAddr,
    slots: Vec<Option<Slot>>,
    free: [u64; SLOTS / 64],
    segments: BTreeMap<u16, u16>,
}

impl Descriptors {
    pub fn new(base: PhysAddr, ram: &mut impl GuestMemory) -> Status<Self> {
        ram.validate_write(base, LDT_SIZE as usize)
            .map_err(|_| 0x8010u16)?;
        let mut slots = Vec::new();
        slots.try_reserve_exact(SLOTS).map_err(|_| 0x8010u16)?;
        slots.resize(SLOTS, None);
        for offset in (0..LDT_SIZE).step_by(4096) {
            ram.write(PhysAddr(base.0 + offset), &[0; 4096])
                .map_err(|_| 0x8010u16)?;
        }
        Ok(Self {
            base,
            slots,
            free: [u64::MAX; SLOTS / 64],
            segments: BTreeMap::new(),
        })
    }

    pub fn base(&self) -> u32 {
        self.base.0
    }
    pub fn canonical(sel: u16) -> u16 {
        sel | 3
    }
    fn index(sel: u16) -> Status<usize> {
        if sel & 4 == 0 {
            Err(0x8022)
        } else {
            Ok(usize::from(sel >> 3))
        }
    }
    fn slot(&self, sel: u16) -> Status<Slot> {
        self.slots[Self::index(sel)?].ok_or(0x8022)
    }
    pub fn get(&self, sel: u16) -> Status<Descriptor> {
        Ok(self.slot(sel)?.descriptor)
    }
    pub fn usage(&self, sel: u16) -> Status<Use> {
        Ok(self.slot(sel)?.usage)
    }
    pub fn client(&self, sel: u16) -> Status<Descriptor> {
        if self.usage(sel)? != Use::Client {
            return Err(0x8022);
        }
        self.get(sel)
    }

    pub fn available(&self, sel: u16, count: u16) -> bool {
        let Ok(start) = Self::index(sel) else {
            return false;
        };
        self.slots
            .get(start..start + usize::from(count))
            .is_some_and(|s| s.iter().all(Option::is_none))
    }

    fn publish(
        &mut self,
        ram: &mut impl GuestMemory,
        index: usize,
        slot: Option<Slot>,
    ) -> Status<()> {
        let bytes = slot.map_or([0; 8], |s| {
            let mut raw = s.descriptor.bytes();
            // The host eagerly marks usable descriptors accessed. CPU reads
            // never have to write to the protected LDT through the data bus.
            if s.descriptor.present() {
                raw[5] |= 1;
            }
            raw
        });
        ram.write(PhysAddr(self.base.0 + index as u32 * 8), &bytes)
            .map_err(|_| 0x8010u16)?;
        self.slots[index] = slot;
        let mask = 1u64 << (index % 64);
        let free = &mut self.free[index / 64];
        if slot.is_none() {
            *free |= mask
        } else {
            *free &= !mask
        }
        Ok(())
    }

    pub fn allocate(
        &mut self,
        ram: &mut impl GuestMemory,
        count: u16,
        usage: Use,
        descriptor: Descriptor,
    ) -> Status<u16> {
        let count = usize::from(count);
        if count == 0 || count > SLOTS - FIRST {
            return Err(0x8011);
        }
        let mut start = FIRST;
        while start + count <= SLOTS {
            let bits = self.free[start / 64] & (u64::MAX << (start % 64));
            if bits == 0 {
                start = (start / 64 + 1) * 64;
                continue;
            }
            start = start / 64 * 64 + bits.trailing_zeros() as usize;
            if start + count > SLOTS {
                break;
            }
            if count > 1
                && let Some(used) = self.slots[start..start + count]
                    .iter()
                    .position(Option::is_some)
            {
                start += used + 1;
                continue;
            }
            for i in start..start + count {
                self.publish(ram, i, Some(Slot { usage, descriptor }))?;
            }
            return Ok((start as u16) * 8 + 7);
        }
        Err(0x8011)
    }
    pub fn specific(
        &mut self,
        ram: &mut impl GuestMemory,
        sel: u16,
        usage: Use,
        descriptor: Descriptor,
    ) -> Status<()> {
        let i = Self::index(sel)?;
        if self.slots[i].is_some() {
            return Err(0x8011);
        }
        self.publish(ram, i, Some(Slot { usage, descriptor }))
    }
    pub fn change(
        &mut self,
        ram: &mut impl GuestMemory,
        sel: u16,
        usage: Use,
        descriptor: Descriptor,
    ) -> Status<()> {
        if self.usage(sel)? != usage {
            return Err(0x8022);
        }
        self.publish(ram, Self::index(sel)?, Some(Slot { usage, descriptor }))
    }
    pub fn release(&mut self, ram: &mut impl GuestMemory, sel: u16, usage: Use) -> Status<()> {
        if self.usage(sel)? != usage {
            return Err(0x8022);
        }
        self.publish(ram, Self::index(sel)?, None)
    }
    pub fn segment(&mut self, ram: &mut impl GuestMemory, seg: u16) -> Status<u16> {
        if let Some(sel) = self.segments.get(&seg) {
            return Ok(*sel);
        }
        let sel = self.allocate(
            ram,
            1,
            Use::Segment,
            Descriptor::data(u32::from(seg) << 4, 0xffff, false),
        )?;
        self.segments.insert(seg, sel);
        Ok(sel)
    }
}
