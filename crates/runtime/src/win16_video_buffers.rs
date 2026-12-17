//! INT 10h operands that need Win16 address translation or an explicit
//! unavailable-extension result. Never pass a selector through real_address.
use super::{Kind, ProtectedPaletteBuffer, RuntimeError, Win16State, runtime_error};
use devices::vga::{
    bios::{self, PaletteTable},
    vbe,
};
use devices::{BiosDevices, video::ConsoleSnapshot};
use guest_core::{GuestMemory, Registers, Selector};

pub(super) enum VideoService {
    Palette(PaletteTable),
    WriteString,
    Functionality,
    ControllerInfo,
    ModeInfo,
    SaveRestore,
    UnsupportedVbe,
}

impl VideoService {
    pub(super) fn decode(regs: &Registers) -> Option<Self> {
        match regs.ax() {
            0x1000..=0x10ff => PaletteTable::decode(regs).map(Self::Palette),
            0x1300..=0x13ff => Some(Self::WriteString),
            0x1b00..=0x1bff => Some(Self::Functionality),
            0x4f00 => Some(Self::ControllerInfo),
            0x4f01 => Some(Self::ModeInfo),
            0x4f04 => Some(Self::SaveRestore),
            // The adapter reports VBE 1.2. In particular, 4F09h is a VBE 2.0
            // probe, not an alias for the standard VGA 1012h DAC format.
            0x4f09..=0x4fff => Some(Self::UnsupportedVbe),
            _ => None,
        }
    }

    pub(super) fn dispatch(
        self,
        state: &Win16State,
        devices: &mut BiosDevices,
        regs: &mut Registers,
        memory: &mut impl GuestMemory,
    ) -> Result<Option<ConsoleSnapshot>, RuntimeError> {
        // Resolve lazily. Invalid modes, size queries and empty state masks
        // have defined results even when the caller supplied no buffer.
        let selectors = &state.selectors;
        let es = Selector(regs.es);
        let pointer = |offset| selectors.pointer_from_raw(es, offset);
        match self {
            Self::Palette(table) => {
                table.dispatch(
                    devices.video.vga(),
                    &mut ProtectedPaletteBuffer {
                        selectors,
                        memory,
                        es,
                        dx: regs.dx(),
                    },
                )?;
            }
            Self::WriteString => {
                return devices.write_text_string(regs, memory, |memory, bytes| {
                    selectors
                        .read(memory, pointer(regs.bp())?, bytes)
                        .map_err(runtime_error)
                });
            }
            Self::Functionality => {
                let rom = state.runtime_selector_aliases.bios_rom(selectors)?;
                let Some(block) =
                    bios::functionality_state(devices.video.vga(), regs.bx(), memory, rom.raw().0)?
                else {
                    regs.set_al(0);
                    return Ok(None);
                };
                selectors.write(memory, pointer(regs.di())?, &block)?;
                regs.set_al(0x1b);
            }
            Self::ControllerInfo | Self::ModeInfo => {
                let block = if matches!(self, Self::ControllerInfo) {
                    vbe::protected_controller_block(es, regs.di()).ok_or_else(|| {
                        RuntimeError::new(
                            Kind::GuestFault,
                            "VBE controller block crosses the 16-bit segment boundary",
                        )
                    })?
                } else if let Some(block) = vbe::mode_info_block(regs.cx()) {
                    // WinASegment is a physical aperture segment, not a far pointer.
                    block
                } else {
                    regs.set_ax(vbe::VBE_FAILURE);
                    return Ok(None);
                };
                selectors.write(memory, pointer(regs.di())?, &block)?;
                regs.set_ax(vbe::VBE_SUCCESS);
            }
            Self::SaveRestore => {
                let bx = regs.bx();
                return devices.dispatch_vbe_state(
                    regs,
                    memory,
                    |memory, bytes| {
                        selectors
                            .read(memory, pointer(bx)?, bytes)
                            .map_err(runtime_error)
                    },
                    |memory, bytes| {
                        selectors
                            .write(memory, pointer(bx)?, bytes)
                            .map_err(runtime_error)
                    },
                );
            }
            Self::UnsupportedVbe => regs.set_ax(vbe::VBE_FAILURE),
        }
        Ok(None)
    }
}
