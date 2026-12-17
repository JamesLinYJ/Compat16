//! VBE mode and display control functions.

use crate::vga::{SVGA_BANK_BYTES, VIDEO_MEMORY_BYTES, VgaDevice, svga};
use guest_core::Registers;

use super::{fail, succeed};

const BANK_WINDOW_COUNT: u16 = (VIDEO_MEMORY_BYTES / SVGA_BANK_BYTES) as u16;
const WINDOW_A: u8 = 0;
const SET_BANK: u8 = 0;
const GET_BANK: u8 = 1;
const SET_SCANLINE: u8 = 0;
const GET_SCANLINE: u8 = 1;
const SET_SCANLINE_BYTES: u8 = 2;
const GET_MAX_SCANLINE: u8 = 3;
const SET_DISPLAY_START: u8 = 0;
const GET_DISPLAY_START: u8 = 1;
const SET_DISPLAY_START_DURING_RETRACE: u8 = 0x80;
const SET_DAC_WIDTH: u8 = 0;
const GET_DAC_WIDTH: u8 = 1;
const VBE_DAC_WIDTH: u8 = 6;
const LINEAR_FRAMEBUFFER_FLAG: u16 = 1 << 14;
const NO_CLEAR_MEMORY_FLAG: u16 = 1 << 15;
const RESERVED_MODE_FLAGS: u16 = 0x3e00;

pub(super) fn dispatch(vga: &VgaDevice, regs: &mut Registers) {
    match regs.al() {
        0x05 => set_or_get_bank(vga, regs),
        0x06 => set_or_get_scanline(vga, regs),
        0x07 => set_or_get_display_start(vga, regs),
        0x08 => set_or_get_dac_width(vga, regs),
        _ => fail(regs),
    }
}

pub(super) fn set_mode(vga: &VgaDevice, regs: &mut Registers) {
    let mode_flags = regs.bx();
    let linear = mode_flags & LINEAR_FRAMEBUFFER_FLAG != 0;
    let mut state = vga.borrow_mut();
    if mode_flags & RESERVED_MODE_FLAGS != 0 || (linear && state.linear_base.is_none()) {
        fail(regs);
        return;
    }
    let mode = mode_flags & 0x01ff;
    let clear = mode_flags & NO_CLEAR_MEMORY_FLAG == 0;
    if !state.set_svga_mode(mode, clear) {
        fail(regs);
        return;
    }
    if let Some(svga) = &mut state.svga {
        svga.linear = linear;
    }
    succeed(regs);
}

pub(super) fn get_mode(vga: &VgaDevice, regs: &mut Registers) {
    let state = vga.borrow();
    let mode = if let Some(state) = state.svga.as_ref() {
        state.mode
            | if state.linear {
                LINEAR_FRAMEBUFFER_FLAG
            } else {
                0
            }
            | if state.preserve_memory {
                NO_CLEAR_MEMORY_FLAG
            } else {
                0
            }
    } else {
        u16::from(state.bios_mode)
    };
    drop(state);
    regs.set_bx(mode);
    succeed(regs);
}

fn set_or_get_bank(vga: &VgaDevice, regs: &mut Registers) {
    if vga.borrow().svga.as_ref().is_some_and(|mode| mode.linear) {
        // VBE 2.0 function 05h is invalid in the current video mode.
        regs.set_ax(0x034f);
        return;
    }
    let window = regs.bl();
    match (regs.bh(), window) {
        (SET_BANK, WINDOW_A) => {
            let bank = regs.dx();
            if bank >= BANK_WINDOW_COUNT || !vga.borrow_mut().set_svga_bank(bank) {
                fail(regs);
                return;
            }
            succeed(regs);
        }
        (GET_BANK, WINDOW_A) => {
            let state = vga.borrow();
            let Some(svga) = state.svga.as_ref() else {
                fail(regs);
                return;
            };
            if !svga.is_valid() {
                fail(regs);
                return;
            }
            let bank = svga.bank;
            drop(state);
            regs.set_dx(bank);
            succeed(regs);
        }
        // This adapter exposes only the standard A0000 window.
        _ => fail(regs),
    }
}

fn set_or_get_scanline(vga: &VgaDevice, regs: &mut Registers) {
    let mut state = vga.borrow_mut();
    let Some(active) = state.svga.as_ref().filter(|s| s.is_valid()) else {
        fail(regs);
        return;
    };
    let Some(mode) = svga::mode_info(active.mode) else {
        fail(regs);
        return;
    };
    let bpp = u16::from(mode.bytes_per_pixel);
    let max_bytes = (mode.memory_bytes / u32::from(mode.height)).min(u32::from(u16::MAX)) as u16;
    let stride = match regs.bl() {
        SET_SCANLINE => regs.cx(),
        GET_SCANLINE => active.stride,
        SET_SCANLINE_BYTES if state.linear_base.is_some() => regs.cx().div_ceil(bpp),
        GET_MAX_SCANLINE if state.linear_base.is_some() => max_bytes / bpp,
        _ => {
            fail(regs);
            return;
        }
    };
    let results = if matches!(regs.bl(), GET_SCANLINE | GET_MAX_SCANLINE) {
        svga::scanline_bytes(mode, stride)
            .and_then(|bytes| svga::maximum_lines(bytes).map(|lines| (bytes, stride, lines)))
    } else if stride > max_bytes / bpp && state.linear_base.is_some() {
        regs.set_ax(0x024f);
        return;
    } else {
        state.set_svga_stride(stride)
    };

    if let Some((bytes, pixels, lines)) = results {
        regs.set_bx(bytes);
        regs.set_cx(pixels);
        regs.set_dx(lines);
        succeed(regs);
    } else {
        fail(regs);
    }
}

fn set_or_get_display_start(vga: &VgaDevice, regs: &mut Registers) {
    match (regs.bl(), regs.bh()) {
        (SET_DISPLAY_START, 0) | (SET_DISPLAY_START_DURING_RETRACE, 0) => {
            if !vga
                .borrow_mut()
                .set_svga_display_start(regs.cx(), regs.dx())
            {
                fail(regs);
                return;
            }
            succeed(regs);
        }
        (GET_DISPLAY_START, 0) => {
            let state = vga.borrow();
            let Some(svga_state) = state.svga.as_ref() else {
                fail(regs);
                return;
            };
            if !svga_state.is_valid() {
                fail(regs);
                return;
            }
            let x = svga_state.display_x;
            let y = svga_state.display_y;
            drop(state);
            regs.set_cx(x);
            regs.set_dx(y);
            succeed(regs);
        }
        _ => fail(regs),
    }
}

fn set_or_get_dac_width(vga: &VgaDevice, regs: &mut Registers) {
    let state = vga.borrow();
    if state.linear_base.is_some() {
        if state
            .svga
            .as_ref()
            .and_then(|s| svga::mode_info(s.mode))
            .is_some_and(|m| m.bits_per_pixel > 8)
        {
            regs.set_ax(0x034f);
            return;
        }
        if regs.bl() == SET_DAC_WIDTH && regs.bh() >= VBE_DAC_WIDTH {
            regs.set_bh(VBE_DAC_WIDTH);
        }
    }
    match regs.bl() {
        SET_DAC_WIDTH if regs.bh() == VBE_DAC_WIDTH => succeed(regs),
        GET_DAC_WIDTH => {
            regs.set_bh(VBE_DAC_WIDTH);
            succeed(regs);
        }
        _ => fail(regs),
    }
}
