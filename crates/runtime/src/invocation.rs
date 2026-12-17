//! Borrowed machine state passed across guest dispatch and callback boundaries.
//! These views own no memory and never survive a synchronous call.

use dos_kernel::DosKernel;
use guest_core::{OwnerId, Registers, memory::Memory};
use win16_abi::{GlobalHeap, SelectorTable, Win16ReturnKind};
use x86_cpu::Cpu;

use crate::win32_import_state::Win32ImportState;

pub(crate) struct GuestExecution<'a> {
    pub cpu: &'a mut Cpu,
    pub dos: &'a mut DosKernel,
    pub memory: &'a mut Memory,
}

pub(crate) struct Win16Call<'a, H> {
    pub registers: &'a mut Registers,
    pub memory: &'a mut Memory,
    pub host: &'a mut H,
}

pub(crate) struct Pe32Execution<'a, H> {
    pub cpu: &'a mut Cpu,
    pub memory: &'a mut Memory,
    pub imports: &'a mut Win32ImportState,
    pub host: &'a mut H,
}

/// The heap and selectors must always be updated together. Release walks
/// need only read the bytes, while allocation and copy paths write them.
pub(crate) struct AutomationStorage<'a, M> {
    pub heap: &'a mut GlobalHeap,
    pub selectors: &'a mut SelectorTable,
    pub memory: M,
    pub owner: OwnerId,
}

#[derive(Clone, Copy)]
pub(crate) struct AutomationView<'a> {
    pub selectors: &'a SelectorTable,
    pub memory: &'a Memory,
    pub owner: OwnerId,
}

pub(crate) struct ReleaseVisits<'a> {
    pub arrays: &'a mut std::collections::BTreeSet<u32>,
    pub bstrs: &'a mut std::collections::BTreeSet<u32>,
}

#[derive(Clone, Copy)]
pub(crate) struct GuestMessage {
    pub message: u16,
    pub w_param: u16,
    pub l_param: u32,
}

#[derive(Clone, Copy)]
pub(crate) struct ReturnSite {
    pub return_to: (u16, u16, u32),
    pub return_kind: Win16ReturnKind,
}

#[derive(Clone, Copy)]
pub(crate) struct BlitRegion {
    pub x: i16,
    pub y: i16,
    pub width: i16,
    pub height: i16,
}

#[derive(Clone, Copy)]
pub(crate) struct WindowCallbackTarget {
    pub operation_id: crate::Win16HostWindowOperationId,
    pub callback: crate::Win16HostCallback,
    pub native_window: crate::Win16HostWindow,
    pub window: u16,
}

pub(crate) struct GuestIo<'a, H> {
    pub memory: &'a mut Memory,
    pub host: &'a mut H,
}

#[derive(Clone, Copy)]
pub(crate) struct DibSource {
    pub info_far: u32,
    pub bits_far: u32,
    pub usage: u16,
    pub rop: u32,
}

#[derive(Clone, Copy)]
pub(crate) struct DeviceCallback {
    pub callback_far: u32,
    pub instance: u32,
    pub flags: u32,
}
