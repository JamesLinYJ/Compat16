use crate::{
    keyboard::{BiosKeyboard, KeyStroke},
    mouse::{GuestCallbackRequest, MouseDevice, MouseInput},
    rtc::{ClockReading, RtcState},
    vga::VgaDevice,
    video::{ConsoleSnapshot, VideoBdaUpdate, VideoDevice},
};
use guest_core::{GuestMemory, MemoryError, PhysAddr, Registers};

pub const BDA_BASE: u32 = 0x0400;
pub const BDA_SIZE: usize = 0x0100;
pub const VGA_TEXT_MEMORY: u32 = 0xb8000;
pub const CONVENTIONAL_MEMORY_KIB: u16 = 640;

pub(crate) const VIDEO_EQUIPMENT_WORD: u16 = 0x0020;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DeviceError {
    Memory(MemoryError),
    UnsupportedInterrupt {
        interrupt: u8,
        function: u16,
    },
    InvalidRequest {
        interrupt: u8,
        function: u16,
        detail: &'static str,
    },
}

impl std::fmt::Display for DeviceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Memory(error) => write!(f, "BIOS device memory access failed: {error}"),
            Self::UnsupportedInterrupt {
                interrupt,
                function,
            } => write!(
                f,
                "unsupported BIOS interrupt INT {interrupt:02X}h function {function:04X}h"
            ),
            Self::InvalidRequest {
                interrupt,
                function,
                detail,
            } => write!(
                f,
                "invalid BIOS request for INT {interrupt:02X}h function {function:04X}h: {detail}"
            ),
        }
    }
}
impl std::error::Error for DeviceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Memory(error) => Some(error),
            _ => None,
        }
    }
}
impl From<MemoryError> for DeviceError {
    fn from(value: MemoryError) -> Self {
        Self::Memory(value)
    }
}

/// Requests for the runtime or host adapter. Guest callbacks retain guest
/// segment:offset addresses and must be scheduled through the guest CPU.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DeviceAction {
    RenderText(ConsoleSnapshot),
    AwaitKeyboard,
    SetHostMousePosition { x: u16, y: u16 },
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DispatchOutcome {
    pub actions: Vec<DeviceAction>,
}

#[derive(Clone, Debug)]
pub struct BiosDevices {
    pub video: VideoDevice,
    pub keyboard: BiosKeyboard,
    pub mouse: MouseDevice,
    pub(super) rtc: RtcState,
    pub(super) bda_initialized: bool,
}

impl Default for BiosDevices {
    fn default() -> Self {
        Self::new()
    }
}

impl BiosDevices {
    pub fn new() -> Self {
        Self::with_vga(VgaDevice::new())
    }

    /// Build BIOS services over the machine's shared VGA device. Clones of
    /// this handle keep the BIOS, guest-memory aperture and renderer on one
    /// emulated VGA state.
    pub fn with_vga(vga: VgaDevice) -> Self {
        Self {
            video: VideoDevice::with_vga(vga),
            keyboard: BiosKeyboard::new(),
            mouse: MouseDevice::new(),
            rtc: RtcState::new(),
            bda_initialized: false,
        }
    }

    /// Initialize the BIOS data area and the reset VGA text screen. Requires normal PC low memory
    /// and a mapped color-text aperture in the emulated guest RAM.
    pub fn initialize(&mut self, memory: &mut impl GuestMemory) -> Result<(), DeviceError> {
        // Keep the already-wired Rc<RefCell<VgaState>> intact: guest physical
        // memory and the BIOS must continue to address the same VGA device.
        self.video.reset_text_mode();
        self.keyboard = BiosKeyboard::new();
        self.mouse = MouseDevice::new();
        self.rtc = RtcState::new();

        let (text_base, columns, rows, page_bytes) = self.video.text_layout();
        let text_bytes = u32::try_from(columns * rows * 2).unwrap_or(u32::MAX);
        let required = text_base.saturating_add(text_bytes);
        if memory.len() < required {
            return Err(DeviceError::Memory(MemoryError::OutOfBounds {
                address: text_base,
                length: text_bytes as usize,
            }));
        }

        let mut bda = [0u8; BDA_SIZE];
        write_word(&mut bda, 0x10, VIDEO_EQUIPMENT_WORD);
        write_word(&mut bda, 0x13, CONVENTIONAL_MEMORY_KIB);
        write_word(&mut bda, 0x1a, 0x001e);
        write_word(&mut bda, 0x1c, 0x001e);
        write_word(&mut bda, 0x4a, columns as u16);
        write_word(&mut bda, 0x4c, page_bytes as u16);
        bda[0x49] = self.video.mode();
        write_word(&mut bda, 0x4e, self.video.display_start_bytes() as u16);
        write_word(&mut bda, 0x60, self.video.cursor_shape());
        bda[0x62] = self.video.active_page();
        write_word(&mut bda, 0x63, self.video.crtc_base());
        write_word(&mut bda, 0x6c, 0);
        write_word(&mut bda, 0x80, 0x001e);
        write_word(&mut bda, 0x82, 0x003e);
        bda[0x84] = rows.saturating_sub(1) as u8;
        bda[0x85] = self.video.char_height();
        for page in 0..8_u8 {
            let (column, row) = self.video.cursor_for_page(page).unwrap_or((0, 0));
            bda[0x50 + usize::from(page) * 2] = column;
            bda[0x51 + usize::from(page) * 2] = row;
        }

        memory.write(PhysAddr(BDA_BASE), &bda)?;
        self.bda_initialized = true;
        self.keyboard.mark_bda_initialized();
        self.video.sync_to_guest(memory)?;
        Ok(())
    }

