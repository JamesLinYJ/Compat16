//! Owned values for Win16 USER window-state and geometry calls.
//!
//! These values are the runtime/host boundary. Guest pointers are validated
//! and copied before constructing a call; native HWNDs remain host-owned and
//! cross this boundary only as opaque `Win16HostWindow` tokens.

use crate::{Win16HostClass, Win16HostPoint, Win16HostRect, Win16HostWindow};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Win16WindowPlacement {
    pub flags: u32,
    pub show_command: u32,
    pub minimum: Win16HostPoint,
    pub maximum: Win16HostPoint,
    pub normal: Win16HostRect,
}

/// Class selector for `FindWindow`. Guest registered classes use their opaque
/// registration token so the host can match the private native class that
/// backs them. Other class names remain ordinary owned bytes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Win16WindowSearchClass {
    Name(Vec<u8>),
    Registered(Win16HostClass),
}

/// `SetWindowPos`'s insertion target. The four USER pseudo-handles are kept
/// distinct from a real opaque window token and converted only in the host.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Win16WindowInsertAfter {
    Top,
    Bottom,
    Topmost,
    NotTopmost,
    Window(Win16HostWindow),
}

/// One retained position change. Window identities are captured when the
/// guest queues it and revalidated together before native batch allocation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Win16DeferredWindowPos {
    pub window: Win16HostWindow,
    pub insert_after: Win16WindowInsertAfter,
    pub x: i16,
    pub y: i16,
    pub width: i16,
    pub height: i16,
    pub flags: u16,
}

/// Windows 3.1 `MDITILE_*` bits used by CascadeChildWindows and TileChildWindows.
pub const MDITILE_HORIZONTAL: u16 = 0x0001;
pub const MDITILE_SKIPDISABLED: u16 = 0x0002;

/// How USER.198 and USER.199 place the same child list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Win16ChildArrangeMode {
    Cascade,
    Tile,
}

/// Native facts used to decide whether one MDI child is arranged.
/// Guest handles never appear here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Win16ArrangeChild {
    pub window: Win16HostWindow,
    pub iconic: bool,
    pub enabled: bool,
    pub visible: bool,
}

impl Win16ArrangeChild {
    /// Windows 3.1 cascades and tiles visible, non-iconic children.
    /// `MDITILE_SKIPDISABLED` also omits a disabled child.
    pub fn participates(self, flags: u16) -> bool {
        self.visible && !self.iconic && (self.enabled || flags & MDITILE_SKIPDISABLED == 0)
    }
}

/// A guest HWND after runtime translation. `Null` preserves the Win16 null
/// handle for native API semantics; `Invalid` prevents an unknown nonzero
/// guest token from being mistaken for native NULL; `Mapped` is an opaque
/// identity resolved only by the host worker.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Win16WindowTarget {
    Null,
    Invalid,
    Mapped(Win16HostWindow),
}

/// Native caret shape. `Solid` and `Gray` are USER's built-in shapes.
/// `Bitmap` is an opaque GDI object token the host already retains. It is
/// not a guest address and it is not a raw `HBITMAP`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Win16CaretShape {
    Solid,
    Gray,
    Bitmap(crate::Win16HostGdiObject),
}

