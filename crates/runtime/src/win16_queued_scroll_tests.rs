//! Round-trip a queued scroll message through the USER service gates.
use super::super::{ImportBinding, test_support::tiny_ne_executable};
use crate::{
    Runtime, RuntimeError, RuntimeHost, Win16HostPoint, Win16HostQueuedDelivery,
    Win16HostQueuedMessage, Win16HostTaskQueue, Win16HostWindow, Win16HostWindowOperationId,
    Win16MessageParam, Win16MessageSource, Win16NativeWindowOperationProof,
    Win16NativeWindowOperationState, Win16WindowInputMessage, Win16WindowOperation,
    Win16WindowResult, Win16WindowSourceRetiredProof, Win16WindowStep,
};
use devices::{keyboard::KeyStroke, video::ConsoleSnapshot};
use dos_kernel::{
    DosDirectoryEntry, DosFileAccess, DosFileSharing, DosHost, DosHostError, DosHostFile,
    DosHostSearch, DosSeekOrigin,
};
use guest_core::{OwnerId, Selector};
use std::sync::Arc;
use win16_abi::{ExportLookupTarget, Msg16, Win16ExportStackCleanup, lookup_export};

struct QueueHost {
    request: Option<crate::Win16DdeRequestMatch>,
    acknowledge_notification: bool,
    data: Option<Vec<u8>>,
    fail_next_ack: bool,
    message: Win16HostQueuedMessage,
    removed: bool,
    retirement: Option<Arc<Win16WindowSourceRetiredProof>>,
    operations: u64,
    dispatched: Option<Win16HostQueuedMessage>,
}

super::super::test_support::reject_dos_host_calls!(QueueHost);

impl QueueHost {
    fn delivery(&self) -> Win16HostQueuedDelivery {
        let mut scalar = self.message;
        if let Win16MessageParam::DdeRequest { native_removed, .. }
        | Win16MessageParam::DdeUnadvise { native_removed, .. } = &mut scalar.l_param
        {
            *native_removed = self.removed;
            return Win16HostQueuedDelivery::message(scalar);
        }
        if let Win16MessageParam::DdePoke { receipt, .. } = self.message.l_param {
            return Win16HostQueuedDelivery::dde_poke(
                self.message,
                crate::Win16HostQueuedDdePoke {
                    receipt,
                    bytes: self.data.clone().unwrap_or_default(),
                    native_removed: self.removed,
                },
            );
        }
        if let Win16MessageParam::DdeData { receipt, .. } = self.message.l_param {
            return Win16HostQueuedDelivery::dde_data(
                self.message,
                crate::Win16HostQueuedDdeData {
                    receipt,
                    request: self.request,
                    bytes: self.data.clone(),
                    native_removed: self.removed,
                    acknowledge_notification: self.acknowledge_notification,
                },
            );
        }
        if let Win16MessageParam::DdeAdvise { receipt, .. } = self.message.l_param {
            return Win16HostQueuedDelivery::dde_advise(
                self.message,
                crate::Win16HostQueuedDdeAdvise {
                    receipt,
                    options: vec![0x01, 0x80, 1, 0, 0xa5, 0x5a],
                    native_removed: self.removed,
                },
            );
        }
        Win16HostQueuedDelivery::message(self.message)
    }
}

impl RuntimeHost for QueueHost {
    fn win16_initialize_user_queue(&mut self) -> Result<(), RuntimeError> {
        Ok(())
    }

    fn win16_bind_task_queue(
        &mut self,
        _: OwnerId,
        _: u16,
        _: u64,
    ) -> Result<Option<Win16HostTaskQueue>, RuntimeError> {
        Ok(Some(Win16HostTaskQueue(13)))
    }

