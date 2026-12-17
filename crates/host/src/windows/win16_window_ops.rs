//! Native USER forwarding for Win16 window-state and geometry operations.
//!
//! All calls run on the dedicated USER worker. This keeps native HWND access
//! on its owning thread and lets synchronous window procedures use the normal
//! worker callback continuation.

use std::cell::RefCell;
use std::rc::Rc;

use runtime::{
    MDITILE_HORIZONTAL, MDITILE_SKIPDISABLED, RuntimeError, Win16ArrangeChild,
    Win16ChildArrangeMode, Win16HostPoint, Win16HostRect, Win16HostWindow, Win16WindowCall,
    Win16WindowCallResult, Win16WindowInsertAfter, Win16WindowPlacement, Win16WindowSearchClass,
    Win16WindowTarget,
};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MapWindowPoints, MonitorFromRect, MonitorFromWindow, ScreenToClient, WindowFromDC,
};
use windows_sys::Win32::System::WindowsProgramming::{WINNLSEnableIME, WINNLSGetEnableStatus};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ArrangeIconicWindows, CascadeWindows, ChildWindowFromPoint, ChildWindowFromPointEx,
    FindWindowW, FlashWindow, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetClientRect, GetClipCursor,
    GetCursorPos, GetLastActivePopup, GetTopWindow, GetWindowLongW, GetWindowPlacement,
    GetWindowRect, HWND_BOTTOM, HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST, MDITILE_ZORDER, MoveWindow,
    SWP_NOZORDER, SetCursorPos, SetWindowPlacement, SetWindowPos, ShowOwnedPopups, TileWindows,
    WINDOWPLACEMENT, WPF_RESTORETOMAXIMIZED, WPF_SETMINPOSITION, WS_CHILD, WS_EX_TOOLWINDOW,
    WS_POPUP, WindowFromPoint,
};

use super::win16_window_worker::{self as worker, WorkerState};

type SharedWorker = Rc<RefCell<WorkerState>>;

#[path = "win16_window_defer.rs"]
mod defer;

/// Keep native failure separate from rectangle contents and guest return ABI.
pub(super) fn get_clip_cursor_with(read: impl FnOnce(&mut RECT) -> bool) -> Win16WindowCallResult {
    let mut rect = RECT::default();
    let success = read(&mut rect);
    Win16WindowCallResult::Rect(success.then_some(host_rect(rect)))
}

