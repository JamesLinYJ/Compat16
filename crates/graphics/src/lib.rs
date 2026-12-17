//! Portable USER/GDI state and software bitmap operations.
//!
//! This crate deliberately stops at host-facing actions and events. It does not
//! create native windows, call a platform graphics API, or claim that an OS
//! window was successfully shown.
#![forbid(unsafe_code)]

mod gdi;
mod handle;
mod surface;
mod user;

pub use gdi::{BitmapHandle, DeviceContextHandle, Gdi, GdiError};
pub use handle::{HandleError, HandleTable, TypedHandle, WindowHandle};
pub use surface::{Color, DibError, GraphicsError, MAX_SURFACE_PIXELS, RasterOp, Rect, Surface};
pub use user::{
    HostAction, HostEvent, MAX_QUEUED_MESSAGES, MessageQueue, MouseButton, UserError, WM_CHAR,
    WM_CLOSE, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
    WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WindowDescription, WindowInfo,
    WindowMessage, WindowSystem,
};
