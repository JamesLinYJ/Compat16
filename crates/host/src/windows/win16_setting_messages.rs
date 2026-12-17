//! Win16 profile-section and printer-device notifications. USER borrows a
//! terminated UTF-16 name only while the synchronous window call is active.

use std::{cell::RefCell, rc::Rc};

use runtime::{
    DiagnosticKind, RuntimeError, Win16HostMessage, Win16HostMessageResult, Win16MessageCallResult,
    Win16SettingChange,
};
use windows_sys::Win32::Foundation::HWND;

use super::win16_window_default::{MessageInvocation, invoke_message};
use super::win16_window_text_context::{copy_native_wide_z, wide_z_from_guest};
use super::win16_window_worker::WorkerState;

pub(super) fn broadcast(
    state: &Rc<RefCell<WorkerState>>,
    recipient: HWND,
    kind: Win16SettingChange,
    name: Option<&[u8]>,
) -> Result<Win16MessageCallResult, RuntimeError> {
    let result = invoke(state, MessageInvocation::Send, recipient, kind, 0, name)?;
    Ok(Win16MessageCallResult::Long(result.value as i32))
}

pub(super) fn invoke(
    state: &Rc<RefCell<WorkerState>>,
    invocation: MessageInvocation,
    hwnd: HWND,
    kind: Win16SettingChange,
    native_w: usize,
    name: Option<&[u8]>,
) -> Result<Win16HostMessageResult, RuntimeError> {
    if kind == Win16SettingChange::DeviceMode && name.is_none() {
        return Err(RuntimeError::new(
            DiagnosticKind::InvalidInput,
            "WM_DEVMODECHANGE requires a device name",
        ));
    }
    let wide = name
        .map(|bytes| wide_z_from_guest(state, bytes))
        .transpose()?;
    let pointer = wide.as_ref().map_or(0, |text| text.as_ptr() as isize);
    Ok(invoke_message(
        invocation,
        hwnd,
        u32::from(kind.message_id()),
        native_w,
        pointer,
    ))
}

/// Capture the optional name while Windows still owns the callback parameters.
/// The caller must supply the LPCWSTR (or NULL) from this settings message.
pub(super) unsafe fn capture(
    state: &Rc<RefCell<WorkerState>>,
    kind: Win16SettingChange,
    pointer: isize,
) -> Result<Option<Win16HostMessage>, RuntimeError> {
    if kind == Win16SettingChange::DeviceMode && pointer == 0 {
        return Ok(None);
    }
    // SAFETY: The synchronous USER callback supplies the LPCWSTR for this kind.
    let name = unsafe { copy_native_wide_z(state, pointer as *const u16)? };
    Ok(Some(Win16HostMessage::SettingChange { kind, name }))
}
