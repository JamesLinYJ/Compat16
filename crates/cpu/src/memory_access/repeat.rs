//! A bounded REP engine for private, unobserved RAM. The ordered executor
//! remains responsible for faults, devices, single-stepping and address wrap.
use super::{CpuMemoryAccess, plain};
use crate::{
    AluOp, CpuError, DF, SegmentAccess, SegmentResolver, TF, alu_compute, apply_flags,
    read_register,
    registers::SegmentRegister,
    system::{CR0_AM, CR0_PG},
    write_register,
};
use guest_core::{GuestMemory, PhysAddr, Registers};

pub(crate) const BUDGET: u32 = 4096;
const MIN_ELEMENTS: u32 = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Operation {
    Movs,
    Cmps,
    Stos,
    Lods,
    Scas,
}

pub(crate) struct Request {
    pub operation: Operation,
    pub width: u8,
    pub address32: bool,
    pub source_segment: SegmentRegister,
    pub while_equal: bool,
}

/// Reuse at most two 16 KiB windows. They hold copies, never live guest
/// pointers, and their contents are refreshed even on a repeated dispatch.
#[derive(Default)]
pub(crate) struct RepeatUnit {
    source: Vec<u8>,
    destination: Vec<u8>,
    pub batches: u64,
    pub elements: u64,
}

/// Return the lowest byte of a contiguous sequence in either direction.
/// Wrapping on the final index update is legal, wrapping during access is not.
pub(crate) fn first_byte(
    index: u32,
    count: u32,
    width: u8,
    wide: bool,
    backwards: bool,
) -> Option<u32> {
    let index = if wide { index } else { index & 0xffff };
    let bytes = count.checked_mul(u32::from(width))?;
    let low = if backwards {
        index.checked_sub(bytes.checked_sub(u32::from(width))?)?
    } else {
        index
    };
    let high = low.checked_add(bytes.checked_sub(1)?)?;
    (wide || high <= 0xffff).then_some(low)
}

fn resize(window: &mut Vec<u8>, len: usize) -> bool {
    if len > window.len() && window.try_reserve_exact(len - window.len()).is_err() {
        return false;
    }
    window.resize(len, 0);
    true
}

fn little_endian(bytes: &[u8]) -> u32 {
    match *bytes {
        [x] => u32::from(x),
        [x, y] => u32::from(u16::from_le_bytes([x, y])),
        [x, y, z, w] => u32::from_le_bytes([x, y, z, w]),
        _ => unreachable!(),
    }
}

/// Find the first element that ends a CMPS or SCAS repetition, in guest
/// execution order. Byte arrays preserve unaligned little-endian elements.
/// Only equality matters here, signed and unsigned flags use the final pair.
fn stop_index<const N: usize>(
    source: Option<&[u8]>,
    destination: &[u8],
    accumulator: [u8; 4],
    backwards: bool,
    while_equal: bool,
) -> Option<usize> {
    let words = destination.as_chunks::<N>().0;
    let stops = |i: usize| {
        let equal = match source {
            Some(bytes) => bytes.as_chunks::<N>().0[i] == words[i],
            None => accumulator[..N] == words[i],
        };
        equal != while_equal
    };
    if while_equal && source == Some(destination) {
        return None;
    }
    let mut indices = 0..words.len();
    if backwards {
        indices.rposition(stops)
    } else {
        indices.position(stops)
    }
}

#[derive(Clone, Copy)]
struct Span {
    address: PhysAddr,
    identity: PhysAddr,
}