    fn win16_window_begin(
        &mut self,
        operation: Win16WindowOperation,
    ) -> Result<Win16WindowStep, RuntimeError> {
        self.operations += 1;
        let proof = Arc::new(Win16WindowSourceRetiredProof {
            operation: Win16NativeWindowOperationProof {
                operation_id: Win16HostWindowOperationId(self.operations),
                kind: operation.native_operation_kind(),
            },
            worker_generation: 1,
            state: Win16NativeWindowOperationState::Returned,
        });
        let result = match operation {
            Win16WindowOperation::PostGuestNotification(notification) => {
                assert!(matches!(
                    notification.target,
                    crate::Win16GuestNotificationTarget::Task { .. }
                ));
                self.message = Win16HostQueuedMessage {
                    source: Win16MessageSource::GuestNotification,
                    window: None,
                    message: notification.message,
                    w_param: notification.w_param,
                    l_param: Win16MessageParam::GuestNotification {
                        provenance: crate::Win16GuestNotificationProvenance {
                            source: notification.source,
                            target: notification.target,
                        },
                        l_param: notification.l_param,
                    },
                    ..self.message
                };
                Win16WindowResult::NotificationPosted(true)
            }
            Win16WindowOperation::PeekMessage { filter, flags } => {
                assert!(matches!(flags, 0 | 1));
                assert_eq!(filter.task_queue, Some(Win16HostTaskQueue(13)));
                assert!(!self.removed);
                self.removed = flags == 1;
                Win16WindowResult::QueuedMessage(self.delivery())
            }
            Win16WindowOperation::GetMessage { filter } => {
                assert_eq!(filter.task_queue, Some(Win16HostTaskQueue(13)));
                assert!(!self.removed);
                self.removed = true;
                Win16WindowResult::QueuedMessage(self.delivery())
            }
            Win16WindowOperation::MessageCall(crate::Win16MessageCall::PostDdeUnadvise {
                window,
                sender,
                item,
                format,
            }) => {
                let Win16MessageParam::DdeUnadviseAck {
                    peer,
                    original_item,
                    transfer,
                    ..
                } = self.message.l_param
                else {
                    panic!("expected cancellation status")
                };
                assert_eq!(
                    (Some(sender), window, item, format),
                    (self.message.window, peer, original_item, 0xfff0)
                );
                Win16WindowResult::MessageCall(crate::Win16MessageCallResult::DdeUnadvisePosted(
                    Some(transfer),
                ))
            }
            Win16WindowOperation::MessageCall(crate::Win16MessageCall::PostDdeRequest {
                window,
                sender,
                item,
                format,
            }) => {
                let Win16MessageParam::DdeRequestAck {
                    peer,
                    original_item,
                    transfer,
                    ..
                } = self.message.l_param
                else {
                    panic!("expected request reply")
                };
                assert_eq!(
                    (Some(sender), window, item, format),
                    (self.message.window, peer, original_item, 1)
                );
                Win16WindowResult::MessageCall(crate::Win16MessageCallResult::DdeRequestPosted(
                    Some(transfer),
                ))
            }
            Win16WindowOperation::MessageCall(
                crate::Win16MessageCall::PostDdeRequestResponse {
                    window,
                    sender,
                    item,
                    bytes,
                    request,
                },
            ) => {
                let Win16MessageParam::DdeRequest {
                    peer,
                    receipt,
                    item: original_item,
                    ..
                } = self.message.l_param
                else {
                    panic!("expected request")
                };
                assert_eq!(
                    (Some(sender), window, item),
                    (self.message.window, peer, original_item)
                );
                assert_eq!(
                    (request.transfer, request.original_item),
                    (receipt, original_item)
                );
                assert_eq!(bytes, [0, 0x30, 1, 0, b'7', 0]);
                let posted = !std::mem::take(&mut self.fail_next_ack);
                Win16WindowResult::MessageCall(crate::Win16MessageCallResult::DdeDataPosted(
                    posted.then_some(crate::Win16ClassicDdeTransferId(99)),
                ))
            }
            Win16WindowOperation::MessageCall(crate::Win16MessageCall::PostDdePoke {
                window,
                sender,
                item,
                bytes,
            }) => {
                let Win16MessageParam::DdePokeAck {
                    peer,
                    original_item,
                    transfer,
                    ..
                } = self.message.l_param
                else {
                    panic!("expected POKE status")
                };
                assert_eq!(
                    (Some(sender), window, item),
                    (self.message.window, peer, original_item)
                );
                assert_eq!(&bytes[2..], &[1, 0, b'X', 0]);
                Win16WindowResult::MessageCall(crate::Win16MessageCallResult::DdePokePosted(Some(
                    transfer,
                )))
            }
            Win16WindowOperation::MessageCall(crate::Win16MessageCall::PostDdeData {
                window,
                sender,
                item,
                bytes,
            }) => {
                let ack = self.message.l_param.dde_item_ack().unwrap();
                assert_eq!(ack.kind, crate::Win16DdeItemAckKind::Data);
                assert_eq!(
                    (Some(sender), window, item),
                    (self.message.window, ack.peer, ack.item)
                );
                let result = if let Some(bytes) = bytes {
                    assert_eq!(&bytes[2..], &[1, 0, b'X', 0]);
                    crate::Win16MessageCallResult::DdeDataPosted(Some(ack.transfer))
                } else {
                    crate::Win16MessageCallResult::DdeWarmDataAckRequested(ack.transfer)
                };
                Win16WindowResult::MessageCall(result)
            }
            Win16WindowOperation::TranslateMessage { message } => {
                self.dispatched = Some(message);
                Win16WindowResult::Translated(false)
            }
            Win16WindowOperation::MessageCall(crate::Win16MessageCall::PostMessage {
                window,
                message,
                w_param,
                l_param,
                ..
            }) => {
                self.dispatched = Some(Win16HostQueuedMessage {
                    source: Win16MessageSource::GuestMessage,
                    window: Some(window),
                    message,
                    w_param,
                    l_param,
                    ..self.message
                });
                Win16WindowResult::MessageCall(crate::Win16MessageCallResult::Boolean(
                    message != crate::WM_DDE_ACK || !std::mem::take(&mut self.fail_next_ack),
                ))
            }
            Win16WindowOperation::DispatchMessage { message } => {
                assert!(self.removed);
                self.dispatched = Some(message);
                if matches!(
                    message.l_param,
                    Win16MessageParam::DdeRequest { .. }
                        | Win16MessageParam::DdeUnadvise { .. }
                        | Win16MessageParam::DdeAdvise { .. }
                        | Win16MessageParam::DdeData { .. }
                        | Win16MessageParam::DdePoke { .. }
                ) {
                    Win16WindowResult::DdeDispatched(
                        (!std::mem::take(&mut self.fail_next_ack)).then_some(0),
                    )
                } else {
                    Win16WindowResult::Dispatched(17)
                }
            }
            _ => panic!("unexpected queue host operation"),
        };
        self.retirement = Some(proof.clone());
        Ok(Win16WindowStep::Started {
            operation_id: proof.operation.operation_id,
            worker_generation: proof.worker_generation,
            kind: proof.operation.kind,
            step: Box::new(Win16WindowStep::SourceRetired {
                proof,
                result: Box::new(Win16WindowStep::Complete(result)),
            }),
        })
    }

