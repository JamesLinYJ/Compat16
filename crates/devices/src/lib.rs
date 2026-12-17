//! BIOS and PC input-device emulation over the shared guest-memory buffer.
#![forbid(unsafe_code)]

pub mod vga;

mod bios;
pub mod disk_bios;
mod printer_bios;
mod system_bios;

pub mod keyboard;
pub mod mouse;
pub mod ports;
pub mod rtc;
pub mod video;

pub use bios::{BDA_BASE, BDA_SIZE, CONVENTIONAL_MEMORY_KIB, VGA_TEXT_MEMORY};
pub use bios::{BiosDevices, DeviceAction, DeviceError, DispatchOutcome};

#[cfg(test)]
mod tests;
