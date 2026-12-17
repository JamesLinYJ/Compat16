//! A second bus window onto the same VRAM used by VGA, banked VBE and scanout.
use super::{VIDEO_MEMORY_BYTES, VgaDevice};
use guest_core::memory::{Memory, MemoryMappedDevice};
use guest_core::{MemoryError, PhysAddr};
use std::rc::Rc;

struct LinearFramebuffer(VgaDevice);

impl VgaDevice {
    /// Publish the BIOS address only after the entire guest aperture is live.
    pub fn install_linear_framebuffer(
        &self,
        memory: &mut Memory,
        base: PhysAddr,
    ) -> Result<(), MemoryError> {
        if self.borrow().linear_base.is_some() || !base.0.is_multiple_of(4096) || base.0 < 0x100000
        {
            return Err(MemoryError::InvalidMapping);
        }
        memory.map_device(
            base,
            VIDEO_MEMORY_BYTES as u32,
            Rc::new(LinearFramebuffer(self.clone())),
        )?;
        self.borrow_mut().linear_base = Some(base);
        Ok(())
    }
}

fn span(offset: u32, length: usize) -> Result<std::ops::Range<usize>, MemoryError> {
    let start = offset as usize;
    let end = start
        .checked_add(length)
        .ok_or(MemoryError::AddressOverflow)?;
    if end > VIDEO_MEMORY_BYTES {
        return Err(MemoryError::InvalidMapping);
    }
    Ok(start..end)
}

impl MemoryMappedDevice for LinearFramebuffer {
    fn validate_read(&self, offset: u32, length: u32) -> Result<(), MemoryError> {
        span(offset, length as usize).map(drop)
    }

    fn validate_write(&self, offset: u32, length: u32) -> Result<(), MemoryError> {
        self.validate_read(offset, length)
    }

    fn read(&self, offset: u32, output: &mut [u8]) -> Result<(), MemoryError> {
        let range = span(offset, output.len())?;
        output.copy_from_slice(&self.0.borrow().vram[range]);
        Ok(())
    }

    fn write(&self, offset: u32, input: &[u8]) -> Result<(), MemoryError> {
        let range = span(offset, input.len())?;
        let mut state = self.0.borrow_mut();
        let dest = &mut state.vram[range];
        if dest != input {
            dest.copy_from_slice(input);
            state.mark_changed();
        }
        Ok(())
    }
}
