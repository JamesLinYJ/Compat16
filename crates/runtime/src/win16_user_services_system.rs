//! Small USER queries and setters backed by native User32 services.
//!
//! These adapters preserve the Win16 result width even where the native
//! Win32 declaration uses `UINT` or `BOOL` (both 32-bit on Windows).

use win16_abi::exports::Win16UserSystemRequest;

use crate::{RuntimeError, RuntimeHost};

/// Dispatch the nested USER system-query request group from the export
/// decoder. Keeping this match beside the group helpers lets the shared
/// export dispatcher route one typed family arm without duplicating the
/// native call and result-width rules.
pub(crate) fn dispatch(
    state: &mut super::Win16State,
    request: Win16UserSystemRequest,
    host: &mut impl RuntimeHost,
) -> Result<u32, RuntimeError> {
    match request {
        Win16UserSystemRequest::SetDoubleClickTime { milliseconds } => {
            set_double_click_time(host, milliseconds)
        }
        Win16UserSystemRequest::GetDoubleClickTime => get_double_click_time(host),
        Win16UserSystemRequest::SetCaretBlinkTime { milliseconds } => {
            set_caret_blink_time(host, milliseconds)
        }
        Win16UserSystemRequest::GetCaretBlinkTime => get_caret_blink_time(host),
        Win16UserSystemRequest::GetSysColor { index } => get_sys_color(host, index),
        Win16UserSystemRequest::SetSysColors { .. } => Err(RuntimeError::new(
            crate::DiagnosticKind::InternalInvariant,
            "callback-capable SetSysColors requires a USER worker operation",
        )),
        Win16UserSystemRequest::SwapMouseButton { swap } => {
            Ok(u32::from(host.win16_swap_mouse_button(swap)?))
        }
        Win16UserSystemRequest::GetDialogBaseUnits => get_dialog_base_units(host),
        Win16UserSystemRequest::AnyPopup => Ok(u32::from(host.win16_any_popup()?)),
        Win16UserSystemRequest::IconSize => super::user_drag::icon_size(host),
        Win16UserSystemRequest::DragObject { .. } => Ok(super::user_drag::drag_object()),
        Win16UserSystemRequest::DragDetect { window, x, y } => {
            super::user_drag::drag_detect(host, window, x, y)
        }
        Win16UserSystemRequest::SetSysModalWindow { window } => {
            Ok(u32::from(set_sysmodal_window(state, window)))
        }
        Win16UserSystemRequest::GetSysModalWindow => Ok(u32::from(sysmodal_window(state))),
        Win16UserSystemRequest::GetSysColorBrush { index } => Ok(u32::from(sys_color_brush(index))),
        Win16UserSystemRequest::GetFreeSystemResources { selector } => {
            Ok(u32::from(free_system_resources(selector)))
        }
    }
}

/// Windows 3.1 COLOR_SCROLLBAR through COLOR_BTNHIGHLIGHT.
const WIN16_LAST_SYS_COLOR: i16 = 20;
/// NT WOW reports this percentage because the 16-bit USER and GDI heaps
/// are not present. The three SDK selectors share it.
const WOW_FREE_RESOURCE_PERCENT: u16 = 90;
const GFSR_SYSTEM_RESOURCES: u16 = 0;
const GFSR_GDI_RESOURCES: u16 = 1;
const GFSR_USER_RESOURCES: u16 = 2;

/// KERNEL.138 for the built-in USER and GDI providers. Older programs
/// divide by the reported total, sometimes after converting to KiB (Q61803).
/// Model a full Win16 local heap using the same percentage as USER.284.
/// This query exposes counts only and never creates a guest heap selector.
pub(super) fn wow_system_heap_spaces() -> Result<u32, RuntimeError> {
    let layout = win16_abi::prepare_local_heap_init(0x1_0000, 0x10, u16::MAX)
        .map_err(|error| {
            RuntimeError::with_source(
                crate::DiagnosticKind::InternalInvariant,
                "compute Win16 system resource heap capacity",
                error,
            )
        })?
        .layout();
    let size = u32::from(layout.last_arena - layout.first_arena);
    // Clients truncate 100 * free / size. Round the byte count upward.
    let free = (size * u32::from(WOW_FREE_RESOURCE_PERCENT)).div_ceil(100);
    Ok((size << 16) | free)
}

fn set_sysmodal_window(state: &mut super::Win16State, window: u16) -> u16 {
    let previous = sysmodal_window(state);
    if window == 0 {
        state.sysmodal_window = None;
        return previous;
    }
    if !state.window_handles.contains_key(&window) {
        return 0;
    }
    state.sysmodal_window = Some(window);
    previous
}

fn sysmodal_window(state: &mut super::Win16State) -> u16 {
    match state.sysmodal_window {
        Some(window) if state.window_handles.contains_key(&window) => window,
        Some(_) => {
            state.sysmodal_window = None;
            0
        }
        None => 0,
    }
}

