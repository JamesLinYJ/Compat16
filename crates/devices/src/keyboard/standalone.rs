//! Compatibility for callers that stage keyboard operations without guest memory.

use super::{BDA_BASE, BiosKeyboard, GuestRing, KeyStroke};
use crate::DeviceError;
use guest_core::{GuestMemory, MemoryError, PhysAddr};
use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Preserve shared access for sync_bda(&self) and give each device clone its
/// own pending edits. Firmware operations already have exclusive access.
#[derive(Debug, Default)]
pub(super) struct LocalEdits(Mutex<PendingEdits>);

impl LocalEdits {
    pub(super) fn get_mut(&mut self) -> &mut PendingEdits {
        self.0.get_mut().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock(&self) -> MutexGuard<'_, PendingEdits> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Clone for LocalEdits {
    fn clone(&self) -> Self {
        Self(Mutex::new(self.lock().clone()))
    }
}

#[derive(Clone, Copy, Debug)]
enum QueueEdit {
    Append(KeyStroke),
    Remove,
}

/// Before first publication the local snapshot owns its cursors. Afterwards
/// even a balanced append/remove pair moves both guest-visible cursors.
#[derive(Clone, Debug, Default)]
pub(super) struct PendingEdits {
    queue: VecDeque<QueueEdit>,
    published: bool,
    shift: Option<u8>,
}

impl PendingEdits {
    pub(super) fn mark_published(&mut self) {
        self.published = true;
    }

    pub(super) fn has_queue_edits(&self) -> bool {
        !self.queue.is_empty()
    }

    pub(super) fn publish_ring(
        &mut self,
        ring: &mut GuestRing,
        memory: &mut impl GuestMemory,
        mut remember: impl FnMut(usize, KeyStroke),
    ) -> Result<(), DeviceError> {
        while let Some(&edit) = self.queue.front() {
            match edit {
                QueueEdit::Append(key) => {
                    let slot = usize::from(ring.tail - ring.start) / 2;
                    if !ring.push(memory, key)? {
                        break;
                    }
                    remember(slot, key);
                }
                QueueEdit::Remove => {
                    if !ring.is_empty() {
                        ring.advance_head(memory)?;
                    }
                }
            }
            self.queue.pop_front();
        }
        Ok(())
    }

    pub(super) fn publish_shift(
        &mut self,
        memory: &mut impl GuestMemory,
    ) -> Result<(), MemoryError> {
        if let Some(flags) = self.shift {
            memory.write_u8(PhysAddr(BDA_BASE + 0x17), flags)?;
            self.shift = None;
        }
        Ok(())
    }
}

impl BiosKeyboard {
    pub fn push(&mut self, key: KeyStroke) -> bool {
        let next = (self.tail + 1) % self.queue.len();
        if next == self.head {
            return false;
        }
        self.queue[self.tail] = Some(key);
        self.tail = next;
        self.pending
            .get_mut()
            .queue
            .push_back(QueueEdit::Append(key));
        true
    }

    pub fn pop(&mut self) -> Option<KeyStroke> {
        let key = self.peek()?;
        let pending = self.pending.get_mut();
        if pending.published {
            pending.queue.push_back(QueueEdit::Remove);
        } else {
            pending.queue.pop_front();
        }
        self.head = (self.head + 1) % self.queue.len();
        Some(key)
    }

    /// Returns a locally supplied or observed key. A guest-authored slot may
    /// have no cached word; INT 16h reads that slot through guest memory.
    pub fn peek(&self) -> Option<KeyStroke> {
        if self.head == self.tail {
            None
        } else {
            self.queue[self.head]
        }
    }

    pub fn len(&self) -> usize {
        (self.tail + self.queue.len() - self.head) % self.queue.len()
    }
    pub fn is_empty(&self) -> bool {
        self.head == self.tail
    }
    pub fn shift_flags(&self) -> u8 {
        self.shift_flags
    }
    pub fn set_shift_flags(&mut self, flags: u8) {
        self.shift_flags = flags;
        self.pending.get_mut().shift = Some(flags);
    }

