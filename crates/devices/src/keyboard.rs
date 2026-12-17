mod guest_ring;
mod standalone;

use self::{guest_ring::GuestRing, standalone::LocalEdits};
use crate::{DeviceAction, DeviceError, DispatchOutcome};
use guest_core::Registers;
use guest_core::{GuestMemory, MemoryError, PhysAddr};

const BDA_BASE: u32 = 0x0400;
const BUFFER_START_OFFSET: u16 = 0x001e;
const QUEUE_LEN: usize = 16;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct KeyStroke {
    pub ascii: u8,
    pub scan: u8,
}

impl KeyStroke {
    pub fn bios_word(self) -> u16 {
        u16::from_le_bytes([self.ascii, self.scan])
    }
}

/// The local view supports standalone input producers. Firmware calls always
/// take positions and key words from guest memory. Local producers publish
/// their edits against those live positions on the next queue operation.
/// The no-memory accessors describe the offline view. Use INT 16h to read
/// keys placed or edited directly by a guest.
#[derive(Clone, Debug)]
pub struct BiosKeyboard {
    queue: Vec<Option<KeyStroke>>,
    start: u16,
    head: usize,
    tail: usize,
    shift_flags: u8,
    pending: LocalEdits,
    initialized: bool,
}

impl Default for BiosKeyboard {
    fn default() -> Self {
        Self::new()
    }
}

impl BiosKeyboard {
    pub fn new() -> Self {
        Self {
            queue: vec![None; QUEUE_LEN],
            start: BUFFER_START_OFFSET,
            head: 0,
            tail: 0,
            shift_flags: 0,
            pending: LocalEdits::default(),
            initialized: false,
        }
    }

    pub(super) fn mark_bda_initialized(&mut self) {
        self.initialized = true;
        self.pending.get_mut().mark_published();
    }

    fn shift_status(&mut self, memory: &mut impl GuestMemory) -> Result<u8, MemoryError> {
        let address = PhysAddr(BDA_BASE + 0x17);
        self.pending.get_mut().publish_shift(memory)?;
        self.shift_flags = memory.read_u8(address)?;
        Ok(self.shift_flags)
    }

    // A raw device may be constructed without a machine POST. Bootstrap only
    // the untouched conventional layout in that case. Never repair an invalid
    // descriptor written by an already running guest.
    fn ring(
        &mut self,
        memory: &mut impl GuestMemory,
        function: u16,
    ) -> Result<GuestRing, DeviceError> {
        if !self.initialized {
            self.attach_conventional_if_needed(memory)?;
        }
        let mut ring = GuestRing::read(memory, function)?;
        self.mark_bda_initialized();
        let end = if ring.end == 0 {
            0x10000
        } else {
            usize::from(ring.end)
        };
        let slots = (end - usize::from(ring.start)) / 2;
        if ring.start != self.start || slots != self.queue.len() {
            self.queue.clear();
            self.queue.resize(slots, None);
            self.start = ring.start;
        }
        let pending = self.pending.get_mut();
        pending.publish_shift(memory)?;
        pending.publish_ring(&mut ring, memory, |slot, key| self.queue[slot] = Some(key))?;
        self.remember_positions(&ring);
        Ok(ring)
    }

    fn remember_positions(&mut self, ring: &GuestRing) {
        self.head = usize::from(ring.head - ring.start) / 2;
        self.tail = usize::from(ring.tail - ring.start) / 2;
    }

    pub(super) fn keys_empty(
        &mut self,
        memory: &mut impl GuestMemory,
    ) -> Result<bool, DeviceError> {
        Ok(self.ring(memory, 0x01)?.is_empty())
    }

    pub(super) fn can_accept_host_key(
        &mut self,
        memory: &mut impl GuestMemory,
    ) -> Result<bool, DeviceError> {
        self.ring(memory, 0x05)?.can_push(memory)
    }