pub(super) fn execute(
    state: &SharedWorker,
    call: Win16WindowCall,
) -> Result<Win16WindowCallResult, RuntimeError> {
    use Win16WindowCall as Call;
    use Win16WindowCallResult as ResultValue;

    let result = match call {
        Call::SetSysColors { indices, colors } => ResultValue::Boolean(
            crate::windows::win16_user_services_system::set_sys_colors(&indices, &colors)?,
        ),
        Call::EndDeferWindowPos { positions } => {
            ResultValue::Boolean(defer::execute(state, positions))
        }
        call @ (Call::CreateCaret { .. }
        | Call::DestroyCaret
        | Call::SetCaretPos { .. }
        | Call::HideCaret { .. }
        | Call::ShowCaret { .. }
        | Call::GetCaretPos) => super::win16_window_caret::execute(state, call)?,
        Call::GetWindowPlacement { window } => ResultValue::Placement(
            hwnd(state, window)
                .filter(|native| !native.is_null())
                .and_then(read_window_placement),
        ),
        Call::SetWindowPlacement { window, placement } => ResultValue::Boolean(
            hwnd(state, window)
                .filter(|native| !native.is_null())
                .is_some_and(|native| write_window_placement(native, placement)),
        ),
        Call::GetClipCursor => {
            // Read only. Access can fail (including WINSTA_READATTRIBUTES);
            // never substitute screen bounds or alter the global clip region.
            // SAFETY: GetClipCursor writes into a caller-owned RECT.
            let read = get_clip_cursor_with(|rect| unsafe { GetClipCursor(rect) != 0 });
            // Windows 3.1 Programmer's Reference, Volume 2: GetClipCursor is
            // void and fills a RECT of signed ints. An edge outside that int
            // is not stored. The call has no failure value, so the guest
            // buffer stays unchanged.
            match read {
                ResultValue::Rect(rect) => ResultValue::Rect(rect.filter(|rect| {
                    [rect.left, rect.top, rect.right, rect.bottom]
                        .into_iter()
                        .all(|edge| i16::try_from(edge).is_ok())
                })),
                other => other,
            }
        }
        // SAFETY: SetCursorPos takes integer coordinates.
        Call::SetCursorPos { x, y } => {
            ResultValue::Boolean(unsafe { SetCursorPos(i32::from(x), i32::from(y)) != 0 })
        }
        Call::ClipCursor { rect } => ResultValue::Boolean(super::win16_cursor_clip::set(rect)?),
        Call::GetCursorPos => {
            let mut point = POINT::default();
            // SAFETY: GetCursorPos writes into a caller-owned POINT.
            let success = unsafe { GetCursorPos(&mut point) != 0 };
            // Windows 3.1 Programmer's Reference, Volume 2: GetCursorPos is
            // void and fills a POINT of signed ints. A coordinate outside that
            // int is not stored. The call has no failure value, so the guest
            // buffer stays unchanged.
            let point = success
                .then_some(host_point(point))
                .filter(|point| i16::try_from(point.x).is_ok() && i16::try_from(point.y).is_ok());
            ResultValue::Point(point)
        }
        call @ (Call::SetWindowProperty { .. }
        | Call::GetWindowProperty { .. }
        | Call::RemoveWindowProperty { .. }
        | Call::EnumWindowProperties { .. }) => {
            super::win16_window_properties::execute(state, call)?
        }
        Call::WindowData(call) => {
            ResultValue::WindowData(super::win16_window_data::execute(state, call)?)
        }
        // Win16 CloseWindow has no effect on popup or child windows. Resolve
        // the exact identity and drop worker borrows before native callbacks.
        // Native BOOL stays internal; the guest ABI is void, not Win32 BOOL.
        Call::CloseWindow { window } => ResultValue::Boolean(
            hwnd(state, window)
                .filter(|native| !native.is_null())
                // SAFETY: `GetWindowLongW` uses caller-owned borrows that stay live for this synchronous call. Invalid handles return the API's failure code, and no guest address is passed.
                .is_some_and(|native| unsafe {
                    let style = GetWindowLongW(native, GWL_STYLE) as u32;
                    style & (WS_POPUP | WS_CHILD) == 0
                        && crate::windows::win32_safe::close_window(native) != 0
                }),
        ),
        Call::ArrangeIconicWindows { window } => ResultValue::Integer(
            // SAFETY: `ArrangeIconicWindows` uses caller-owned borrows that stay live for this synchronous call. Invalid handles return the API's failure code, and no guest address is passed.
            arrange_iconic_windows_with(state, window, |native| unsafe {
                ArrangeIconicWindows(native)
            }) as i32,
        ),
        Call::ArrangeChildWindows {
            parent,
            children,
            flags,
            mode,
        } => ResultValue::Integer(arrange_child_windows(state, parent, &children, flags, mode)),
        // OpenIcon owns WM_QUERYOPEN, restoration and activation, and returns
        // success rather than ShowWindow's previous visibility. Resolve exact
        // identity before the call and retain no worker borrow over reentry.
        Call::OpenIcon { window } => ResultValue::Boolean(
            hwnd(state, window)
                .is_some_and(|native| crate::windows::win32_safe::open_icon(native) != 0),
        ),
        Call::FlashWindow { window, invert } => ResultValue::Boolean(flash_window_with(
            state,
            window,
            invert,
            |native| crate::windows::win32_safe::is_iconic(native) != 0,
            // SAFETY: `FlashWindow` uses caller-owned borrows that stay live for this synchronous call. Invalid handles return the API's failure code, and no guest address is passed.
            |native, invert| unsafe { FlashWindow(native, i32::from(invert)) != 0 },
        )),
        Call::IsIconic { window } => ResultValue::Boolean(
            hwnd(state, window)
                .is_some_and(|native| crate::windows::win32_safe::is_iconic(native) != 0),
        ),
        Call::GetWindowRect { window } => {
            let mut rect = RECT::default();
            let success = hwnd(state, window)
                // SAFETY: GetWindowRect writes into a caller-owned RECT that outlives the call.
                .is_some_and(|native| unsafe { GetWindowRect(native, &mut rect) != 0 });
            ResultValue::Rect(success.then_some(host_rect(rect)))
        }
        Call::GetClientRect { window } => {
            let mut rect = RECT::default();
            let success = hwnd(state, window)
                // SAFETY: GetClientRect writes into a caller-owned RECT that outlives the call.
                .is_some_and(|native| unsafe { GetClientRect(native, &mut rect) != 0 });
            ResultValue::Rect(success.then_some(host_rect(rect)))
        }
        Call::EnableWindow { window, enable } => {
            ResultValue::Boolean(hwnd(state, window).is_some_and(|native| {
                crate::windows::win32_safe::enable_window(native, i32::from(enable)) != 0
            }))
        }
        Call::IsWindowEnabled { window } => ResultValue::Boolean(
            hwnd(state, window)
                .is_some_and(|native| crate::windows::win32_safe::is_window_enabled(native) != 0),
        ),
        // Keep the previous enabled state verbatim; FALSE is a valid value.
        // Resolution drops worker borrows before native IME can reenter a
        // guest WndProc through this operation's callback continuation.
        Call::EnableIme { window, enable } => ResultValue::Boolean(
            hwnd(state, window)
                // SAFETY: `WINNLSEnableIME` uses caller-owned borrows that stay live for this synchronous call. Invalid handles return the API's failure code, and no guest address is passed.
                .is_some_and(|native| unsafe { WINNLSEnableIME(native, i32::from(enable)) != 0 }),
        ),
        Call::GetImeEnableStatus { window } => ResultValue::Boolean(
            hwnd(state, window)
                // SAFETY: `WINNLSGetEnableStatus` uses caller-owned borrows that stay live for this synchronous call. Invalid handles return the API's failure code, and no guest address is passed.
                .is_some_and(|native| unsafe { WINNLSGetEnableStatus(native) != 0 }),
        ),
        Call::BringWindowToTop { window } => ResultValue::Boolean(
            hwnd(state, window)
                .is_some_and(|native| crate::windows::win32_safe::bring_window_to_top(native) != 0),
        ),
        Call::GetParent { window } => {
            let native =
                hwnd(state, window).map(|native| crate::windows::win32_safe::get_parent(native));
            ResultValue::Window(match native {
                Some(native) => token_for_native(state, native)?,
                None => None,
            })
        }
        Call::IsChild { parent, child } => {
            ResultValue::Boolean(match (hwnd(state, parent), hwnd(state, child)) {
                (Some(parent), Some(child)) => {
                    crate::windows::win32_safe::is_child(parent, child) != 0
                }
                _ => false,
            })
        }
        Call::IsWindow { window } => ResultValue::Boolean(
            hwnd(state, window)
                .is_some_and(|native| crate::windows::win32_safe::is_window(native) != 0),
        ),
        Call::IsWindowVisible { window } => ResultValue::Boolean(
            hwnd(state, window)
                .is_some_and(|native| crate::windows::win32_safe::is_window_visible(native) != 0),
        ),
        Call::FindWindow { class, title } => {
            let title = title
                .as_deref()
                .map(|bytes| super::win16_window_text_context::wide_z_from_guest(state, bytes))
                .transpose()?;
            let class = match class {
                Some(Win16WindowSearchClass::Name(name)) => Some(
                    super::win16_window_text_context::wide_z_from_guest(state, &name)?,
                ),
                Some(Win16WindowSearchClass::Registered(class)) => {
                    let Some(class) = state.borrow().classes.get(&class).cloned() else {
                        return Ok(ResultValue::Window(None));
                    };
                    Some(super::win16_window_text_context::wide_z_from_guest(
                        state,
                        &class.name[..class.name.len().saturating_sub(1)],
                    )?)
                }
                None => None,
            };
            // SAFETY: `FindWindowW` uses caller-owned borrows that stay live for this synchronous call. Invalid handles return the API's failure code, and no guest address is passed.
            let native = unsafe {
                FindWindowW(
                    class
                        .as_ref()
                        .map_or(std::ptr::null(), |value| value.as_ptr()),
                    title
                        .as_ref()
                        .map_or(std::ptr::null(), |value| value.as_ptr()),
                )
            };
            ResultValue::Window(token_for_native(state, native)?)
        }
        Call::DestroyWindow { window } => {
            let (succeeded, retirements) = match window {
                Win16WindowTarget::Mapped(token) => worker::destroy_window_operation(state, token),
                Win16WindowTarget::Null | Win16WindowTarget::Invalid => (
                    false,
                    runtime::Win16HostWindowRetirementBatch {
                        receipts: Vec::new(),
                        invalidated_menus: Vec::new(),
                    },
                ),
            };
            ResultValue::Destroyed {
                succeeded,
                retirements,
            }
        }
        Call::GetClassName { window, capacity } => {
            let mut wide = vec![0xFFFF_u16; usize::from(capacity).max(1)];
            let native = hwnd(state, window);
            let valid_window =
                native.is_some_and(|native| crate::windows::win32_safe::is_window(native) != 0);
            let native_count = if capacity == 0 {
                0
            } else if let Some(native) = native {
                // SAFETY: GetClassNameW writes into a caller-owned UTF-16 buffer of the capacity passed with it.
                unsafe { GetClassNameW(native, wide.as_mut_ptr(), i32::from(capacity)) }
            } else {
                0
            };
            let (count, bytes) = if native_count > 0 {
                let units = native_count as usize;
                if units >= wide.len() || wide[units] != 0 || wide[..units].contains(&0) {
                    return Err(RuntimeError::new(
                        runtime::DiagnosticKind::HostFailure,
                        "GetClassNameW returned an invalid terminated UTF-16 prefix",
                    ));
                }
                let encoded = state
                    .borrow()
                    .text_codec
                    .from_wide_bounded(&wide[..units], usize::from(capacity).saturating_sub(1))?;
                if encoded.used_default_char == Some(true) {
                    super::win16_window_position::report_diagnostic(
                        state,
                        runtime::DiagnosticKind::CompatibilityGap,
                        "native window class name used the guest code-page default replacement",
                    );
                }
                let count = i32::try_from(encoded.bytes.len()).unwrap_or(i32::MAX);
                let mut bytes = encoded.bytes;
                bytes.try_reserve(1).map_err(|error| {
                    RuntimeError::with_source(
                        runtime::DiagnosticKind::ResourceExhausted,
                        "terminate copied Win16 class name",
                        error,
                    )
                })?;
                bytes.push(0);
                (count, bytes)
            } else if capacity == 1 && valid_window {
                (0, vec![0])
            } else {
                (0, Vec::new())
            };
            let class = if native_count > 0 || (capacity == 1 && valid_window) {
                native.and_then(|native| worker::registered_class_for_native(state, native))
            } else {
                None
            };
            ResultValue::ClassName {
                count,
                bytes,
                registered_class: class,
            }
        }
        Call::SetActiveWindow { window } => {
            let native = hwnd(state, window)
                .map(|native| crate::windows::win32_safe::set_active_window(native));
            ResultValue::Window(match native {
                Some(native) => token_for_native(state, native)?,
                None => None,
            })
        }
        Call::GetActiveWindow => {
            let native = crate::windows::win32_safe::active_window();
            ResultValue::Window(token_for_native(state, native)?)
        }
        Call::GetWindow { window, command } => {
            let native = hwnd(state, window)
                .map(|native| crate::windows::win32_safe::get_window(native, u32::from(command)));
            ResultValue::Window(match native {
                Some(native) => token_for_native(state, native)?,
                None => None,
            })
        }
        Call::GetTopWindow { window } => {
            // SAFETY: GetTopWindow returns the top child, or null.
            let native = hwnd(state, window).map(|native| unsafe { GetTopWindow(native) });
            ResultValue::Window(match native {
                Some(native) => token_for_native(state, native)?,
                None => None,
            })
        }
        Call::ShowOwnedPopups { window, show } => ResultValue::Boolean(
            hwnd(state, window)
                // SAFETY: `ShowOwnedPopups` uses caller-owned borrows that stay live for this synchronous call. Invalid handles return the API's failure code, and no guest address is passed.
                .is_some_and(|native| unsafe { ShowOwnedPopups(native, i32::from(show)) != 0 }),
        ),
        Call::IsZoomed { window } => ResultValue::Boolean(
            hwnd(state, window)
                .is_some_and(|native| crate::windows::win32_safe::is_zoomed(native) != 0),
        ),
        Call::GetDlgCtrlId { window } => {
            ResultValue::Integer(hwnd(state, window).map_or(0, |native| {
                crate::windows::win32_safe::get_dlg_ctrl_id(native)
            }))
        }
        Call::GetDesktopWindow => {
            let native = crate::windows::win32_safe::desktop_window();
            ResultValue::Window(token_for_native(state, native)?)
        }
        Call::GetLastActivePopup { window } => {
            let native = hwnd(state, window)
                // SAFETY: `GetLastActivePopup` uses caller-owned borrows that stay live for this synchronous call. Invalid handles return the API's failure code, and no guest address is passed.
                .map(|native| unsafe { GetLastActivePopup(native) });
            ResultValue::Window(match native {
                Some(native) => token_for_native(state, native)?,
                None => None,
            })
        }
        Call::ClientToScreen { window, point } => {
            let mut point = native_point(point);
            let success = hwnd(state, window)
                // SAFETY: ClientToScreen writes a caller-owned POINT.
                .is_some_and(|native| unsafe { ClientToScreen(native, &mut point) != 0 });
            ResultValue::Point(success.then_some(host_point(point)))
        }
        Call::ScreenToClient { window, point } => {
            let mut point = native_point(point);
            let success = hwnd(state, window)
                // SAFETY: ScreenToClient writes a caller-owned POINT.
                .is_some_and(|native| unsafe { ScreenToClient(native, &mut point) != 0 });
            ResultValue::Point(success.then_some(host_point(point)))
        }
        Call::MapWindowPoints {
            from,
            to,
            mut points,
        } => {
            let (Some(from), Some(to)) = (hwnd(state, from), hwnd(state, to)) else {
                return Ok(ResultValue::Points(None));
            };
            for point in &mut points {
                let mut native = native_point(*point);
                // Win16 maps points, including the two RECT16 corners, without
                // Win32's later two-point RTL rectangle edge reordering. Map
                // each point separately as documented for independent points:
                // https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-mapwindowpoints
                // Zero displacement is successful, so distinguish it from an
                // error via last-error, never by testing the packed offset alone.
                crate::windows::win32_safe::set_last_error(0);
                // SAFETY: MapWindowPoints converts a caller-owned POINT slice.
                let displacement = unsafe { MapWindowPoints(from, to, &mut native, 1) };
                if displacement == 0 && (crate::windows::win32_safe::last_error()) != 0 {
                    return Ok(ResultValue::Points(None));
                }
                *point = host_point(native);
            }
            ResultValue::Points(Some(points))
        }
        Call::WindowFromDc { dc } => {
            let dcs = { state.borrow().dcs.clone() };
            let Some(dc_use) = dcs.lease_dc(dc)? else {
                return Ok(ResultValue::Window(None));
            };
            // Cleanup ownership is not window association: a callback may
            // supply a memory DC. Ask USER using the exact live native HDC.
            // SAFETY: `WindowFromDC` uses caller-owned borrows that stay live for this synchronous call. Invalid handles return the API's failure code, and no guest address is passed.
            let native = unsafe { WindowFromDC(dc_use.native()) };
            ResultValue::Window(token_for_native(state, native)?)
        }
        Call::WindowFromPoint { point } => {
            // SAFETY: `WindowFromPoint` uses caller-owned borrows that stay live for this synchronous call. Invalid handles return the API's failure code, and no guest address is passed.
            let native = unsafe { WindowFromPoint(native_point(point)) };
            ResultValue::Window(token_for_native(state, native)?)
        }
        Call::ChildWindowFromPoint { parent, point } => {
            let native = hwnd(state, parent)
                // SAFETY: `ChildWindowFromPoint` uses caller-owned borrows that stay live for this synchronous call. Invalid handles return the API's failure code, and no guest address is passed.
                .map(|parent| unsafe { ChildWindowFromPoint(parent, native_point(point)) });
            ResultValue::Window(match native {
                Some(native) => token_for_native(state, native)?,
                None => None,
            })
        }
        Call::ChildWindowFromPointEx {
            parent,
            point,
            flags,
        } => {
            // USER owns immediate-child z-order, client-relative hit testing,
            // and the CWP_SKIP* rules. Resolve both input and result through
            // the existing opaque token/incarnation boundary.
            // SAFETY: `ChildWindowFromPointEx` uses caller-owned borrows that stay live for this synchronous call. Invalid handles return the API's failure code, and no guest address is passed.
            let native = hwnd(state, parent).map(|parent| unsafe {
                ChildWindowFromPointEx(parent, native_point(point), u32::from(flags))
            });
            ResultValue::Window(match native {
                Some(native) => token_for_native(state, native)?,
                None => None,
            })
        }
        Call::MoveWindow {
            window,
            x,
            y,
            width,
            height,
            repaint,
        } => {
            // SAFETY: MoveWindow takes no caller pointer. The HWND is a window on this thread.
            ResultValue::Boolean(hwnd(state, window).is_some_and(|native| unsafe {
                MoveWindow(
                    native,
                    i32::from(x),
                    i32::from(y),
                    i32::from(width),
                    i32::from(height),
                    i32::from(repaint),
                ) != 0
            }))
        }
        Call::SetWindowPos {
            window,
            insert_after,
            x,
            y,
            width,
            height,
            flags,
        } => {
            let insert_after = if u32::from(flags) & SWP_NOZORDER != 0 {
                // The ignored token need not exist or identify a live window.
                Some(HWND_TOP)
            } else {
                match insert_after {
                    Win16WindowInsertAfter::Top => Some(HWND_TOP),
                    Win16WindowInsertAfter::Bottom => Some(HWND_BOTTOM),
                    Win16WindowInsertAfter::Topmost => Some(HWND_TOPMOST),
                    Win16WindowInsertAfter::NotTopmost => Some(HWND_NOTOPMOST),
                    Win16WindowInsertAfter::Window(token) => {
                        super::win16_window_identity::resolve_user_window(state, token)
                    }
                }
            };
            // Both operands use the worker's normal USER identity checks. No
            // state borrow crosses USER's synchronous window callbacks, and
            // no saved HWND is adopted or dereferenced after native return.
            ResultValue::Boolean(match (hwnd(state, window), insert_after) {
                // SAFETY: SetWindowPos takes no caller pointer. The HWND is a window on this thread.
                (Some(native), Some(insert_after)) => unsafe {
                    SetWindowPos(
                        native,
                        insert_after,
                        i32::from(x),
                        i32::from(y),
                        i32::from(width),
                        i32::from(height),
                        // Win16 does not define the later asynchronous flag.
                        // Do not let it escape this synchronous USER operation.
                        u32::from(flags) & !0x4000,
                    ) != 0
                },
                _ => false,
            })
        }
    };
    Ok(result)
}

