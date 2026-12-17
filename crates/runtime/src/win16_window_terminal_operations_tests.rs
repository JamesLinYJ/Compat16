//! Cancellation of an in-progress CreateWindow with a nested rejected begin.

use crate::invocation::{GuestMessage, Win16Call};

use super::{WindowOperationLifecycle, WindowTerminalRetirementStep as Step};
use crate::win16_runtime::{
    execute::Win16TaskExecutionEnded,
    test_support::{reject_dos_host_calls, tiny_ne_executable},
    windows::{WindowCallbackContinuation, WindowCreateRequest},
};
use crate::*;
use Win16NativeWindowOperationKind as OperationKind;
use Win16NativeWindowOperationState as OperationState;
use Win16WindowTerminalSourceTop as Source;
use devices::{keyboard::KeyStroke, video::ConsoleSnapshot};
use dos_kernel::{
    DosDirectoryEntry, DosFileAccess, DosFileSharing, DosHost, DosHostError, DosHostFile,
    DosHostSearch, DosSeekOrigin,
};
use win16_abi::{
    Win16ApiRequest, Win16ClassName, Win16ReturnKind, Win16UserMdiRequest, Win16UserRequest,
    WndClass16,
};

const GENERATION: u64 = 7;
const WINDOW: Win16HostWindow = Win16HostWindow(42);
const CLASS: Win16HostClass = Win16HostClass(17);
const CREATE: Win16NativeWindowOperationProof = Win16NativeWindowOperationProof {
    operation_id: Win16HostWindowOperationId(3),
    kind: OperationKind::Create,
};
const WM_NCCREATE: u16 = 0x0081;
const CALLBACK: Win16NativeCallbackCancellation = Win16NativeCallbackCancellation {
    callback: Win16HostCallback(9),
    operation_id: CREATE.operation_id,
    source: Win16NativeCallbackSource::WindowMessage {
        window: WINDOW,
        class: Some(CLASS),
        message: WM_NCCREATE as u32,
    },
};
const CREATE_SOURCE: Source = Source::User {
    operation: CREATE.operation_id,
    kind: CREATE.kind,
    state: OperationState::Active,
    worker_generation: GENERATION,
};

#[derive(Default)]
struct Host {
    top: Option<Source>,
    ack: Option<Win16WindowTerminalAck>,
}

reject_dos_host_calls!(Host);
impl RuntimeDdeHost for Host {
    fn win16_dde_abort(&mut self) -> Win16DdeAbortReceipt {
        panic!("unexpected DDE abort")
    }
}
impl RuntimeMciHost for Host {}
impl RuntimeMidiHost for Host {}
impl RuntimeNetbiosHost for Host {}

impl RuntimeHost for Host {
    fn epoch_seconds(&self) -> i64 {
        panic!("unexpected host call")
    }
    fn read_bios_key(&mut self) -> Result<KeyStroke, RuntimeError> {
        panic!("unexpected host call")
    }
    fn render_text(&mut self, _: &ConsoleSnapshot) -> Result<(), RuntimeError> {
        panic!("unexpected host call")
    }
    fn win16_ansi_lower_string(&mut self, name: &[u8]) -> Result<Vec<u8>, RuntimeError> {
        Ok(name.to_ascii_lowercase())
    }
    fn win16_register_window_class(
        &mut self,
        _: Win16HostClassSpec,
    ) -> Result<Option<Win16RegisteredClass>, RuntimeError> {
        Ok(Some(Win16RegisteredClass {
            class: CLASS,
            atom: 0xc001,
        }))
    }
    fn win16_window_begin(
        &mut self,
        operation: Win16WindowOperation,
    ) -> Result<Win16WindowStep, RuntimeError> {
        match operation {
            Win16WindowOperation::Create { creation, data } => {
                assert!(self.top.replace(CREATE_SOURCE).is_none());
                Ok(Win16WindowStep::Started {
                    operation_id: CREATE.operation_id,
                    worker_generation: GENERATION,
                    kind: CREATE.kind,
                    step: Box::new(Win16WindowStep::Callback {
                        operation_id: CREATE.operation_id,
                        callback: CALLBACK.callback,
                        creation: Some(creation),
                        creation_data: None,
                        window: WINDOW,
                        class: CLASS,
                        message: Win16HostMessage::Creation {
                            non_client: true,
                            data,
                        },
                        source: CALLBACK.source,
                    }),
                })
            }
            Win16WindowOperation::DefFrameProc {
                frame: WINDOW,
                callback,
                message:
                    Win16HostMessage::Creation {
                        non_client: true, ..
                    },
                ..
            } => {
                assert_eq!(callback, Some(CALLBACK.callback));
                Err(RuntimeError::new(
                    DiagnosticKind::CompatibilityGap,
                    "rejected DefFrameProc",
                ))
            }
            _ => panic!("unexpected nested operation"),
        }
    }
    fn win16_window_abort(&mut self) -> Result<Win16WindowAbortReceipt, RuntimeError> {
        Ok(Win16WindowAbortReceipt {
            worker_generation: GENERATION,
            request_id: 11,
            active_operations: vec![CREATE],
            cancelled_callbacks: vec![CALLBACK],
            cancelled_modals: Vec::new(),
            active_operation_stack_empty: true,
            callback_stack_empty: true,
            modal_scope_stack_empty: true,
            resources: Win16NativeWindowResourceSnapshot {
                windows: vec![WINDOW],
                menus: Vec::new(),
                classes: vec![CLASS],
            },
            resource_retirement: Win16NativeResourceRetirement::Deferred,
        })
    }
    fn win16_window_terminal_source_top(
        &mut self,
        _: &Win16WindowAbortReceipt,
    ) -> Result<Option<Source>, RuntimeError> {
        Ok(self.top)
    }
    fn win16_window_terminal_acknowledged(
        &mut self,
        _: &Win16WindowAbortReceipt,
        ack: &Win16WindowTerminalAck,
    ) -> Result<bool, RuntimeError> {
        assert_eq!(self.top, Some(CREATE_SOURCE));
        assert_eq!(ack.operation, CREATE);
        Ok(false)
    }
    fn win16_window_terminal_ack(
        &mut self,
        ack: Win16WindowTerminalAck,
    ) -> Result<(), RuntimeError> {
        assert_eq!(self.top.take(), Some(CREATE_SOURCE));
        assert!(self.ack.replace(ack).is_none());
        Ok(())
    }
    fn win16_destroy_window(&mut self, window: Win16HostWindow) -> Result<bool, RuntimeError> {
        assert!(self.ack.is_some());
        assert_eq!(window, WINDOW);
        Ok(true)
    }
}