    fn win16_window_source_retirement(
        &mut self,
        operation: Win16NativeWindowOperationProof,
        worker_generation: u64,
    ) -> Result<Option<Arc<Win16WindowSourceRetiredProof>>, RuntimeError> {
        let proof = self.retirement.as_ref().unwrap();
        assert_eq!(operation, proof.operation);
        assert_eq!(worker_generation, proof.worker_generation);
        Ok(Some(proof.clone()))
    }

    fn win16_window_source_retirement_consumed(
        &mut self,
        proof: &Win16WindowSourceRetiredProof,
    ) -> Result<(), RuntimeError> {
        assert_eq!(self.retirement.take().as_deref(), Some(proof));
        Ok(())
    }

    fn epoch_seconds(&self) -> i64 {
        0
    }
    fn read_bios_key(&mut self) -> Result<KeyStroke, RuntimeError> {
        panic!("unexpected host call")
    }
    fn render_text(&mut self, _: &ConsoleSnapshot) -> Result<(), RuntimeError> {
        panic!("unexpected host call")
    }
}
impl crate::RuntimeDdeHost for QueueHost {
    fn win16_dde_abort(&mut self) -> crate::Win16DdeAbortReceipt {
        panic!("unexpected host call")
    }
}
impl crate::RuntimeMciHost for QueueHost {}
impl crate::RuntimeMidiHost for QueueHost {}
impl crate::RuntimeNetbiosHost for QueueHost {}

// Each gate uses the same guest output buffer; fetch and dispatch use its actual bytes.
fn call(runtime: &mut Runtime, host: &mut QueueHost, name: &[u8], far: u32) -> u16 {
    let mut arguments = Vec::new();
    if name == b"PeekMessage" {
        arguments.extend_from_slice(&0u16.to_le_bytes());
    }
    if matches!(name, b"GetMessage" | b"PeekMessage") {
        arguments.extend_from_slice(&[0; 6]);
    }
    arguments.extend_from_slice(&far.to_le_bytes());
    call_with_args(runtime, host, name, &arguments)
}

// Win16 Pascal arguments are already in their on-stack order.
fn call_with_args(
    runtime: &mut Runtime,
    host: &mut impl RuntimeHost,
    name: &[u8],
    arguments: &[u8],
) -> u16 {
    try_call_with_args(runtime, host, name, arguments).unwrap()
}