fn hwnd(state: &SharedWorker, target: Win16WindowTarget) -> Option<HWND> {
    match target {
        Win16WindowTarget::Null => Some(std::ptr::null_mut()),
        Win16WindowTarget::Invalid => None,
        Win16WindowTarget::Mapped(token) => {
            super::win16_window_identity::resolve_user_window(state, token)
        }
    }
}

// Win16's minimized-window contract differs from Win32: ignore the invert
// argument, flash the icon once, and return nonzero. Zero from native FlashWindow
// is a valid prior-inactive result, not a GetLastError-style failure sentinel.
// Never apply the iconic override to a null, stale, or callback-retired target.
pub(super) fn flash_window_with(
    state: &SharedWorker,
    target: Win16WindowTarget,
    invert: bool,
    is_iconic: impl FnOnce(HWND) -> bool,
    flash: impl FnOnce(HWND, bool) -> bool,
) -> bool {
    let Win16WindowTarget::Mapped(token) = target else {
        return false;
    };
    let resolve = || super::win16_window_identity::resolve_user_window(state, token);
    let Some(native) = resolve() else {
        return false;
    };
    let iconic = is_iconic(native);
    if resolve() != Some(native) {
        return false;
    }
    // Resolution retains no worker borrow across native window procedures.
    let previously_active = flash(native, iconic || invert);
    previously_active || (iconic && resolve() == Some(native))
}