/// USER.281 returns the COLOR_*+1 pseudo-brush already used for class
/// backgrounds and WM_CTLCOLOR. No GDI object is allocated.
fn sys_color_brush(index: i16) -> u16 {
    if (0..=WIN16_LAST_SYS_COLOR).contains(&index) {
        u16::from(index as u16) + 1
    } else {
        0
    }
}

/// USER.284. Unknown selectors stay zero rather than a percentage.
fn free_system_resources(selector: u16) -> u16 {
    match selector {
        GFSR_SYSTEM_RESOURCES | GFSR_GDI_RESOURCES | GFSR_USER_RESOURCES => {
            WOW_FREE_RESOURCE_PERCENT
        }
        _ => 0,
    }
}

/// USER.21 `GetDoubleClickTime`. Windows 3.1 `UINT` is an unsigned 16-bit
/// millisecond count. A host value outside that range returns 0 instead of
/// the low 16 bits. A value that fits is unchanged.
pub(crate) fn get_double_click_time(host: &mut impl RuntimeHost) -> Result<u32, RuntimeError> {
    let milliseconds = host.win16_get_double_click_time()?;
    let Ok(milliseconds) = u16::try_from(milliseconds) else {
        return Ok(0);
    };
    Ok(u32::from(milliseconds))
}

/// USER.20 `SetDoubleClickTime`: the SDK declares a void result.
/// Keep the native BOOL internal; guest register preservation is the project
/// Void policy, not a historical guarantee about undefined AX/DX values.
pub(crate) fn set_double_click_time(
    host: &mut impl RuntimeHost,
    milliseconds: u16,
) -> Result<u32, RuntimeError> {
    Ok(host.win16_set_double_click_time(u32::from(milliseconds))? as u16 as u32)
}

/// USER.169 `GetCaretBlinkTime`. Windows 3.1 `UINT` is an unsigned 16-bit
/// millisecond count. Learn returns that count on success and zero when the
/// call fails. `INFINITE` means the caret does not blink, and it does not fit
/// this word. A host value outside `0..=65535` returns 0 instead of the low
/// 16 bits. A count that fits is unchanged.
pub(crate) fn get_caret_blink_time(host: &mut impl RuntimeHost) -> Result<u32, RuntimeError> {
    let milliseconds = host.win16_get_caret_blink_time()?;
    let Ok(milliseconds) = u16::try_from(milliseconds) else {
        return Ok(0);
    };
    Ok(u32::from(milliseconds))
}

/// USER.168 `SetCaretBlinkTime`: the SDK declares a void result.
/// Keep the native BOOL internal; guest register preservation is the project
/// Void policy, not a historical guarantee about undefined AX/DX values.
pub(crate) fn set_caret_blink_time(
    host: &mut impl RuntimeHost,
    milliseconds: u16,
) -> Result<u32, RuntimeError> {
    Ok(host.win16_set_caret_blink_time(u32::from(milliseconds))? as u16 as u32)
}

/// USER.180 `GetSysColor`. The guest argument is a word and the `COLORREF`
/// occupies the full 32-bit return. Windows 3.1 indexes run from
/// `COLOR_SCROLLBAR` (0) through `COLOR_BTNHIGHLIGHT`. An index outside that
/// table is out of range and returns zero; a later host color is not queried.
pub(crate) fn get_sys_color(host: &mut impl RuntimeHost, index: u16) -> Result<u32, RuntimeError> {
    let Ok(index) = i16::try_from(index) else {
        return Ok(0);
    };
    if !(0..=WIN16_LAST_SYS_COLOR).contains(&index) {
        return Ok(0);
    }
    host.win16_get_sys_color(i32::from(index))
}

/// USER.243 `GetDialogBaseUnits` returns horizontal and vertical units packed
/// in the low and high words of its 32-bit result.
pub(crate) fn get_dialog_base_units(host: &mut impl RuntimeHost) -> Result<u32, RuntimeError> {
    host.win16_get_dialog_base_units()
}

#[cfg(test)]
#[path = "win16_dispatch_any_popup_tests.rs"]
mod any_popup_tests;

#[cfg(test)]
#[path = "win16_double_click_time_tests.rs"]
mod double_click_time_tests;

#[cfg(test)]
mod tests {
    use super::super::test_support::NoHost;
    use super::{WIN16_LAST_SYS_COLOR, get_sys_color};

    #[test]
    fn get_sys_color_returns_zero_past_the_win31_table() {
        let mut host = NoHost;
        let last = u16::try_from(WIN16_LAST_SYS_COLOR).unwrap();
        // COLOR_3DDKSHADOW and every later index stay out of range. The host
        // color service is not called, so its failure is not the guest result.
        assert_eq!(get_sys_color(&mut host, last + 1).unwrap(), 0);
        assert_eq!(get_sys_color(&mut host, u16::MAX).unwrap(), 0);
        // The Windows 3.1 endpoints still query the host.
        assert!(get_sys_color(&mut host, 0).is_err());
        assert!(get_sys_color(&mut host, last).is_err());
    }
}
