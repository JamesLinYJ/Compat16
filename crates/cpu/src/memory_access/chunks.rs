//! Ordered guest-bus segments. The usual access has one physical span and
//! requires no heap allocation for its read or write list.
use super::{CpuError, MemoryError, PhysicalChunk};

#[derive(Default)]
pub(super) enum Chunks {
    #[default]
    Empty,
    Single(PhysicalChunk),
    Split(Vec<PhysicalChunk>),
}

impl std::ops::Deref for Chunks {
    type Target = [PhysicalChunk];
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Empty => &[],
            Self::Single(chunk) => std::slice::from_ref(chunk),
            Self::Split(chunks) => chunks,
        }
    }
}

impl<'a> IntoIterator for &'a Chunks {
    type Item = &'a PhysicalChunk;
    type IntoIter = std::slice::Iter<'a, PhysicalChunk>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl Chunks {
    /// Join only neighbors in both physical and buffer order. Physical address
    /// FFFF_FFFF followed by zero is a discontinuity, even on a 32-bit guest.
    pub(super) fn append(&mut self, next: PhysicalChunk) -> Result<(), CpuError> {
        let previous = match self {
            Self::Empty => {
                *self = Self::Single(next);
                return Ok(());
            }
            Self::Single(chunk) => chunk,
            Self::Split(chunks) => chunks.last_mut().expect("split access has two spans"),
        };
        if u64::from(previous.address.0).checked_add(previous.len as u64)
            == Some(u64::from(next.address.0))
            && previous.buffer_offset.checked_add(previous.len) == Some(next.buffer_offset)
        {
            previous.len = previous
                .len
                .checked_add(next.len)
                .ok_or(CpuError::Memory(MemoryError::AddressOverflow))?;
            return Ok(());
        }
        match self {
            Self::Single(first) => {
                let mut chunks = Vec::new();
                chunks
                    .try_reserve_exact(2)
                    .map_err(|_| MemoryError::AllocationFailed)?;
                chunks.push(*first);
                chunks.push(next);
                *self = Self::Split(chunks);
            }
            Self::Split(chunks) => {
                chunks
                    .try_reserve(1)
                    .map_err(|_| MemoryError::AllocationFailed)?;
                chunks.push(next);
            }
            Self::Empty => unreachable!(),
        }
        Ok(())
    }

    pub(super) fn try_clone(&self) -> Result<Self, CpuError> {
        Ok(match self {
            Self::Empty => Self::Empty,
            Self::Single(span) => Self::Single(*span),
            Self::Split(chunks) => {
                let mut copy = Vec::new();
                copy.try_reserve_exact(chunks.len())
                    .map_err(|_| MemoryError::AllocationFailed)?;
                copy.extend_from_slice(chunks);
                Self::Split(copy)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use guest_core::PhysAddr;

    fn span(at: u32, offset: usize) -> PhysicalChunk {
        PhysicalChunk {
            address: PhysAddr(at),
            buffer_offset: offset,
            len: 1,
        }
    }

    #[test]
    fn inline_then_split_keeps_address_and_buffer_order() {
        let mut chunks = Chunks::default();
        for n in 0..4 {
            chunks.append(span(u32::MAX - 3 + n, n as usize)).unwrap();
        }
        assert!(matches!(chunks, Chunks::Single(_)));
        assert_eq!(chunks[0].len, 4);
        chunks.append(span(0, 4)).unwrap();
        chunks.append(span(1, 5)).unwrap();
        chunks.append(span(2, 7)).unwrap();
        assert_eq!(chunks.len(), 3);
        assert_eq!(
            (chunks[1].address, chunks[1].buffer_offset, chunks[1].len),
            (PhysAddr(0), 4, 2)
        );
        assert_eq!(chunks[2], span(2, 7));
        assert_eq!(&*chunks.try_clone().unwrap(), &*chunks);
    }
}