fn token_for_native(
    state: &SharedWorker,
    native: HWND,
) -> Result<Option<Win16HostWindow>, RuntimeError> {
    if native.is_null() {
        return Ok(None);
    }
    worker::token_for_native(state, native).map(Some)
}

fn host_rect(rect: RECT) -> Win16HostRect {
    Win16HostRect {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    }
}

fn native_point(point: Win16HostPoint) -> POINT {
    POINT {
        x: point.x,
        y: point.y,
    }
}

fn host_point(point: POINT) -> Win16HostPoint {
    Win16HostPoint {
        x: point.x,
        y: point.y,
    }
}

// Windows 3.1 positions are screen coordinates, the same rectangle
// GetWindowRect reports for the restored window. Win32 workspace coordinates
// for a top-level window without WS_EX_TOOLWINDOW keep that monitor's virtual
// origin. They differ from screen coordinates by rcWork - rcMonitor on each
// axis, not by the absolute work-area origin.
// https://learn.microsoft.com/windows/win32/api/winuser/ns-winuser-windowplacement
fn read_window_placement(native: HWND) -> Option<Win16WindowPlacement> {
    let mut placement = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    // SAFETY: GetWindowPlacement writes a caller-owned WINDOWPLACEMENT. An invalid handle returns zero, and no guest address is passed.
    if unsafe { GetWindowPlacement(native, &mut placement) } == 0 {
        return None;
    }
    let delta = placement_delta_for_window(native)?;
    Some(Win16WindowPlacement {
        flags: placement.flags,
        show_command: placement.showCmd,
        minimum: offset_point(placement.ptMinPosition.x, placement.ptMinPosition.y, delta)?,
        maximum: offset_point(placement.ptMaxPosition.x, placement.ptMaxPosition.y, delta)?,
        normal: offset_host_rect(host_rect(placement.rcNormalPosition), delta)?,
    })
}