impl RepeatUnit {
    /// None always leaves registers and guest memory untouched. The two
    /// permission checks and the provider's opt-in all precede the first write.
    pub(crate) fn run<M: GuestMemory, S: SegmentResolver>(
        &mut self,
        bus: &mut CpuMemoryAccess<'_, M, S>,
        regs: &mut Registers,
        request: Request,
    ) -> Result<Option<bool>, CpuError> {
        let Request {
            operation,
            width,
            address32,
            source_segment,
            while_equal,
        } = request;
        let count = if address32 {
            regs.ecx
        } else {
            regs.ecx & 0xffff
        };
        if count < MIN_ELEMENTS
            || regs.eflags & (TF | (1 << 17)) != 0
            || (bus.system.cr0 & CR0_PG != 0 && bus.resolver.managed_pages().is_none())
            || bus.system.debug.control & 0xffff_00ff != 0
            || (bus.system.cr0 & CR0_AM != 0 && regs.eflags & (1 << 18) != 0)
        {
            return Ok(None);
        }
        let backwards = regs.eflags & DF != 0;
        let n = count.min(BUDGET);
        let step = usize::from(width);
        let len = n as usize * step;
        let writes = matches!(operation, Operation::Movs | Operation::Stos);
        let uses_source = matches!(
            operation,
            Operation::Movs | Operation::Cmps | Operation::Lods
        );
        let uses_destination = operation != Operation::Lods;
        let span = |segment, index, writable| {
            let offset = first_byte(index, n, width, address32, backwards)?;
            let address = plain::range(
                bus.system,
                regs,
                bus.resolver,
                segment,
                offset,
                len,
                SegmentAccess::Read,
            )?;
            if writable
                && plain::range(
                    bus.system,
                    regs,
                    bus.resolver,
                    segment,
                    offset,
                    len,
                    SegmentAccess::Write,
                ) != Some(address)
            {
                return None;
            }
            Some(Span {
                address,
                identity: bus.memory.plain_ram_identity(address, len)?,
            })
        };
        let source = if uses_source {
            let Some(s) = span(source_segment, regs.esi, false) else {
                return Ok(None);
            };
            Some(s)
        } else {
            None
        };
        let destination = if uses_destination {
            let Some(d) = span(SegmentRegister::Es, regs.edi, writes) else {
                return Ok(None);
            };
            Some(d)
        } else {
            None
        };
        // MOVS observes its own earlier writes on destructive overlap. A20
        // aliases must be compared by RAM identity, not linear address.
        if operation == Operation::Movs
            && let (Some(s), Some(d)) = (source, destination)
            && s.identity.0.abs_diff(d.identity.0) < len as u32
        {
            return Ok(None);
        }
        if let Some(s) = source
            && (!resize(&mut self.source, len)
                || !bus
                    .memory
                    .read_plain_data(s.address, &mut self.source, false)?)
        {
            return Ok(None);
        }
        if let Some(d) = destination
            && (!resize(&mut self.destination, len)
                || !bus
                    .memory
                    .read_plain_data(d.address, &mut self.destination, writes)?)
        {
            return Ok(None);
        }
        let mut done = n;
        let mut keep_going = true;
        match operation {
            Operation::Movs => bus
                .memory
                .write(destination.unwrap().address, &self.source)?,
            Operation::Stos => {
                match width {
                    1 => self.destination.fill(regs.eax as u8),
                    2 => self
                        .destination
                        .as_chunks_mut::<2>()
                        .0
                        .fill((regs.eax as u16).to_le_bytes()),
                    4 => self
                        .destination
                        .as_chunks_mut::<4>()
                        .0
                        .fill(regs.eax.to_le_bytes()),
                    _ => unreachable!(),
                }
                bus.memory
                    .write(destination.unwrap().address, &self.destination)?;
            }
            Operation::Lods => {
                let offset = if backwards { 0 } else { len - step };
                write_register(
                    regs,
                    0,
                    width,
                    little_endian(&self.source[offset..offset + step]),
                );
            }
            Operation::Cmps | Operation::Scas => {
                let left = source.map(|_| self.source.as_slice());
                let right = self.destination.as_slice();
                let acc = regs.eax.to_le_bytes();
                let stop = match width {
                    1 => stop_index::<1>(left, right, acc, backwards, while_equal),
                    2 => stop_index::<2>(left, right, acc, backwards, while_equal),
                    4 => stop_index::<4>(left, right, acc, backwards, while_equal),
                    _ => unreachable!(),
                };
                let index = stop.unwrap_or(if backwards { 0 } else { n as usize - 1 });
                if stop.is_some() {
                    keep_going = false;
                    done = if backwards {
                        n - index as u32
                    } else {
                        index as u32 + 1
                    };
                }
                let at = index * step;
                let a = if let Some(bytes) = left {
                    little_endian(&bytes[at..at + step])
                } else {
                    read_register(regs, 0, width)
                };
                let b = little_endian(&right[at..at + step]);
                let (_, mask, flags) = alu_compute(regs, AluOp::Cmp, a, b, width);
                apply_flags(regs, mask, flags);
            }
        }
        let bytes = done * u32::from(width);
        let delta = if backwards {
            bytes.wrapping_neg()
        } else {
            bytes
        };
        let address_width = if address32 { 4 } else { 2 };
        if uses_source {
            write_register(regs, 6, address_width, regs.esi.wrapping_add(delta));
        }
        if uses_destination {
            write_register(regs, 7, address_width, regs.edi.wrapping_add(delta));
        }
        write_register(regs, 1, address_width, count - done);
        self.batches = self.batches.saturating_add(1);
        self.elements = self.elements.saturating_add(u64::from(done));
        Ok(Some(done < count && keep_going))
    }
}
