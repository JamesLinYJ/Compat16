//! The AT BIOS ring is addressed by offsets in segment 0040, including after relocation.

use super::KeyStroke;
use crate::{BDA_BASE, DeviceError};
use guest_core::{GuestMemory, PhysAddr};

const HEAD: u16 = 0x1a;
const TAIL: u16 = 0x1c;
const BOUNDS: u16 = 0x80;

fn address(offset: u16) -> PhysAddr {
    PhysAddr(BDA_BASE + u32::from(offset))
}

pub(super) struct GuestRing {
    pub(super) start: u16,
    pub(super) end: u16,
    pub(super) head: u16,
    pub(super) tail: u16,
}

impl GuestRing {
    pub(super) fn read(memory: &impl GuestMemory, function: u16) -> Result<Self, DeviceError> {
        let mut positions = [0; 4];
        let mut bounds = [0; 4];
        memory.validate_read(address(HEAD), positions.len())?;
        memory.validate_read(address(BOUNDS), bounds.len())?;
        memory.read(address(HEAD), &mut positions)?;
        memory.read(address(BOUNDS), &mut bounds)?;
        let head = u16::from_le_bytes([positions[0], positions[1]]);
        let tail = u16::from_le_bytes([positions[2], positions[3]]);
        let start = u16::from_le_bytes([bounds[0], bounds[1]]);
        let end = u16::from_le_bytes([bounds[2], bounds[3]]);

        // Alignment is relative to the first slot. An odd start is legal on x86.
        // A malformed ring must never turn a keystroke into a keyboard control write.
        // IBM AT advances offsets as WORDs: an exclusive end of 0000h also
        // represents the boundary just after the word at FFFEh.
        let limit = if end == 0 { 0x1_0000 } else { u32::from(end) };
        let valid_slot =
            |offset| start <= offset && u32::from(offset) < limit && (offset ^ start) & 1 == 0;
        let overlaps_controls = [(0x17_u16, 0x1e), (0x80, 0x84), (0x96, 0x98)].iter().any(
            |&(control_start, control_end)| start < control_end && u32::from(control_start) < limit,
        );
        if !valid_slot(head) || !valid_slot(tail) || (end ^ start) & 1 != 0 || overlaps_controls {
            return Err(DeviceError::InvalidRequest {
                interrupt: 0x16,
                function,
                detail: "invalid BIOS data area keyboard ring layout or cursor",
            });
        }
        Ok(Self {
            start,
            end,
            head,
            tail,
        })
    }

    pub(super) fn is_empty(&self) -> bool {
        self.head == self.tail
    }

    fn next(&self, offset: u16) -> u16 {
        let next = offset.wrapping_add(2);
        if next == self.end { self.start } else { next }
    }

    pub(super) fn peek(&self, memory: &impl GuestMemory) -> Result<Option<KeyStroke>, DeviceError> {
        if self.is_empty() {
            return Ok(None);
        }
        let [ascii, scan] = memory.read_u16(address(self.head))?.to_le_bytes();
        Ok(Some(KeyStroke { ascii, scan }))
    }

    pub(super) fn pop(
        &mut self,
        memory: &mut impl GuestMemory,
    ) -> Result<Option<KeyStroke>, DeviceError> {
        if self.is_empty() {
            return Ok(None);
        }
        memory.validate_write(address(HEAD), 2)?;
        let key = self.peek(memory)?;
        self.advance_head(memory)?;
        Ok(key)
    }

    /// Consume a nonempty head which the caller already inspected. Re-reading
    /// its word could observe a second device read when filtering legacy keys.
    pub(super) fn advance_head(
        &mut self,
        memory: &mut impl GuestMemory,
    ) -> Result<(), DeviceError> {
        debug_assert!(!self.is_empty());
        let next = self.next(self.head);
        memory.write_u16(address(HEAD), next)?;
        self.head = next;
        Ok(())
    }

    /// Check capacity and both write ranges before the caller takes ownership
    /// of an external key. The producer may only publish into this tail slot.
    pub(super) fn can_push(&self, memory: &impl GuestMemory) -> Result<bool, DeviceError> {
        if self.next(self.tail) == self.head {
            return Ok(false);
        }
        memory.validate_write(address(self.tail), 2)?;
        memory.validate_write(address(TAIL), 2)?;
        Ok(true)
    }

    pub(super) fn push(
        &mut self,
        memory: &mut impl GuestMemory,
        key: KeyStroke,
    ) -> Result<bool, DeviceError> {
        if !self.can_push(memory)? {
            return Ok(false);
        }
        let next = self.next(self.tail);
        let slot = address(self.tail);
        // The slot is outside the live FIFO until the tail store succeeds.
        memory.write_u16(slot, key.bios_word())?;
        memory.write_u16(address(TAIL), next)?;
        self.tail = next;
        Ok(true)
    }
}

#[cfg(test)]
#[path = "guest_ring_tests.rs"]
mod tests;
