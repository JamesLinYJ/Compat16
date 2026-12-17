//! Bounded decode reuse; instruction fetches still validate every current byte.

use super::{DecodedInstruction, MAX_INSTRUCTION_LENGTH};

const CACHE_SLOTS: usize = 64;
const SETS: usize = CACHE_SLOTS / 2;

#[derive(Clone, Copy)]
pub(super) struct Entry {
    cs: u16,
    ip: u32,
    bits: u32,
    protected_eip32: bool,
    pub(super) bytes: [u8; MAX_INSTRUCTION_LENGTH],
    pub(super) decoded: DecodedInstruction,
}

/// Two ways per set, one replacement bit per pair. The primary index is
/// unchanged so code that fits the original direct mapping retains locality.
/// Reuse requires a fresh check of every instruction byte. Providers that
/// cannot certify a contiguous plain RAM window retain byte-ordered fetch.
pub(crate) struct DecodeCache {
    entries: [Option<Entry>; CACHE_SLOTS],
    next_way: [bool; SETS],
    last: usize,
    // Keep derived JIT IR out of the byte-fetch entries: interpreter hits
    // should neither copy JIT metadata nor enlarge their hot cache lines.
    #[cfg(all(windows, any(target_arch = "aarch64", target_arch = "x86_64")))]
    integer_ir: [Option<Option<compat16_jit::Instruction>>; CACHE_SLOTS],
    // Test fixtures can retain this CPU/cache while suppressing both lookup
    // and insertion. Normal construction always enables reuse.
    #[cfg(test)]
    pub(crate) bypass: bool,
}

impl Default for DecodeCache {
    fn default() -> Self {
        Self {
            entries: [None; CACHE_SLOTS],
            next_way: [false; SETS],
            last: 0,
            #[cfg(all(windows, any(target_arch = "aarch64", target_arch = "x86_64")))]
            integer_ir: [None; CACHE_SLOTS],
            #[cfg(test)]
            bypass: false,
        }
    }
}

impl DecodeCache {
    /// A decoded instruction and its translated register IR share one tag.
    /// Recheck current permissions, physical mapping and bytes on every hit.
    /// Never read a longer window than the candidate and never cache a pointer.
    pub(crate) fn fetch_plain(
        &mut self,
        system: &crate::system::CpuSystem,
        regs: &guest_core::Registers,
        memory: &impl guest_core::GuestMemory,
        resolver: &impl crate::SegmentResolver,
        ip: u32,
        (bits, protected_ip): (u32, bool),
    ) -> Result<Option<DecodedInstruction>, crate::CpuError> {
        #[cfg(test)]
        if self.bypass {
            return Ok(None);
        }
        let Some(entry) = self.lookup(regs.cs, ip, bits, protected_ip) else {
            return Ok(None);
        };
        let length = entry.decoded.instruction.len();
        let Some(address) = crate::memory_access::plain::range(
            system,
            regs,
            resolver,
            crate::registers::SegmentRegister::Cs,
            ip,
            length,
            crate::SegmentAccess::Execute,
        ) else {
            return Ok(None);
        };
        let mut bytes = [0; MAX_INSTRUCTION_LENGTH];
        if memory.read_plain_code(address, &mut bytes[..length])?
            && bytes[..length] == entry.bytes[..length]
        {
            return Ok(Some(entry.decoded));
        }
        Ok(None)
    }

    // Consulted only immediately after successful checked decode. Replacing
    // an entry clears its derived IR, so rewritten bytes, remapping and code
    // width changes retain the decoder's existing invalidation contract.
    #[cfg(all(windows, any(target_arch = "aarch64", target_arch = "x86_64")))]
    pub(crate) fn integer_ir(&self, cs: u16, ip: u32) -> Option<Option<compat16_jit::Instruction>> {
        #[cfg(test)]
        if self.bypass {
            return None;
        }
        let slot = self.last;
        self.entries[slot]
            .as_ref()
            .filter(|entry| entry.cs == cs && entry.ip == ip)
            .and_then(|_| self.integer_ir[slot])
    }

    #[cfg(all(windows, any(target_arch = "aarch64", target_arch = "x86_64")))]
    pub(crate) fn set_integer_ir(
        &mut self,
        cs: u16,
        ip: u32,
        ir: Option<compat16_jit::Instruction>,
    ) {
        #[cfg(test)]
        if self.bypass {
            return;
        }
        let slot = self.last;
        if let Some(entry) = self.entries[slot].as_ref()
            && entry.cs == cs
            && entry.ip == ip
        {
            self.integer_ir[slot] = Some(ir);
        }
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.iter().all(Option::is_none)
    }

    fn slot(cs: u16, ip: u32) -> usize {
        (ip ^ ip.rotate_right(6) ^ u32::from(cs).rotate_left(3)) as usize & (CACHE_SLOTS - 1)
    }

    fn find(&self, cs: u16, ip: u32) -> Option<usize> {
        let first = Self::slot(cs, ip);
        let matches = |entry: &Entry| entry.cs == cs && entry.ip == ip;
        if self.entries[first].as_ref().is_some_and(matches) {
            Some(first)
        } else {
            let second = first ^ SETS;
            self.entries[second]
                .as_ref()
                .is_some_and(matches)
                .then_some(second)
        }
    }

    fn touch(&mut self, slot: usize) {
        self.last = slot;
        self.next_way[slot & (SETS - 1)] = slot < SETS;
    }

    fn replacement(&self, cs: u16, ip: u32) -> usize {
        // One entry per logical address. A width change or code rewrite
        // always replaces its old decoded instruction and the corresponding IR.
        if let Some(slot) = self.find(cs, ip) {
            return slot;
        }
        let first = Self::slot(cs, ip);
        let second = first ^ SETS;
        if self.entries[first].is_none() {
            return first;
        }
        if self.entries[second].is_none() {
            return second;
        }
        let set = first & (SETS - 1);
        set + usize::from(self.next_way[set]) * SETS
    }

    pub(super) fn lookup(
        &mut self,
        cs: u16,
        ip: u32,
        bits: u32,
        protected_eip32: bool,
    ) -> Option<Entry> {
        let slot = self.find(cs, ip)?;
        let entry = self.entries[slot]?;
        if entry.bits != bits || entry.protected_eip32 != protected_eip32 {
            return None;
        }
        self.touch(slot);
        Some(entry)
    }

    pub(super) fn insert(
        &mut self,
        cs: u16,
        bits: u32,
        protected_eip32: bool,
        bytes: [u8; MAX_INSTRUCTION_LENGTH],
        decoded: DecodedInstruction,
    ) {
        let slot = self.replacement(cs, decoded.start_ip);
        self.touch(slot);
        self.entries[slot] = Some(Entry {
            cs,
            ip: decoded.start_ip,
            bits,
            protected_eip32,
            bytes,
            decoded,
        });
        #[cfg(all(windows, any(target_arch = "aarch64", target_arch = "x86_64")))]
        {
            self.integer_ir[slot] = None;
        }
    }
}