    pub(super) fn push_to_bda(
        &mut self,
        key: KeyStroke,
        memory: &mut impl GuestMemory,
    ) -> Result<bool, DeviceError> {
        let mut ring = self.ring(memory, 0x05)?;
        let slot = self.tail;
        let accepted = ring.push(memory, key)?;
        if accepted {
            self.queue[slot] = Some(key);
        }
        self.remember_positions(&ring);
        Ok(accepted)
    }

    pub(super) fn dispatch_int16(
        &mut self,
        regs: &mut Registers,
        memory: &mut impl GuestMemory,
        outcome: &mut DispatchOutcome,
    ) -> Result<(), DeviceError> {
        let function = regs.ah();
        match function {
            0x00 | 0x01 | 0x10 | 0x11 => {
                let checking = function & 1 != 0;
                let mut ring = self.ring(memory, u16::from(function))?;
                loop {
                    // Filtering an enhanced-only word can free a slot for a
                    // staged producer that the full guest queue had deferred.
                    if ring.is_empty() && self.pending.get_mut().has_queue_edits() {
                        self.pending
                            .get_mut()
                            .publish_ring(&mut ring, memory, |slot, key| {
                                self.queue[slot] = Some(key);
                            })?;
                    }
                    let slot = usize::from(ring.head - ring.start) / 2;
                    let raw = if checking {
                        ring.peek(memory)?
                    } else {
                        ring.pop(memory)?
                    };
                    self.remember_positions(&ring);
                    let Some(raw) = raw else {
                        if checking {
                            regs.eflags |= 1 << 6;
                        } else {
                            outcome.actions.push(DeviceAction::AwaitKeyboard);
                        }
                        break;
                    };
                    self.queue[slot] = Some(raw);
                    let visible = bios_key_word(raw, function >= 0x10);
                    if checking && visible.is_none() {
                        ring.advance_head(memory)?;
                        self.remember_positions(&ring);
                    }
                    if let Some(word) = visible {
                        regs.set_ax(word);
                        if checking {
                            regs.eflags &= !(1 << 6);
                        }
                        break;
                    }
                }
            }
            0x02 => regs.set_al(self.shift_status(memory)?),
            // Bit 5 advertises enhanced functions 10h/11h/12h.
            0x09 => regs.set_al(1 << 5),
            0x12 => {
                let flags_2 = memory.read_u8(PhysAddr(BDA_BASE + 0x18))?;
                let flags_3 = memory.read_u8(PhysAddr(BDA_BASE + 0x96))?;
                let extended = (flags_2 & 0x73) | ((flags_2 & 0x04) << 5) | (flags_3 & 0x0c);
                regs.set_ax(u16::from(self.shift_status(memory)?) | (u16::from(extended) << 8));
            }
            0x05 => {
                let [ascii, scan] = regs.cx().to_le_bytes();
                regs.set_al(u8::from(
                    !self.push_to_bda(KeyStroke { ascii, scan }, memory)?,
                ));
            }
            // Unclaimed keyboard extensions and the unadvertised keyboard-ID query.
            _ => {}
        }
        Ok(())
    }
}

// IBM PC AT BIOS, KYBD.ASM (11/15/85), maps the stored scan/character
// pair on read. A traditional check skips enhanced-only entries.
fn bios_key_word(key: KeyStroke, enhanced: bool) -> Option<u16> {
    let KeyStroke {
        mut ascii,
        mut scan,
    } = key;
    if enhanced {
        if ascii == 0xf0 && scan != 0 {
            ascii = 0;
        }
    } else if scan == 0xe0 {
        scan = if matches!(ascii, 0x0a | 0x0d) {
            0x1c
        } else {
            0x35
        };
    } else if scan > 0x84 || (ascii == 0xf0 && scan != 0) {
        return None;
    } else if ascii == 0xe0 && scan != 0 {
        ascii = 0;
    }
    Some(u16::from_le_bytes([ascii, scan]))
}

#[cfg(test)]
#[path = "keyboard_tests.rs"]
mod tests;