/// One synchronous native USER window operation. The host worker executes the
/// call on the window-owning thread and can suspend it for guest callbacks.
#[derive(Clone, Debug)]
pub enum Win16WindowCall {
    /// The copied arrays stay owned while WM_SYSCOLORCHANGE reenters Win16.
    SetSysColors {
        indices: Vec<i32>,
        colors: Vec<u32>,
    },
    /// The complete Begin/Defer/End sequence is one resumable worker call.
    /// No native HDWP exists while the guest is collecting positions.
    EndDeferWindowPos {
        positions: Vec<Win16DeferredWindowPos>,
    },
    CreateCaret {
        window: Win16WindowTarget,
        shape: Win16CaretShape,
        width: i16,
        height: i16,
    },
    DestroyCaret,
    SetCaretPos {
        x: i16,
        y: i16,
    },
    HideCaret {
        window: Win16WindowTarget,
    },
    ShowCaret {
        window: Win16WindowTarget,
    },
    GetCaretPos,
    WindowData(crate::Win16WindowDataCall),
    SetWindowProperty {
        window: Win16WindowTarget,
        name: crate::Win16HostPropertyName,
        data: u16,
    },
    GetWindowProperty {
        window: Win16WindowTarget,
        name: crate::Win16HostPropertyName,
    },
    RemoveWindowProperty {
        window: Win16WindowTarget,
        name: crate::Win16HostPropertyName,
    },
    EnumWindowProperties {
        window: Win16WindowTarget,
    },
    CloseWindow {
        window: Win16WindowTarget,
    },
    OpenIcon {
        window: Win16WindowTarget,
    },
    FlashWindow {
        window: Win16WindowTarget,
        invert: bool,
    },
    ArrangeIconicWindows {
        window: Win16WindowTarget,
    },
    /// Arrange the supplied MDI children. The runtime already limited the
    /// list to `mdi_children` of one parent. Iconic, hidden, and optionally
    /// disabled windows are omitted before native placement.
    ArrangeChildWindows {
        parent: Win16HostWindow,
        children: Vec<Win16HostWindow>,
        flags: u16,
        mode: Win16ChildArrangeMode,
    },
    IsIconic {
        window: Win16WindowTarget,
    },
    GetWindowRect {
        window: Win16WindowTarget,
    },
    GetClientRect {
        window: Win16WindowTarget,
    },
    EnableWindow {
        window: Win16WindowTarget,
        enable: bool,
    },
    IsWindowEnabled {
        window: Win16WindowTarget,
    },
    /// WINNLSEnableIME returns the previous enabled state, including false.
    EnableIme {
        window: Win16WindowTarget,
        enable: bool,
    },
    GetImeEnableStatus {
        window: Win16WindowTarget,
    },
    BringWindowToTop {
        window: Win16WindowTarget,
    },
    GetParent {
        window: Win16WindowTarget,
    },
    IsWindow {
        window: Win16WindowTarget,
    },
    IsWindowVisible {
        window: Win16WindowTarget,
    },
    FindWindow {
        class: Option<Win16WindowSearchClass>,
        title: Option<Vec<u8>>,
    },
    DestroyWindow {
        window: Win16WindowTarget,
    },
    GetClassName {
        window: Win16WindowTarget,
        capacity: u16,
    },
    SetActiveWindow {
        window: Win16WindowTarget,
    },
    GetActiveWindow,
    GetWindow {
        window: Win16WindowTarget,
        command: u16,
    },
    GetTopWindow {
        window: Win16WindowTarget,
    },
    ShowOwnedPopups {
        window: Win16WindowTarget,
        show: bool,
    },
    IsZoomed {
        window: Win16WindowTarget,
    },
    GetDlgCtrlId {
        window: Win16WindowTarget,
    },
    GetDesktopWindow,
    WindowFromDc {
        dc: crate::Win16HostDc,
    },
    GetCursorPos,
    SetCursorPos {
        x: i16,
        y: i16,
    },
    ClipCursor {
        rect: Option<Win16HostRect>,
    },
    GetClipCursor,
    GetWindowPlacement {
        window: Win16WindowTarget,
    },
    SetWindowPlacement {
        window: Win16WindowTarget,
        placement: Win16WindowPlacement,
    },
    GetLastActivePopup {
        window: Win16WindowTarget,
    },
    ClientToScreen {
        window: Win16WindowTarget,
        point: Win16HostPoint,
    },
    ScreenToClient {
        window: Win16WindowTarget,
        point: Win16HostPoint,
    },
    MapWindowPoints {
        from: Win16WindowTarget,
        to: Win16WindowTarget,
        points: Vec<Win16HostPoint>,
    },
    WindowFromPoint {
        point: Win16HostPoint,
    },
    /// Hit test immediate children at signed parent-client coordinates.
    /// Native USER owns Z order, filtering, and the parent-as-hit fallback.
    ChildWindowFromPoint {
        parent: Win16WindowTarget,
        point: Win16HostPoint,
    },
    ChildWindowFromPointEx {
        parent: Win16WindowTarget,
        point: Win16HostPoint,
        flags: u16,
    },
    /// Descendant query. Ownership is distinct from parentage.
    IsChild {
        parent: Win16WindowTarget,
        child: Win16WindowTarget,
    },
    MoveWindow {
        window: Win16WindowTarget,
        x: i16,
        y: i16,
        width: i16,
        height: i16,
        repaint: bool,
    },
    SetWindowPos {
        window: Win16WindowTarget,
        insert_after: Win16WindowInsertAfter,
        x: i16,
        y: i16,
        width: i16,
        height: i16,
        flags: u16,
    },
}