    /// Stage a key through the offline view. A host with access to guest
    /// memory can deliver directly with push_key_to_bda.
    pub fn push_key(&mut self, key: KeyStroke) -> bool {
        self.keyboard.push(key)
    }

    /// Query the current guest queue, including direct changes to the BIOS data area.
    pub fn keys_empty(&mut self, memory: &mut impl GuestMemory) -> Result<bool, DeviceError> {
        self.keyboard.keys_empty(memory)
    }

    /// Check room and write access before dequeuing a key from the host.
    pub fn can_accept_host_key(
        &mut self,
        memory: &mut impl GuestMemory,
    ) -> Result<bool, DeviceError> {
        self.keyboard.can_accept_host_key(memory)
    }

    /// Deliver a host keystroke to the current guest-selected AT buffer.
    pub fn push_key_to_bda(
        &mut self,
        key: KeyStroke,
        memory: &mut impl GuestMemory,
    ) -> Result<bool, DeviceError> {
        self.keyboard.push_to_bda(key, memory)
    }

    pub fn sync_keyboard_bda(&self, memory: &mut impl GuestMemory) -> Result<(), DeviceError> {
        self.keyboard.sync_bda(memory)?;
        Ok(())
    }

    /// A returned callback request must be scheduled as a guest far call by
    /// the runtime; it is never invoked through a host pointer.
    pub fn push_mouse_input(&mut self, input: MouseInput) -> Option<GuestCallbackRequest> {
        self.mouse.inject(input)
    }

    pub fn video_snapshot(&self) -> ConsoleSnapshot {
        self.video.snapshot()
    }

    pub fn refresh_video_from_guest(
        &mut self,
        memory: &impl GuestMemory,
    ) -> Result<(), DeviceError> {
        self.video.refresh_from_guest(memory)?;
        Ok(())
    }

    /// Refresh guest-written VGA text cells and request a render only on change.
    pub fn refresh_video_action(
        &mut self,
        memory: &impl GuestMemory,
    ) -> Result<Option<DeviceAction>, DeviceError> {
        let version = self.video.version();
        self.video.refresh_from_guest(memory)?;
        Ok((self.video.is_text() && self.video.version() != version)
            .then(|| DeviceAction::RenderText(self.video.snapshot())))
    }

    pub fn update_clock(
        &mut self,
        memory: &mut impl GuestMemory,
        epoch_seconds: i64,
    ) -> Result<ClockReading, DeviceError> {
        self.rtc
            .update_bda(memory, epoch_seconds)
            .map_err(DeviceError::from)
    }

    /// Dispatch a supported BIOS vector and surface host work as explicit
    /// actions. Optional probes return their guest-defined absence status.
    pub fn dispatch_interrupt(
        &mut self,
        interrupt: u8,
        regs: &mut Registers,
        memory: &mut impl GuestMemory,
        epoch_seconds: i64,
    ) -> Result<DispatchOutcome, DeviceError> {
        let mut outcome = DispatchOutcome::default();
        match interrupt {
            0x10 => {
                let old_version = self.video.version();
                self.video.refresh_from_guest(memory)?;
                let update = if regs.ah() == 0x4f {
                    self.video.dispatch_vbe(regs, memory)?
                } else if crate::vga::bios::dispatch(self.video.vga(), regs, memory)? {
                    VideoBdaUpdate::None
                } else {
                    self.video
                        .dispatch_int10(regs, memory, self.bda_initialized)?
                };
                if let Some(screen) = self.finish_video(memory, update, old_version)? {
                    outcome.actions.push(DeviceAction::RenderText(screen));
                }
            }
            0x11 | 0x12 | 0x15 => crate::system_bios::dispatch(self, interrupt, regs, memory)?,
            0x13 => crate::disk_bios::dispatch(regs, memory)?,
            0x16 => self.keyboard.dispatch_int16(regs, memory, &mut outcome)?,
            0x17 => crate::printer_bios::dispatch(regs),
            0x1a => self.rtc.dispatch_int1a(regs, memory, epoch_seconds)?,
            0x33 => self.mouse.dispatch_int33(regs, memory, &mut outcome)?,
            _ => {
                return Err(DeviceError::UnsupportedInterrupt {
                    interrupt,
                    function: u16::from(regs.ah()),
                });
            }
        }
        Ok(outcome)
    }