fn write_window_placement(native: HWND, placement: Win16WindowPlacement) -> bool {
    // Convert before the native call. SetWindowPlacement can reenter a window
    // procedure, so this function retains no worker borrow. The destination
    // monitor comes from the requested normal rectangle, not the current bounds.
    let Some(delta) = placement_delta_for_normal(native, placement.normal).and_then(negate_delta)
    else {
        return false;
    };
    let Some(minimum) = offset_point(placement.minimum.x, placement.minimum.y, delta) else {
        return false;
    };
    let Some(maximum) = offset_point(placement.maximum.x, placement.maximum.y, delta) else {
        return false;
    };
    let Some(normal) = offset_host_rect(placement.normal, delta) else {
        return false;
    };
    let placement = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        // Windows 3.1 defines only these two flags. WPF_ASYNCWINDOWPLACEMENT
        // is absent from that header and would leave this USER worker.
        flags: placement.flags & (WPF_SETMINPOSITION | WPF_RESTORETOMAXIMIZED),
        showCmd: placement.show_command,
        ptMinPosition: native_point(minimum),
        ptMaxPosition: native_point(maximum),
        rcNormalPosition: RECT {
            left: normal.left,
            top: normal.top,
            right: normal.right,
            bottom: normal.bottom,
        },
    };
    // SAFETY: SetWindowPlacement reads a caller-owned WINDOWPLACEMENT. An invalid handle returns zero, and no guest address is passed.
    unsafe { SetWindowPlacement(native, &placement) != 0 }
}

