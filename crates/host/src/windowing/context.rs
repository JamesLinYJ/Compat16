use super::events::{decode_character, decode_key, decode_mouse};
use super::paint::paint_window;
use graphics::{HostEvent, MouseButton, WindowHandle};
use std::cell::{Cell, RefCell};
use std::sync::mpsc::Sender;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, GWLP_USERDATA, GetWindowLongPtrW, SetWindowLongPtrW, WM_CANCELMODE,
    WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS, WM_NCDESTROY,
    WM_PAINT, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use super::WindowingError;

#[derive(Debug)]
pub(super) enum CallbackRecord {
    Event(HostEvent),
    Failure(WindowingError),
}

pub(super) struct WindowContext {
    pub(super) handle: WindowHandle,
    pub(super) events: Sender<CallbackRecord>,
    pub(super) surface: RefCell<Option<std::rc::Rc<super::paint::Frame>>>,
    pub(super) painted: Cell<bool>,
    drag: Cell<Option<Drag>>,
    destroyed: Cell<bool>,
}

impl WindowContext {
    pub(super) fn new(handle: WindowHandle, events: Sender<CallbackRecord>) -> Self {
        Self {
            handle,
            events,
            surface: RefCell::new(None),
            painted: Cell::new(false),
            drag: Cell::new(None),
            destroyed: Cell::new(false),
        }
    }

    pub(super) fn is_destroyed(&self) -> bool {
        self.destroyed.get()
    }

    pub(super) fn emit(&self, event: HostEvent) {
        let _ = self.events.send(CallbackRecord::Event(event));
    }

    pub(super) fn track_drag(&self) {
        self.drag.set(Some(Drag::default()));
    }

    fn pointer(&self, hwnd: HWND, event: HostEvent) {
        let Some(mut drag) = self.drag.get() else {
            self.emit(event);
            return;
        };
        let was_down = drag.any_down();
        drag.update(&event);
        self.drag.set(Some(drag));
        self.emit(event);
        // Publish state before USER32 can synchronously notify a window
        // about capture changes. Never take capture from a different HWND.
        if !was_down && drag.any_down() {
            // SAFETY: Only the window receiving its own button press is used.
            unsafe {
                if GetCapture().is_null() {
                    SetCapture(hwnd);
                }
            }
        } else if was_down && !drag.any_down() {
            release_own_capture(hwnd);
        }
    }

    fn cancel_drag(&self, hwnd: HWND, changed: bool) {
        if let Some(mut drag) = self.drag.get()
            && drag.any_down()
        {
            self.drag.set(Some(Drag::default()));
            drag.release(self.handle, |event| self.emit(event));
            if !changed {
                release_own_capture(hwnd);
            }
        }
    }

    pub(super) fn report_native_failure(&self, operation: &'static str) {
        let error = { crate::windows::win32_safe::last_error() };
        let _ = self
            .events
            .send(CallbackRecord::Failure(WindowingError::Native {
                operation,
                code: (error != 0).then_some(error),
            }));
    }

    pub(super) fn report_failure(&self, error: WindowingError) {
        let _ = self.events.send(CallbackRecord::Failure(error));
    }
}

fn release_own_capture(hwnd: HWND) {
    // SAFETY: Release only this thread's capture on this exact HWND.
    unsafe {
        if GetCapture() == hwnd {
            ReleaseCapture();
        }
    }
}

const BUTTONS: [MouseButton; 3] = [MouseButton::Left, MouseButton::Right, MouseButton::Middle];

#[derive(Default, Clone, Copy)]
struct Drag {
    down: [bool; 3],
    last: (i16, i16),
}

impl Drag {
    fn any_down(&self) -> bool {
        self.down.contains(&true)
    }

    fn update(&mut self, event: &HostEvent) {
        match *event {
            HostEvent::MouseButton {
                button, down, x, y, ..
            } => {
                if let Some(index) = BUTTONS.iter().position(|b| *b == button) {
                    self.down[index] = down;
                }
                self.last = (x, y);
            }
            HostEvent::MouseMove { x, y, .. } => self.last = (x, y),
            _ => {}
        }
    }

    fn release(&mut self, window: WindowHandle, mut emit: impl FnMut(HostEvent)) {
        for (button, down) in BUTTONS.into_iter().zip(&mut self.down) {
            if std::mem::take(down) {
                emit(HostEvent::MouseButton {
                    window,
                    button,
                    down: false,
                    x: self.last.0,
                    y: self.last.1,
                });
            }
        }
    }
}

