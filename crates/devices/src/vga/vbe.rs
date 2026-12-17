//! Banked VBE and optional linear access to the packed-pixel adapter.

mod control;
mod info;

pub use info::{mode_info_block, protected_controller_block};

use super::VgaDevice;
use crate::DeviceError;
use guest_core::{GuestMemory, PhysAddr, Registers, real_address};

const VBE_FUNCTION: u8 = 0x4f;
pub const VBE_SUCCESS: u16 = 0x004f;
pub const VBE_FAILURE: u16 = 0x014f;

/// Dispatch INT 10h VBE functions. Unknown VBE functions return the standard
/// VBE failure status; non-VBE BIOS calls are left to the caller.
pub fn dispatch(
    vga: &VgaDevice,
    regs: &mut Registers,
    memory: &mut impl GuestMemory,
) -> Result<bool, DeviceError> {
    if regs.ah() != VBE_FUNCTION {
        return Ok(false);
    }

    match regs.al() {
        0x00 => dispatch_controller_info(vga, regs, memory)?,
        0x01 => dispatch_mode_info(vga, regs, memory)?,
        0x02 => control::set_mode(vga, regs),
        0x03 => control::get_mode(vga, regs),
        0x04 => super::vbe_state::dispatch_state(vga, regs, memory)?,
        0x05..=0x08 => control::dispatch(vga, regs),
        0x09 if vga.borrow().linear_base.is_some() => palette(vga, regs, memory)?,
        _ => regs.set_ax(VBE_FAILURE),
    }
    Ok(true)
}

fn dispatch_controller_info(
    vga: &VgaDevice,
    regs: &mut Registers,
    memory: &mut impl GuestMemory,
) -> Result<(), DeviceError> {
    let address = real_address(regs.es, regs.di()).0;
    if vga.borrow().linear_base.is_some() {
        let mut signature = [0; 4];
        memory.read(PhysAddr(address), &mut signature)?;
        if signature == *b"VBE2" {
            let Some(block) = info::extended_controller_block(address) else {
                regs.set_ax(VBE_FAILURE);
                return Ok(());
            };
            write_guest_block(memory, address, &block)?;
            regs.set_ax(VBE_SUCCESS);
            return Ok(());
        }
    }
    let Some(block) = info::controller_block(address) else {
        regs.set_ax(VBE_FAILURE);
        return Ok(());
    };
    write_guest_block(memory, address, &block)?;
    regs.set_ax(VBE_SUCCESS);
    Ok(())
}

fn dispatch_mode_info(
    vga: &VgaDevice,
    regs: &mut Registers,
    memory: &mut impl GuestMemory,
) -> Result<(), DeviceError> {
    let block = match vga.borrow().linear_base {
        Some(base) => info::linear_mode_info(regs.cx(), base.0),
        None => info::mode_info_block(regs.cx()),
    };
    let Some(block) = block else {
        regs.set_ax(VBE_FAILURE);
        return Ok(());
    };
    let address = real_address(regs.es, regs.di()).0;
    write_guest_block(memory, address, &block)?;
    regs.set_ax(VBE_SUCCESS);
    Ok(())
}

fn palette(
    vga: &VgaDevice,
    regs: &mut Registers,
    memory: &mut impl GuestMemory,
) -> Result<(), DeviceError> {
    let first = usize::from(regs.dx());
    let count = usize::from(regs.cx());
    if matches!(regs.bl(), 2 | 3) {
        regs.set_ax(0x024f); // No secondary palette.
        return Ok(());
    }
    if count == 0 || first + count > 256 || !matches!(regs.bl(), 0 | 1 | 0x80) {
        fail(regs);
        return Ok(());
    }
    let addr = real_address(regs.es, regs.di());
    let mut scratch = [[0u8; 4]; 256];
    let entries = &mut scratch[..count];
    // Snapshot guest bytes before borrowing the adapter. A guest may put
    // its palette buffer inside a VGA window on the same memory bus.
    if regs.bl() == 1 {
        {
            let state = vga.borrow();
            for (entry, &[r, g, b]) in entries.iter_mut().zip(&state.palette[first..]) {
                *entry = [b, g, r, 0];
            }
        }
        write_guest_block(memory, addr.0, entries.as_flattened())?;
    } else {
        memory.read(addr, entries.as_flattened_mut())?;
        let mut state = vga.borrow_mut();
        let mut changed = false;
        for (dst, &[b, g, r, _]) in state.palette[first..].iter_mut().zip(entries.iter()) {
            let rgb = [r & 63, g & 63, b & 63];
            changed |= *dst != rgb;
            *dst = rgb;
        }
        if changed {
            state.mark_changed();
        }
    }
    succeed(regs);
    Ok(())
}

fn write_guest_block(
    memory: &mut impl GuestMemory,
    address: u32,
    bytes: &[u8],
) -> Result<(), DeviceError> {
    let address = PhysAddr(address);
    memory.validate_write(address, bytes.len())?;
    memory.write(address, bytes)?;
    Ok(())
}

pub(super) fn fail(regs: &mut Registers) {
    regs.set_ax(VBE_FAILURE);
}

pub(super) fn succeed(regs: &mut Registers) {
    regs.set_ax(VBE_SUCCESS);
}

#[cfg(test)]
#[path = "vbe/tests.rs"]
mod tests;