fn enter_call(runtime: &mut Runtime) -> (u16, u16, u32) {
    let state = runtime.win16.as_mut().unwrap();
    let owner = state
        .capture_legacy_cpu_call_frame(&runtime.cpu, &mut runtime.dos, &mut runtime.memory)
        .unwrap();
    assert!(state.active_dispatch_call_owner.replace(owner).is_none());
    state.window_dispatch_context = Some(runtime.cpu.capture_context());
    (
        runtime.cpu.regs.cs,
        0x12,
        u32::from(runtime.cpu.regs.sp()) + 4,
    )
}

fn rejected_nested_begin(forwarded: bool) -> (Runtime, Host) {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], br"C:\NESTED.NE").unwrap();
    let mut host = Host::default();
    let return_to = enter_call(&mut runtime);
    let state = runtime.win16.as_mut().unwrap();
    let instance = state.modules.records[&state.modules.main].instance;
    let procedure = (u32::from(runtime.cpu.regs.cs) << 16) | 0x20;
    let atom = state
        .register_class(
            WndClass16 {
                lpfn_wnd_proc: procedure,
                h_instance: instance,
                ..Default::default()
            },
            Win16ClassName::Name(b"Nested".to_vec()),
            None,
            &runtime.memory,
            &mut host,
        )
        .unwrap();
    state
        .begin_create_window(
            &mut runtime.cpu.regs,
            &mut runtime.memory,
            &mut host,
            WindowCreateRequest {
                class_name: Win16ClassName::Atom(atom),
                window_name: None,
                ex_style: 0,
                style: 0,
                x: 0,
                y: 0,
                width: 64,
                height: 64,
                parent: 0,
                menu: 0,
                instance,
                parameter: 0,
            },
            return_to,
        )
        .unwrap();
    let callback = state.window_callbacks.last().unwrap();
    let WindowCallbackContinuation::Host { window, .. } = callback.continuation else {
        panic!("expected a native creation callback");
    };
    assert_eq!(callback.payload.message, WM_NCCREATE);
    let l_param = callback.payload.l_param;
    if forwarded {
        let return_to = enter_call(&mut runtime);
        runtime
            .win16
            .as_mut()
            .unwrap()
            .begin_call_window_proc(
                Win16Call {
                    registers: &mut runtime.cpu.regs,
                    memory: &mut runtime.memory,
                    host: &mut host,
                },
                procedure,
                window,
                GuestMessage {
                    message: WM_NCCREATE,
                    w_param: 0,
                    l_param,
                },
                return_to,
            )
            .unwrap();
    }
    let return_to = enter_call(&mut runtime);
    let state = runtime.win16.as_mut().unwrap();
    let error = state
        .begin_window_api(
            &mut runtime.cpu.regs,
            &mut runtime.memory,
            &mut host,
            Win16ApiRequest::User(Win16UserRequest::Mdi(Win16UserMdiRequest::DefFrameProc {
                frame: window,
                mdi_client: 0,
                message: WM_NCCREATE,
                w_param: 0,
                l_param,
            })),
            return_to,
            Win16ReturnKind::Dword,
        )
        .unwrap_err();
    assert_eq!(error.kind(), DiagnosticKind::CompatibilityGap);
    state.window_dispatch_context = None;
    assert_eq!(
        state.window_operations.last().unwrap().lifecycle,
        WindowOperationLifecycle::NeverStarted
    );
    state.quiesce_window_callback_owner(&mut host).unwrap();
    for _ in 0..state.window_callbacks.len() {
        state
            .cancel_window_callback_for_teardown(&Win16TaskExecutionEnded::for_test())
            .unwrap();
    }
    assert!(state.window_callbacks.is_empty());
    (runtime, host)
}