fn try_call_with_args(
    runtime: &mut Runtime,
    host: &mut impl RuntimeHost,
    name: &[u8],
    arguments: &[u8],
) -> Result<u16, RuntimeError> {
    let caller_sp = enter_with_args(runtime, host, name, arguments)?;
    assert_eq!(runtime.cpu.regs.sp(), caller_sp);
    Ok(runtime.cpu.regs.ax())
}

fn enter_with_args(
    runtime: &mut Runtime,
    host: &mut impl RuntimeHost,
    name: &[u8],
    arguments: &[u8],
) -> Result<u16, RuntimeError> {
    let export = lookup_export(b"USER", ExportLookupTarget::Name(name)).unwrap();
    let Win16ExportStackCleanup::Fixed(cleanup) = export.stack_cleanup else {
        unreachable!()
    };
    let regs = &mut runtime.cpu.regs;
    let stack = regs.sp().checked_sub(cleanup.callee_pop_bytes + 4).unwrap();
    regs.set_sp(stack);
    let state = runtime.win16.as_mut().unwrap();
    let mut bytes = Vec::from(0x12u16.to_le_bytes());
    bytes.extend_from_slice(&regs.cs.to_le_bytes());
    bytes.extend_from_slice(arguments);
    assert_eq!(usize::from(cleanup.callee_pop_bytes) + 4, bytes.len());
    let pointer = state
        .selectors
        .pointer_from_raw(Selector(regs.ss), stack)
        .unwrap();
    state
        .selectors
        .write(&mut runtime.memory, pointer, &bytes)
        .unwrap();
    let slot = state.bindings.len();
    state.bindings.push(ImportBinding::Supported(export));
    regs.cs = state.gate_selector.0;
    regs.set_ip((slot * 2) as u16);
    assert_eq!(
        state.dispatch(
            &mut runtime.cpu,
            &mut runtime.memory,
            &mut runtime.dos,
            host,
            0
        )?,
        None
    );
    Ok(stack + bytes.len() as u16)
}

#[test]
fn queued_scroll_peek_get_and_dispatch_preserve_the_thumb_and_control_identity() {
    let control = Win16HostWindow(0x9876_0000_ffff);
    let receiver = Win16HostWindow(0x1234_0000_ffff);
    for (vertical, control, window) in [
        (false, Some(control), Some(receiver)),
        (true, None, Some(receiver)),
        (true, Some(control), None),
    ] {
        let mut runtime = Runtime::load(&tiny_ne_executable(), &[], b"SCROLL.NE").unwrap();
        let message = Win16WindowInputMessage::Scroll {
            vertical,
            request: 5,
            position: 0x8007,
            control,
        };
        let mut host = QueueHost {
            request: None,
            acknowledge_notification: false,
            data: None,
            fail_next_ack: false,
            message: Win16HostQueuedMessage {
                source: Win16MessageSource::NativeQueue,
                window,
                message: message.message_id(),
                w_param: 0,
                l_param: Win16MessageParam::WindowInput(message),
                time: 0x1234,
                point: Win16HostPoint { x: -7, y: 3 },
            },
            removed: false,
            retirement: None,
            operations: 0,
            dispatched: None,
        };
        let far = (u32::from(runtime.cpu.regs.ds) << 16) | 0x10;
        let mut peeked = None;
        for name in [b"PeekMessage".as_slice(), b"GetMessage"] {
            assert_eq!(call(&mut runtime, &mut host, name, far), 1);
            let state = runtime.win16.as_ref().unwrap();
            let mut buffer = [0; Msg16::SIZE];
            state
                .selectors
                .read(
                    &runtime.memory,
                    state.selectors.pointer_from_far(far).unwrap(),
                    &mut buffer,
                )
                .unwrap();
            let msg = Msg16::decode(&buffer);
            if let Some(previous) = peeked {
                assert_eq!(msg, previous);
            }
            peeked = Some(msg);
            assert_eq!(
                (msg.message, msg.w_param, msg.l_param as u16),
                (message.message_id(), 5, 0x8007)
            );
            assert_eq!((msg.time, msg.pt.x, msg.pt.y), (0x1234, -7, 3));
            let alias = (msg.l_param >> 16) as u16;
            assert_eq!(alias == 0, control.is_none());
            assert_eq!(state.window_handles.get(&alias).copied(), control);
            assert_eq!(msg.hwnd == 0, window.is_none());
            assert_eq!(state.window_handles.get(&msg.hwnd).copied(), window);
        }
        let result = call(&mut runtime, &mut host, b"DispatchMessage", far);
        if window.is_some() {
            assert_eq!(result, 17);
            let dispatched = host.dispatched.unwrap();
            assert_eq!(dispatched.source, Win16MessageSource::GuestMessage);
            assert_eq!(
                (dispatched.message, dispatched.window, dispatched.l_param),
                (
                    message.message_id(),
                    window,
                    Win16MessageParam::WindowInput(message)
                )
            );
        } else {
            assert_eq!(result, 0);
            assert!(host.dispatched.is_none());
        }
    }
}