/// Window procedure installed only on the adapter's private registered class.
/// The panic boundary prevents Rust unwinding from crossing the system ABI.
// SAFETY: Windows calls this function with the system ABI in its signature. Pointer arguments are valid only for this invocation and are not guest addresses.
pub(super) unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    w_param: WPARAM,
    l_param: LPARAM,
) -> LRESULT {
    // SAFETY: The pointers in this block are caller-owned host addresses that stay live for the synchronous operation. They are not guest addresses.
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        window_proc_inner(hwnd, message, w_param, l_param)
    })) {
        Ok(result) => result,
        Err(_) => {
            // SAFETY: The context remains owned by its Windowing record or the
            // synchronous destroy/create caller through this callback return.
            unsafe {
                report_callback_panic(hwnd);
            }
            // SAFETY: hwnd/message parameters are those supplied to this system
            // callback; DefWindowProcW does not retain any borrowed pointers.
            unsafe { DefWindowProcW(hwnd, message, w_param, l_param) }
        }
    }
}

// SAFETY: Callers uphold the pointer and lifetime invariant required by this function. Pointers are host addresses, not guest addresses.
unsafe fn report_callback_panic(hwnd: HWND) {
    // SAFETY: This callback is installed only for our private class. A nonzero
    // GWLP_USERDATA value was written from a stable WindowContext Box owned
    // until WM_NCDESTROY has completed.
    let raw_context = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const WindowContext;
    if !raw_context.is_null() {
        // SAFETY: See the ownership contract above.
        unsafe { &*raw_context }.report_failure(WindowingError::CallbackPanic);
    }
}

// SAFETY: Callers uphold the pointer and lifetime invariant required by this function. Pointers are host addresses, not guest addresses.
unsafe fn window_proc_inner(hwnd: HWND, message: u32, w_param: WPARAM, l_param: LPARAM) -> LRESULT {
    // SAFETY: Only the private class registered by this module stores a pointer
    // in GWLP_USERDATA. The owning Windowing keeps the Box alive until
    // WM_NCDESTROY has returned (including parent-triggered child destruction).
    let raw_context = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const WindowContext;
    let context = if raw_context.is_null() {
        None
    } else {
        // SAFETY: See the callback-context lifetime contract above.
        Some(unsafe { &*raw_context })
    };

    if message == WM_NCDESTROY {
        if let Some(context) = context {
            context.destroyed.set(true);
            // WM_NCDESTROY is the final lifetime notification. Clear the stored
            // pointer before control returns to Windows; Rust frees it afterward.
            // SAFETY: SetWindowLongPtrW writes one window-long slot owned by this window.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
        }
        // SAFETY: Forwarding this final notification is required by USER.
        return unsafe { DefWindowProcW(hwnd, message, w_param, l_param) };
    }

    let Some(context) = context else {
        // Creation failure or an unrelated HWND reached this procedure.
        // SAFETY: DefWindowProcW receives the window-procedure arguments for this message. Pointer parameters stay live for the call.
        return unsafe { DefWindowProcW(hwnd, message, w_param, l_param) };
    };

    match message {
        WM_CLOSE => {
            context.cancel_drag(hwnd, false);
            context.emit(HostEvent::Close {
                window: context.handle,
            });
            // Keep native destruction under portable USER/model control.
            0
        }
        WM_PAINT => {
            paint_window(hwnd, context);
            0
        }
        WM_CHAR => {
            if let Some(event) = decode_character(context.handle, message, w_param, l_param) {
                context.emit(event);
            }
            0
        }
        WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP => {
            if let Some(event) = decode_key(context.handle, message, w_param, l_param) {
                context.emit(event);
            }
            // Keep default system-key behavior, including Alt+F4 -> WM_CLOSE.
            // SAFETY: DefWindowProcW receives the window-procedure arguments for this message. Pointer parameters stay live for the call.
            unsafe { DefWindowProcW(hwnd, message, w_param, l_param) }
        }
        _ => {
            if matches!(message, WM_KILLFOCUS | WM_CANCELMODE | WM_CAPTURECHANGED) {
                context.cancel_drag(hwnd, message == WM_CAPTURECHANGED);
            }
            if let Some(event) = decode_mouse(context.handle, message, w_param, l_param) {
                context.pointer(hwnd, event);
            }
            // Preserve native activation, focus, and non-modeled input behavior.
            // SAFETY: DefWindowProcW receives the window-procedure arguments for this message. Pointer parameters stay live for the call.
            unsafe { DefWindowProcW(hwnd, message, w_param, l_param) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelling_a_drag_releases_only_pressed_buttons_once_at_the_last_position() {
        let window = WindowHandle::from_raw(1).unwrap();
        let mut drag = Drag::default();
        let mouse = |button, down| HostEvent::MouseButton {
            window,
            button,
            down,
            x: 10,
            y: 20,
        };
        drag.update(&mouse(MouseButton::Left, true));
        drag.update(&mouse(MouseButton::Right, true));
        drag.update(&mouse(MouseButton::Left, false));
        assert!(drag.any_down());
        drag.update(&HostEvent::MouseMove {
            window,
            x: -5,
            y: 701,
        });
        let mut events = Vec::new();
        drag.release(window, |event| events.push(event));
        drag.release(window, |event| events.push(event));
        assert!(!drag.any_down());
        assert_eq!(
            events,
            [HostEvent::MouseButton {
                window,
                button: MouseButton::Right,
                down: false,
                x: -5,
                y: 701,
            }]
        );
    }
}
