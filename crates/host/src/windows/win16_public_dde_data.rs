//! Checked WM_DDE_DATA headers and dispatch ownership on the receiving USER worker.
use super::super::win16_classic_dde_wire as wire;
use super::win16_public_dde_advise::{self, Family};
use super::win16_window_worker::WorkerState;
use runtime::{RuntimeError, Win16ClassicDdeTransferId, Win16HostWindow};
use std::{cell::RefCell, rc::Rc};
use win16_abi::dde_abi::DdeData16;
use windows_sys::Win32::Foundation::{HGLOBAL, HWND};

pub(super) fn post(
    state: &Rc<RefCell<WorkerState>>,
    receiver: Win16HostWindow,
    sender: Win16HostWindow,
    item: u16,
    bytes: Option<&[u8]>,
) -> Result<Option<(Win16ClassicDdeTransferId, bool)>, RuntimeError> {
    win16_public_dde_advise::post_payload(state, receiver, sender, item, bytes, Family::Data)
}

pub(super) fn header(handle: HGLOBAL) -> Option<DdeData16> {
    DdeData16::decode_prefix(&wire::snapshot_global_prefix(handle, DdeData16::SIZE).ok()?)
}

pub(super) fn has_inline_header(handle: HGLOBAL) -> bool {
    header(handle).is_some_and(|value| DdeData16::supports_inline_format(value.format))
}

/// A guest WndProc/DlgProc receives its private DDEDATA copy. A window with only
/// a native procedure must instead receive the exact removed envelope on Dispatch.
pub(super) fn has_guest_receiver(
    state: &Rc<RefCell<WorkerState>>,
    receiver: Win16HostWindow,
    hwnd: HWND,
) -> bool {
    if super::win16_native_procedures::is_subclassed(state, receiver) {
        return true;
    }
    let worker = state.borrow();
    worker
        .windows_by_native
        .get(&(hwnd as usize))
        .is_some_and(|id| {
            id.window == receiver
                && id
                    .class
                    .is_some_and(|class| worker.classes.contains_key(&class))
        })
        || worker
            .dialog_routes_by_native
            .get(&(hwnd as usize))
            .is_some_and(|route| route.window == receiver)
}