#[test]
fn queued_scroll_requires_native_control_identity_or_guest_post_provenance() {
    use crate::{
        Win16GuestNotificationProvenance, Win16GuestNotificationSource,
        Win16GuestNotificationTarget,
    };

    let target = Win16GuestNotificationTarget::Task {
        owner: OwnerId(1),
        guest_htask: 0x80,
        task_selector_generation: 1,
        queue: Win16HostTaskQueue(13),
    };
    let source = Win16GuestNotificationSource {
        id: crate::WIN16_APP_MESSAGE_NOTIFICATION_SOURCE_ID,
        generation: 1,
        sequence: 1,
    };
    for message in [0x0114, 0x0115] {
        let guest_post = Win16HostQueuedMessage {
            source: Win16MessageSource::GuestNotification,
            window: None,
            message,
            w_param: 5,
            l_param: Win16MessageParam::GuestNotification {
                provenance: Win16GuestNotificationProvenance { target, source },
                l_param: 0xabcd_8001,
            },
            time: 0,
            point: Win16HostPoint { x: 0, y: 0 },
        };
        assert_eq!(
            guest_post
                .checked_queue_target(&Default::default())
                .unwrap(),
            Some(target)
        );
        for l_param in [
            guest_post.l_param,
            Win16MessageParam::GuestBits(0xabcd_8001),
            Win16MessageParam::Scalar(0xabcd_8001),
            Win16MessageParam::WindowInput(Win16WindowInputMessage::Scroll {
                vertical: message == 0x0114,
                request: 5,
                position: 0x8001,
                control: None,
            }),
        ] {
            let native = Win16HostQueuedMessage {
                source: Win16MessageSource::NativeQueue,
                l_param,
                ..guest_post
            };
            assert_eq!(
                native
                    .checked_queue_target(&Default::default())
                    .unwrap_err()
                    .kind(),
                crate::DiagnosticKind::InternalInvariant
            );
        }
    }
}

#[path = "win16_public_dde_terminate_tests.rs"]
mod terminate_tests;

#[path = "win16_public_dde_advise_post_tests.rs"]
mod advise_post_tests;

#[path = "win16_public_dde_advise_ack_tests.rs"]
mod advise_ack_tests;

#[path = "win16_public_dde_advise_receive_tests.rs"]
mod dde_advise_receive_tests;

#[path = "win16_public_dde_data_receive_tests.rs"]
mod dde_data_receive_tests;

#[path = "win16_public_dde_request_receive_tests.rs"]
mod dde_request_receive_tests;

#[test]
fn public_poke_post_app_message_preserves_same_task_bits_without_a_native_block() {
    let (mut runtime, mut host, far) = dde_request_receive_tests::setup();
    let state = runtime.win16.as_ref().unwrap();
    let task = state.current_task_handle().unwrap();
    let allocations = state.global_handles.len();
    let raw = 0xc001_ffffu32;
    let mut args = Vec::from(raw.to_le_bytes());
    args.extend_from_slice(&0x1555u16.to_le_bytes());
    args.extend_from_slice(&crate::WM_DDE_POKE.to_le_bytes());
    args.extend_from_slice(&task.to_le_bytes());
    assert_eq!(
        call_with_args(&mut runtime, &mut host, b"PostAppMessage", &args),
        1
    );
    let peek = dde_data_receive_tests::read(&mut runtime, &mut host, far, false);
    assert_eq!(
        (peek.hwnd, peek.message, peek.w_param, peek.l_param),
        (0, crate::WM_DDE_POKE, 0x1555, raw)
    );
    assert_eq!(
        dde_data_receive_tests::read(&mut runtime, &mut host, far, true),
        peek
    );
    assert_eq!(
        runtime.win16.as_ref().unwrap().global_handles.len(),
        allocations
    );

    let native = Win16HostQueuedMessage {
        source: Win16MessageSource::NativeQueue,
        l_param: Win16MessageParam::Scalar(raw),
        ..host.message
    };
    assert!(native.checked_queue_target(&Default::default()).is_err());
}

#[path = "win16_public_dde_unadvise_receive_tests.rs"]
mod dde_unadvise_receive_tests;
