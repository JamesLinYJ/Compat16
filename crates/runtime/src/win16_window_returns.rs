//! Result continuations for suspended native window and service calls.

use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::win16_runtime) enum DdeDispatchKind {
    Request,
    Unadvise,
    Advise,
    Data,
    Poke,
}

pub(in crate::win16_runtime) enum WindowReturn {
    DdeDispatch {
        kind: DdeDispatchKind,
        receipt: crate::Win16ClassicDdeTransferId,
    },
    Dde(Box<super::super::runtime_dde::Win16DdeContinuation>),
    UpdateRegion(super::super::user_services_update_region::Win16UpdateContinuation),
    ScrollBar(super::super::scroll_bar::Win16ScrollBarContinuation),
    UserCursorAccelerator(
        super::super::user_cursor_accelerator::Win16UserCursorAcceleratorContinuation,
    ),
    Create {
        creation: Win16CreationId,
        request: WindowCreateRequest,
        procedure: WindowProcedure,
        window: Option<u16>,
        parent_was_updated: bool,
    },
    Message {
        output: MessageOutput,
    },
    DialogItemMessage {
        dialog: u16,
        native_dialog: Win16HostWindow,
        message: u16,
        w_param: u16,
        l_param: u32,
    },
    Icon {
        window: u16,
        message: u16,
    },
    SetWindowText,
    GetWindowText {
        output: win16_abi::Win16OutputBuffer,
        output_range: super::super::guest_ranges::GuestOutputRange,
    },
    GetWindowTextLength,
    Show,
    Menu(MenuCall),
    WindowCall(Win16WindowCallContinuation),
    WindowData(super::super::window_data::Win16WindowDataContinuation),
    WindowProperties(super::super::window_properties::WindowPropertyReturn),
    QueryProcedure {
        window: u16,
        native_window: Win16HostWindow,
    },
    PrepareNativeSubclass {
        window: u16,
        native_window: Win16HostWindow,
        replacement: u32,
        instance: Option<u16>,
    },
    NativeSubclass(super::super::window_subclass::NativeSubclassChange),
    MessageCall(crate::win16_host_message_calls::Win16MessageCallContinuation),
    UserMessageBox,
    EnumMetafile {
        dc: u16,
        host_dc: crate::Win16HostDc,
        procedure: u32,
        parameter: u32,
    },
    GrayString {
        procedure: u32,
        data: u32,
        count: i16,
    },
    UserFamily(Win16UserFamilyContinuation),
    CommonControls(super::super::commctrl::Win16CommonControlsContinuation),
    CommonDialog(Box<super::super::commdlg::Win16CommonDialogContinuation>),
    KernelDiagnostics(super::super::kernel_diagnostics::Win16KernelDiagnosticContinuation),
    ShellExecution(super::super::compat_shell_execution::Win16ShellExecutionContinuation),
    Paint {
        guest_dc_reserved: u16,
        output: super::super::guest_ranges::GuestOutputRange,
        native_window: Win16HostWindow,
    },
    AcquireWindowDc {
        guest_dc_reserved: u16,
        native_window: Win16HostWindow,
        consumed_region: Option<crate::Win16HostGdiObject>,
    },
    EndPaint {
        guest_dc: u16,
        native_dc: Win16HostDc,
    },
    ReleaseWindowDc {
        guest_dc: u16,
        native_dc: Win16HostDc,
    },
    CleanupPaint {
        guest_dc_reserved: u16,
        native_dc: Win16HostDc,
        native_window: Win16HostWindow,
        paint_info: crate::Win16HostPaintInfo,
        original_error: std::sync::Arc<RuntimeError>,
    },
    CleanupWindowDc {
        guest_dc_reserved: u16,
        native_dc: Win16HostDc,
        native_window: Win16HostWindow,
        original_error: std::sync::Arc<RuntimeError>,
    },
    GetMessage {
        queue: crate::Win16HostTaskQueue,
        output: super::super::guest_ranges::GuestOutputRange,
    },
    PeekMessage {
        queue: crate::Win16HostTaskQueue,
        remove: bool,
        output: super::super::guest_ranges::GuestOutputRange,
    },
    TranslateMessage,
    DispatchMessage {
        mdi_output: Option<super::super::messages_mdi::MdiOutputPlan>,
    },
    GuestDispatch,
    GuestNotificationPost,
    PostQuitMessage,
    GuestTimerDispatch,
    GuestProcedureCall {
        return_kind: Win16ReturnKind,
    },
}