    /// INT 10h/AX=4F04h with mode-specific ES:BX access. Each read starts
    /// at the buffer base, first for the header, then the entire saved state.
    /// The writer must validate the full range before publishing any bytes.
    /// Queries, invalid requests and empty masks never access the buffer.
    pub fn dispatch_vbe_state<M: GuestMemory, E: From<DeviceError>>(
        &mut self,
        regs: &mut Registers,
        memory: &mut M,
        read: impl FnMut(&M, &mut [u8]) -> Result<(), E>,
        write: impl FnOnce(&mut M, &[u8]) -> Result<(), E>,
    ) -> Result<Option<ConsoleSnapshot>, E> {
        let old_version = self.video.version();
        crate::vga::vbe_state::dispatch_buffered(self.video.vga(), regs, memory, read, write)?;
        self.video.finish_vbe_state(regs, memory)?;
        Ok(self.finish_video(memory, VideoBdaUpdate::None, old_version)?)
    }

    /// INT 10h/AH=13h with a mode-specific ES:BP reader. The reader is
    /// called at most once and only when the service consumes input.
    pub fn write_text_string<M: GuestMemory, E: From<DeviceError>>(
        &mut self,
        regs: &Registers,
        memory: &mut M,
        read: impl FnOnce(&M, &mut [u8]) -> Result<(), E>,
    ) -> Result<Option<ConsoleSnapshot>, E> {
        let old_version = self.video.version();
        self.video
            .refresh_from_guest(memory)
            .map_err(DeviceError::from)?;
        let update = self.video.write_string(regs, memory, read)?;
        Ok(self.finish_video(memory, update, old_version)?)
    }

    fn finish_video(
        &self,
        memory: &mut impl GuestMemory,
        update: VideoBdaUpdate,
        old_version: u64,
    ) -> Result<Option<ConsoleSnapshot>, DeviceError> {
        self.sync_video_bda(memory, update)?;
        Ok(
            (self.video.is_text() && self.video.version() != old_version)
                .then(|| self.video.snapshot()),
        )
    }

    fn sync_video_bda(
        &self,
        memory: &mut impl GuestMemory,
        update: VideoBdaUpdate,
    ) -> Result<(), MemoryError> {
        let preserve = match update {
            VideoBdaUpdate::None => return Ok(()),
            VideoBdaUpdate::Cursor(page) => return self.sync_cursor_bda(memory, page),
            VideoBdaUpdate::CursorShape => {
                return memory.write_u16(PhysAddr(BDA_BASE + 0x60), self.video.cursor_shape());
            }
            VideoBdaUpdate::ActivePage => return self.sync_page_bda(memory),
            VideoBdaUpdate::Mode { preserve } => preserve,
        };
        let control = memory.read_u8(PhysAddr(BDA_BASE + 0x87))?;
        let (_, columns, rows, page_bytes) = self.video.text_layout();
        memory.write_u8(PhysAddr(BDA_BASE + 0x49), self.video.mode())?;
        memory.write_u16(PhysAddr(BDA_BASE + 0x4a), columns as u16)?;
        memory.write_u16(PhysAddr(BDA_BASE + 0x4c), page_bytes as u16)?;
        self.sync_page_bda(memory)?;
        memory.write_u16(PhysAddr(BDA_BASE + 0x63), self.video.crtc_base())?;
        for page in 0..8_u8 {
            self.sync_cursor_bda(memory, page)?;
        }
        memory.write_u16(PhysAddr(BDA_BASE + 0x60), self.video.cursor_shape())?;
        memory.write_u8(PhysAddr(BDA_BASE + 0x84), rows.saturating_sub(1) as u8)?;
        memory.write_u8(PhysAddr(BDA_BASE + 0x85), self.video.char_height())?;
        memory.write_u8(
            PhysAddr(BDA_BASE + 0x87),
            (control & 0x7f) | (u8::from(preserve) << 7),
        )?;
        Ok(())
    }

    fn sync_page_bda(&self, memory: &mut impl GuestMemory) -> Result<(), MemoryError> {
        memory.write_u16(
            PhysAddr(BDA_BASE + 0x4e),
            self.video.display_start_bytes() as u16,
        )?;
        memory.write_u8(PhysAddr(BDA_BASE + 0x62), self.video.active_page())
    }

    fn sync_cursor_bda(&self, memory: &mut impl GuestMemory, page: u8) -> Result<(), MemoryError> {
        let (column, row) = self.video.cursor_for_page(page).unwrap_or((0, 0));
        memory.write(
            PhysAddr(BDA_BASE + 0x50 + u32::from(page) * 2),
            &[column, row],
        )
    }
}

pub(crate) fn high_byte(value: u32) -> u8 {
    (value >> 8) as u8
}
pub(crate) fn low_byte(value: u32) -> u8 {
    value as u8
}
pub(crate) fn set_high_byte(value: &mut u32, byte: u8) {
    *value = (*value & !0xff00) | (u32::from(byte) << 8);
}
pub(crate) fn set_low_byte(value: &mut u32, byte: u8) {
    *value = (*value & !0xff) | u32::from(byte);
}

fn write_word(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}