fn placement_delta_for_window(native: HWND) -> Option<(i32, i32)> {
    if !(workspace_placement(native)?) {
        return Some((0, 0));
    }
    // SAFETY: MonitorFromWindow returns the monitor nearest this window. No guest address is passed.
    let monitor = unsafe { MonitorFromWindow(native, MONITOR_DEFAULTTONEAREST) };
    monitor_work_delta(monitor)
}

fn placement_delta_for_normal(native: HWND, normal: Win16HostRect) -> Option<(i32, i32)> {
    if !(workspace_placement(native)?) {
        return Some((0, 0));
    }
    let normal = RECT {
        left: normal.left,
        top: normal.top,
        right: normal.right,
        bottom: normal.bottom,
    };
    // SAFETY: MonitorFromRect reads a caller-owned screen rectangle. No guest address is passed.
    let monitor = unsafe { MonitorFromRect(&normal, MONITOR_DEFAULTTONEAREST) };
    monitor_work_delta(monitor)
}

fn workspace_placement(native: HWND) -> Option<bool> {
    if native.is_null() {
        return None;
    }
    let style = window_long(native, GWL_STYLE)?;
    let extended = window_long(native, GWL_EXSTYLE)?;
    Some(style & WS_CHILD == 0 && extended & WS_EX_TOOLWINDOW == 0)
}

