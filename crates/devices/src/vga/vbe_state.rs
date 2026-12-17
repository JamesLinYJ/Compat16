//! INT 10h VBE save/restore dispatch.

#[path = "vbe_state_codec.rs"]
mod codec;

use super::VgaDevice;
use crate::DeviceError;
use guest_core::{GuestMemory, Registers};

use codec::{apply_state, block_count, encode_state, read_and_decode_state};

const SUCCESS: u16 = 0x004f;
const FAILURE: u16 = 0x014f;

/// Handle INT 10h AX=4F04h. The VBE interface preserves all registers except
/// AX, and returns BX only for the DL=00h size query. Invalid masks,
/// unsupported subfunctions, and malformed save buffers are ordinary VBE
/// failures; guest-memory faults retain their typed `DeviceError::Memory`.
pub(super) fn dispatch_state(
    vga: &VgaDevice,
    regs: &mut Registers,
    memory: &mut impl GuestMemory,
) -> Result<(), DeviceError> {
    let (segment, offset) = (regs.es, regs.bx());
    dispatch_buffered(
        vga,
        regs,
        memory,
        |memory, bytes| codec::read_far_buffer(memory, segment, offset, bytes),
        |memory, bytes| codec::write_far_buffer(memory, segment, offset, bytes),
    )
}

pub(crate) fn dispatch_buffered<M: GuestMemory, E: From<DeviceError>>(
    vga: &VgaDevice,
    regs: &mut Registers,
    memory: &mut M,
    mut read: impl FnMut(&M, &mut [u8]) -> Result<(), E>,
    write: impl FnOnce(&mut M, &[u8]) -> Result<(), E>,
) -> Result<(), E> {
    let requested = regs.cx();
    if requested & !codec::SUPPORTED_STATE_MASK != 0 {
        regs.set_ax(FAILURE);
        return Ok(());
    }

    match regs.dl() {
        0 => {
            let Some(blocks) = block_count(requested) else {
                regs.set_ax(FAILURE);
                return Ok(());
            };
            regs.set_bx(blocks);
            regs.set_ax(SUCCESS);
        }
        1 | 2 if requested == 0 => regs.set_ax(SUCCESS),
        1 => {
            let encoded = {
                let state = vga.borrow();
                let Some(bytes) = encode_state(&state, requested, memory)? else {
                    regs.set_ax(FAILURE);
                    return Ok(());
                };
                bytes
            };
            write(memory, &encoded)?;
            regs.set_ax(SUCCESS);
        }
        2 => {
            let Some(snapshot) = read_and_decode_state(requested, |bytes| read(memory, bytes))?
            else {
                regs.set_ax(FAILURE);
                return Ok(());
            };
            let restored = apply_state(vga, memory, requested, snapshot)?;
            regs.set_ax(if restored { SUCCESS } else { FAILURE });
        }
        _ => regs.set_ax(FAILURE),
    }
    Ok(())
}

#[cfg(test)]
#[path = "vbe_state_tests.rs"]
mod tests;