/// Results copied back from a host USER operation. A missing rectangle or
/// point means the native API reported failure and no guest structure is
/// written. `ClassName.bytes` includes the final NUL when `count` is positive.
#[derive(Clone, Debug)]
pub enum Win16WindowCallResult {
    WindowData(crate::Win16WindowDataResult),
    PropertySet(bool),
    PropertyValue(Option<u16>),
    PropertyEnumeration(i16),
    Boolean(bool),
    Rect(Option<Win16HostRect>),
    Point(Option<Win16HostPoint>),
    /// The entire mapped array, or no output on native failure. A successful
    /// result must contain exactly the submitted number of points.
    Points(Option<Vec<Win16HostPoint>>),
    Placement(Option<Win16WindowPlacement>),
    Window(Option<Win16HostWindow>),
    ClassName {
        count: i32,
        bytes: Vec<u8>,
        registered_class: Option<Win16HostClass>,
    },
    Integer(i32),
    Destroyed {
        succeeded: bool,
        /// Exact lifetime effects, independent of the native API BOOL.
        retirements: crate::Win16HostWindowRetirementBatch,
    },
}

/// Runtime-only continuation data for copying successful host outputs into
/// checked guest buffers. This is never included in a host operation.
#[derive(Debug)]
pub(crate) enum Win16WindowCallOutput {
    None,
    /// A scalar Boolean result that must not allocate handles or retire menus.
    Boolean,
    /// An integer WORD result; reject handle-bearing or Boolean completions.
    Integer,
    /// Generic rectangle output without a window-geometry observation.
    Rect(crate::win16_runtime::guest_ranges::GuestOutputRange),
    WindowRect {
        range: crate::win16_runtime::guest_ranges::GuestOutputRange,
        api: &'static str,
        guest_window: u16,
    },
    Point(crate::win16_runtime::guest_ranges::GuestOutputRange),
    /// ClientToScreen and ScreenToClient. A host coordinate outside the
    /// signed Win16 int is not written. Both calls are void in the
    /// Windows 3.1 Programmer's Reference, Volume 2.
    ConvertedPoint(crate::win16_runtime::guest_ranges::GuestOutputRange),
    Points {
        range: crate::win16_runtime::guest_ranges::GuestOutputRange,
        count: u16,
    },
    Placement(crate::win16_runtime::guest_ranges::GuestOutputRange),
    ClassName {
        range: crate::win16_runtime::guest_ranges::GuestOutputRange,
        capacity: u16,
    },
}

/// Runtime-only completion policy for an asynchronous native window call.
#[derive(Debug)]
pub(crate) struct Win16WindowCallContinuation {
    pub return_kind: win16_abi::Win16ReturnKind,
    pub output: Win16WindowCallOutput,
    /// Marks explicit DestroyWindow, including a null guest argument. Actual
    /// retirement is authorized only by the host's exact incarnation receipts.
    pub destroyed_guest_window: Option<u16>,
    /// GetCaretPos only. A coordinate outside signed 16-bit is not stored.
    pub caret_point: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Win16WindowEnumerationScope {
    Desktop,
    Children(Win16WindowTarget),
    TaskQueue(crate::Win16HostTaskQueue),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Win16WindowEnumerationQuery {
    Snapshot(Win16WindowEnumerationScope),
    IsCurrent(Win16HostWindow),
    /// Read the active immutable queue binding of an exact same-worker HWND.
    /// Foreign, retired, or cookie-mismatched tokens have no guest task queue.
    TaskQueue(Win16HostWindow),
}
#[derive(Clone, Debug)]
pub enum Win16WindowEnumerationReply {
    Snapshot {
        success: bool,
        windows: Vec<Win16HostWindow>,
    },
    IsCurrent(bool),
    TaskQueue(Option<crate::Win16HostTaskQueue>),
}