fn monitor_work_delta(monitor: HMONITOR) -> Option<(i32, i32)> {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: GetMonitorInfoW writes a caller-owned MONITORINFO. A null or invalid monitor returns zero, and no guest address is passed.
    if unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
        return None;
    }
    Some((
        info.rcWork.left.checked_sub(info.rcMonitor.left)?,
        info.rcWork.top.checked_sub(info.rcMonitor.top)?,
    ))
}

fn window_long(native: HWND, index: i32) -> Option<u32> {
    // Style zero is WS_OVERLAPPED, so distinguish it from failure with last-error.
    crate::windows::win32_safe::set_last_error(0);
    // SAFETY: GetWindowLongW reads one window integer. Failure returns zero and sets last-error, and no guest address is passed.
    let value = unsafe { GetWindowLongW(native, index) };
    if value == 0 && crate::windows::win32_safe::last_error() != 0 {
        None
    } else {
        Some(value as u32)
    }
}

fn negate_delta(delta: (i32, i32)) -> Option<(i32, i32)> {
    Some((delta.0.checked_neg()?, delta.1.checked_neg()?))
}

fn offset_point(x: i32, y: i32, delta: (i32, i32)) -> Option<Win16HostPoint> {
    // USER uses (-1,-1) for an unspecified min/max position. It is not a
    // location in either coordinate system, including across monitors.
    if (x, y) == (-1, -1) {
        return Some(Win16HostPoint { x, y });
    }
    Some(Win16HostPoint {
        x: x.checked_add(delta.0)?,
        y: y.checked_add(delta.1)?,
    })
}

