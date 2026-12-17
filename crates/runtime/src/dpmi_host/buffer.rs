//! DPMI services see selector-relative buffers. Consecutive bytes can
//! cross from RAM into a DOS or device alias without contiguous frames.
use super::*;
use std::ops::Range;
use x86_cpu::managed_pages::PAGE;

impl Pointer {
    pub(super) fn new(selector: u16, offset: u32) -> Self {
        Self { selector, offset }
    }

    pub(super) fn advance(self, n: u32) -> Status<Self> {
        Ok(Self::new(
            self.selector,
            self.offset.checked_add(n).ok_or(0x8025u16)?,
        ))
    }

    fn linear(self, c: &Client, len: usize, write: bool) -> Status<u32> {
        Ok(c.ldt.get(self.selector)?.range(self.offset, len, write)?.0)
    }

    /// All lengths have already been checked against the descriptor and
    /// against the end of linear memory. No allocation on the common path.
    fn chunks(
        start: u32,
        len: usize,
        mut visit: impl FnMut(u32, Range<usize>) -> Status<()>,
    ) -> Status<()> {
        let mut i = 0;
        while i < len {
            let addr = start + i as u32;
            let end = len.min(i + (PAGE - addr % PAGE) as usize);
            visit(addr, i..end)?;
            i = end;
        }
        Ok(())
    }

    pub(super) fn check_write(self, c: &Client, ram: &Memory, len: usize) -> Status<()> {
        Self::chunks(self.linear(c, len, true)?, len, |addr, range| {
            let target = c.pages.probe_client(addr, true).ok_or(0x8025u16)?;
            ram.validate_write(target, range.len()).map_err(|_| 0x8025)
        })
    }

    pub(super) fn read(self, c: &Client, ram: &Memory, out: &mut [u8]) -> Status<()> {
        Self::chunks(
            self.linear(c, out.len(), false)?,
            out.len(),
            |addr, range| {
                let src = c.pages.access_client(addr, false).ok_or(0x8025u16)?;
                ram.read(src, &mut out[range]).map_err(|_| 0x8025)
            },
        )
    }

    pub(super) fn write(self, c: &Client, ram: &mut Memory, data: &[u8]) -> Status<()> {
        let addr = self.linear(c, data.len(), true)?;
        if data.len() > (PAGE - addr % PAGE) as usize {
            self.check_write(c, ram, data.len())?;
        }
        Self::chunks(addr, data.len(), |addr, range| {
            let dst = c.pages.access_client(addr, true).ok_or(0x8025u16)?;
            ram.write(dst, &data[range]).map_err(|_| 0x8025)
        })
    }
}