    pub(super) fn offsets(&self) -> ([u8; 2], [u8; 2]) {
        let head = self.start + (self.head * 2) as u16;
        let tail = self.start + (self.tail * 2) as u16;
        (head.to_le_bytes(), tail.to_le_bytes())
    }

    // BiosDevices::initialize has already set these fields on a real machine.
    // Standalone callers can start with blank RAM, or with a conventional
    // ring exported before the AT boundary words were used.
    pub(super) fn attach_conventional_if_needed(
        &mut self,
        memory: &mut impl GuestMemory,
    ) -> Result<(), MemoryError> {
        let bounds = PhysAddr(BDA_BASE + 0x80);
        if memory.read_u32(bounds)? != 0 {
            return Ok(());
        }
        let cursor_address = PhysAddr(BDA_BASE + 0x1a);
        let mut cursors = [0; 4];
        memory.read(cursor_address, &mut cursors)?;
        let [hl, hh, tl, th] = cursors;
        let conventional = |offset: u16| (0x1e..0x3e).contains(&offset) && offset & 1 == 0;
        if cursors == [0; 4] {
            let ([hl, hh], [tl, th]) = self.offsets();
            memory.validate_write(bounds, 4)?;
            memory.validate_write(cursor_address, 4)?;
            for (i, key) in self.queue.iter().enumerate() {
                if let Some(key) = key {
                    memory.write_u16(PhysAddr(BDA_BASE + 0x1e + 2 * i as u32), key.bios_word())?;
                }
            }
            self.pending.get_mut().publish_shift(memory)?;
            memory.write(cursor_address, &[hl, hh, tl, th])?;
            // The initialized cursors now include all offline pushes and pops.
            self.pending.get_mut().queue.clear();
        } else if !conventional(u16::from_le_bytes([hl, hh]))
            || !conventional(u16::from_le_bytes([tl, th]))
        {
            return Ok(()); // The common ring decoder reports the invalid descriptor.
        }
        memory.write(bounds, &[0x1e, 0, 0x3e, 0])
    }

    /// Export a detached keyboard. Once attached to a running machine, sync
    /// publishes only explicit local edits, leaving guest-authored keys intact.
    pub fn sync_bda(&self, memory: &mut impl GuestMemory) -> Result<(), MemoryError> {
        if self.initialized {
            let mut pending = self.pending.lock();
            pending.publish_shift(memory)?;
            if pending.has_queue_edits() {
                // The historical standalone API returns only memory errors.
                let as_memory_error = |error| match error {
                    DeviceError::Memory(error) => error,
                    _ => MemoryError::InvalidMapping,
                };
                let mut ring = GuestRing::read(memory, 0x05).map_err(as_memory_error)?;
                pending
                    .publish_ring(&mut ring, memory, |_, _| {})
                    .map_err(as_memory_error)?;
            }
            return Ok(());
        }
        let address = PhysAddr(BDA_BASE + u32::from(self.start));
        let ([hl, hh], [tl, th]) = self.offsets();
        let words: Vec<_> = self
            .queue
            .iter()
            .map(|k| k.unwrap_or_default())
            .flat_map(|k| [k.ascii, k.scan])
            .collect();
        memory.validate_write(PhysAddr(BDA_BASE + 0x17), 1)?;
        memory.validate_write(PhysAddr(BDA_BASE + 0x1a), 4)?;
        memory.validate_write(address, words.len())?;
        memory.write_u8(PhysAddr(BDA_BASE + 0x17), self.shift_flags)?;
        memory.write(address, &words)?;
        memory.write(PhysAddr(BDA_BASE + 0x1a), &[hl, hh, tl, th])?;
        let mut pending = self.pending.lock();
        pending.queue.clear();
        pending.shift = None;
        pending.mark_published();
        Ok(())
    }
}