fn offset_host_rect(rect: Win16HostRect, delta: (i32, i32)) -> Option<Win16HostRect> {
    Some(Win16HostRect {
        left: rect.left.checked_add(delta.0)?,
        top: rect.top.checked_add(delta.1)?,
        right: rect.right.checked_add(delta.0)?,
        bottom: rect.bottom.checked_add(delta.1)?,
    })
}

// NULL has special meanings in several USER APIs. This API requires an exact
// live parent mapping, never an implicit desktop fallback. Owned windows use
// cookie identity; foreign windows retain ordinary USER liveness resolution.
// Identity resolution finishes, and releases all state borrows, before the
// synchronous native placement call.
fn arrange_child_windows(
    state: &SharedWorker,
    parent: Win16HostWindow,
    children: &[Win16HostWindow],
    flags: u16,
    mode: Win16ChildArrangeMode,
) -> i32 {
    let mut hwnds = Vec::new();
    for &child in children {
        let Some(hwnd) = super::win16_window_identity::resolve_user_window(state, child) else {
            continue;
        };
        // IsIconic, IsWindowEnabled, and IsWindowVisible do not enter a guest
        // procedure. Drop each resolution before the next query.
        let child_state = Win16ArrangeChild {
            window: child,
            iconic: (crate::windows::win32_safe::is_iconic(hwnd) != 0),
            enabled: (crate::windows::win32_safe::is_window_enabled(hwnd) != 0),
            visible: (crate::windows::win32_safe::is_window_visible(hwnd) != 0),
        };
        if child_state.participates(flags) {
            hwnds.push(hwnd);
        }
    }
    if hwnds.is_empty() {
        return 0;
    }
    let Some(parent_hwnd) = super::win16_window_identity::resolve_user_window(state, parent) else {
        return 0;
    };
    // MDITILE_ZORDER asks native USER for stacking order. The guest flag word
    // only contributes the Windows 3.1 horizontal and skip-disabled bits.
    let how = match mode {
        Win16ChildArrangeMode::Cascade => u32::from(flags & MDITILE_SKIPDISABLED) | MDITILE_ZORDER,
        Win16ChildArrangeMode::Tile => {
            u32::from(flags & (MDITILE_HORIZONTAL | MDITILE_SKIPDISABLED)) | MDITILE_ZORDER
        }
    };
    // SAFETY: `CascadeWindows`, `TileWindows` uses caller-owned borrows that stay live for this synchronous call. Invalid handles return the API's failure code, and no guest address is passed.
    let count = unsafe {
        match mode {
            Win16ChildArrangeMode::Cascade => CascadeWindows(
                parent_hwnd,
                how,
                std::ptr::null(),
                hwnds.len() as u32,
                hwnds.as_ptr(),
            ),
            Win16ChildArrangeMode::Tile => TileWindows(
                parent_hwnd,
                how,
                std::ptr::null(),
                hwnds.len() as u32,
                hwnds.as_ptr(),
            ),
        }
    };
    i32::from(count)
}

pub(super) fn arrange_iconic_windows_with(
    state: &SharedWorker,
    target: Win16WindowTarget,
    native_call: impl FnOnce(HWND) -> u32,
) -> u32 {
    let Win16WindowTarget::Mapped(token) = target else {
        return 0;
    };
    let Some(native) = super::win16_window_identity::resolve_user_window(state, token) else {
        return 0;
    };
    native_call(native)
}

#[cfg(test)]
#[path = "win16_window_child_queries_tests.rs"]
mod child_queries_tests;

#[cfg(test)]
#[path = "win16_window_placement_tests.rs"]
mod placement_tests;