fn retire(runtime: &mut Runtime, host: &mut Host) -> Result<Step, RuntimeError> {
    runtime
        .win16
        .as_mut()
        .unwrap()
        .retire_window_operations_for_teardown(
            &Win16TaskExecutionEnded::for_test(),
            &mut runtime.cpu,
            &mut runtime.dos,
            &mut runtime.memory,
            host,
        )
}

#[test]
fn nested_rejected_begin_retires_local_frames_before_create_ack() {
    for forwarded in [false, true] {
        let (mut runtime, mut host) = rejected_nested_begin(forwarded);
        for remaining in (1..=1 + usize::from(forwarded)).rev() {
            assert_eq!(
                retire(&mut runtime, &mut host).unwrap(),
                Step::WindowFrameRetired
            );
            let state = runtime.win16.as_ref().unwrap();
            assert_eq!(state.window_operations.len(), remaining);
            assert_eq!(state.legacy_cpu_frames.len(), remaining);
            assert_eq!(host.top, Some(CREATE_SOURCE));
            assert!(host.ack.is_none());
        }
        assert_eq!(
            retire(&mut runtime, &mut host).unwrap(),
            Step::WindowFrameRetired
        );
        assert_eq!(
            host.ack,
            Some(Win16WindowTerminalAck {
                worker_generation: GENERATION,
                operation: CREATE,
                state: OperationState::Active,
                callbacks: vec![CALLBACK],
                modals: Vec::new(),
            })
        );
        assert_eq!(
            retire(&mut runtime, &mut host).unwrap(),
            Step::AllRuntimeFramesRetired
        );
        let state = runtime.win16.as_mut().unwrap();
        assert!(state.legacy_cpu_frames.is_empty());
        state.close_windows(&mut host).unwrap();
        assert!(state.window_handles.is_empty());
    }
}

#[test]
fn nested_rejected_begin_preserves_unrelated_sources_and_cpu_owners() {
    let (mut runtime, mut host) = rejected_nested_begin(false);
    let changed = |operation, kind, state, worker_generation| Source::User {
        operation,
        kind,
        state,
        worker_generation,
    };
    for source in [
        changed(
            Win16HostWindowOperationId(4),
            CREATE.kind,
            OperationState::Active,
            GENERATION,
        ),
        changed(
            CREATE.operation_id,
            OperationKind::Menu,
            OperationState::Active,
            GENERATION,
        ),
        changed(
            CREATE.operation_id,
            CREATE.kind,
            OperationState::Returned,
            GENERATION,
        ),
        changed(
            CREATE.operation_id,
            CREATE.kind,
            OperationState::Active,
            GENERATION + 1,
        ),
        changed(
            CREATE.operation_id,
            OperationKind::PostGuestNotification,
            OperationState::Active,
            GENERATION,
        ),
        Source::Dde {
            operation: Win16HostDdeOperation(CREATE.operation_id.0),
        },
    ] {
        host.top = Some(source);
        assert_eq!(
            retire(&mut runtime, &mut host).unwrap(),
            Step::BlockedBySource(source)
        );
        assert_eq!(runtime.win16.as_ref().unwrap().window_operations.len(), 2);
        assert_eq!(runtime.win16.as_ref().unwrap().legacy_cpu_frames.len(), 2);
        assert_eq!(host.top, Some(source));
        assert!(host.ack.is_none());
    }
}

#[test]
fn nested_rejected_begin_requires_complete_ancestor_callback_proof() {
    let (mut runtime, mut host) = rejected_nested_begin(false);
    let state = runtime.win16.as_mut().unwrap();
    state.window_operations[0].terminal_retired_callbacks[0].guest_payload_cleaned = false;
    assert_eq!(
        retire(&mut runtime, &mut host).unwrap_err().kind(),
        DiagnosticKind::HostFailure
    );
    assert_eq!(runtime.win16.as_ref().unwrap().window_operations.len(), 2);
    assert_eq!(runtime.win16.as_ref().unwrap().legacy_cpu_frames.len(), 2);
    assert_eq!(host.top, Some(CREATE_SOURCE));
    assert!(host.ack.is_none());
}
