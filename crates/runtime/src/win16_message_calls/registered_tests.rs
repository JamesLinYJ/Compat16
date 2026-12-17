//! Exercise USER.118, USER.SendMessage and USER.PostMessage through their Pascal gates.
use crate::win16_runtime::{
    ImportBinding,
    test_support::{reject_dos_host_calls, tiny_ne_executable},
};
use crate::{
    Runtime, RuntimeError, RuntimeHost, Win16HostWindow, Win16HostWindowOperationId,
    Win16MessageCall, Win16MessageCallResult, Win16NativeWindowOperationProof,
    Win16NativeWindowOperationState, Win16RegisteredMessageTarget, Win16WindowOperation,
    Win16WindowResult, Win16WindowSourceRetiredProof, Win16WindowStep,
};
use devices::{keyboard::KeyStroke, video::ConsoleSnapshot};
use dos_kernel::{
    DosDirectoryEntry, DosFileAccess, DosFileSharing, DosHost, DosHostError, DosHostFile,
    DosHostSearch, DosSeekOrigin,
};
use guest_core::Selector;
use std::sync::Arc;
use win16_abi::{ExportLookupTarget, Win16ExportStackCleanup, lookup_export};

#[derive(Default)]
struct RegistrationHost {
    reply: u16,
    registrations: Vec<Vec<u8>>,
    deliveries: Vec<(Win16RegisteredMessageTarget, bool, u16)>,
    retirement: Option<Arc<Win16WindowSourceRetiredProof>>,
    posted: Option<crate::Win16HostQueuedMessage>,
    dispatched: Vec<crate::Win16HostQueuedMessage>,
    operations: u64,
}

reject_dos_host_calls!(RegistrationHost);
impl crate::RuntimeDdeHost for RegistrationHost {
    fn win16_dde_abort(&mut self) -> crate::Win16DdeAbortReceipt {
        panic!("unexpected DDE call")
    }
}
impl crate::RuntimeMciHost for RegistrationHost {}
impl crate::RuntimeMidiHost for RegistrationHost {}
impl crate::RuntimeNetbiosHost for RegistrationHost {}

impl RuntimeHost for RegistrationHost {
    fn epoch_seconds(&self) -> i64 {
        0
    }
    fn read_bios_key(&mut self) -> Result<KeyStroke, RuntimeError> {
        panic!("unexpected input")
    }
    fn render_text(&mut self, _: &ConsoleSnapshot) -> Result<(), RuntimeError> {
        panic!("unexpected output")
    }

    fn win16_register_window_message(&mut self, name: Option<&[u8]>) -> Result<u16, RuntimeError> {
        self.registrations.push(name.unwrap().to_vec());
        Ok(self.reply)
    }

    fn win16_initialize_user_queue(&mut self) -> Result<(), RuntimeError> {
        Ok(())
    }
    fn win16_bind_task_queue(
        &mut self,
        _: guest_core::OwnerId,
        _: u16,
        _: u64,
    ) -> Result<Option<crate::Win16HostTaskQueue>, RuntimeError> {
        Ok(Some(crate::Win16HostTaskQueue(12)))
    }

    fn win16_window_begin(
        &mut self,
        operation: Win16WindowOperation,
    ) -> Result<Win16WindowStep, RuntimeError> {
        let kind = operation.native_operation_kind();
        let result = match operation {
            Win16WindowOperation::MessageCall(Win16MessageCall::RegisteredMessage {
                target,
                post,
                message,
            }) => {
                self.deliveries.push((target, post, message.get()));
                if let (true, Win16RegisteredMessageTarget::Window(window)) = (post, target) {
                    self.posted = Some(crate::Win16HostQueuedMessage {
                        source: crate::Win16MessageSource::NativeQueue,
                        window: Some(window),
                        message: message.get(),
                        w_param: 0,
                        l_param: crate::Win16MessageParam::Scalar(0),
                        time: 100,
                        point: crate::Win16HostPoint { x: -5, y: 9 },
                    });
                }
                Win16WindowResult::MessageCall(if post {
                    Win16MessageCallResult::Boolean(true)
                } else {
                    Win16MessageCallResult::Long(0x1234_5678)
                })
            }
            Win16WindowOperation::PeekMessage { flags: 0, .. } => Win16WindowResult::QueuedMessage(
                crate::Win16HostQueuedDelivery::message(self.posted.unwrap()),
            ),
            Win16WindowOperation::GetMessage { .. } => Win16WindowResult::QueuedMessage(
                crate::Win16HostQueuedDelivery::message(self.posted.take().unwrap()),
            ),
            Win16WindowOperation::DispatchMessage { message } => {
                self.dispatched.push(message);
                Win16WindowResult::Dispatched(0x1234_5678)
            }
            other => panic!("unexpected delivery {other:?}"),
        };
        self.operations += 1;
        let operation_id = Win16HostWindowOperationId(self.operations);
        let proof = Arc::new(Win16WindowSourceRetiredProof {
            operation: Win16NativeWindowOperationProof { operation_id, kind },
            worker_generation: 1,
            state: Win16NativeWindowOperationState::Returned,
        });
        assert!(self.retirement.replace(proof.clone()).is_none());
        Ok(Win16WindowStep::Started {
            operation_id,
            worker_generation: 1,
            kind,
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
        assert_eq!(
            (proof.operation, proof.worker_generation),
            (operation, worker_generation)
        );
        Ok(Some(proof.clone()))
    }
    fn win16_window_source_retirement_consumed(
        &mut self,
        proof: &Win16WindowSourceRetiredProof,
    ) -> Result<(), RuntimeError> {
        assert_eq!(self.retirement.take().as_deref(), Some(proof));
        Ok(())
    }
}

fn fixture() -> Runtime {
    Runtime::load(&tiny_ne_executable(), &[], b"REGISTER.NE").unwrap()
}

fn gate(
    runtime: &mut Runtime,
    host: &mut RegistrationHost,
    name: &[u8],
    arguments: &[u16],
) -> (u16, u16) {
    let export = lookup_export(b"USER", ExportLookupTarget::Name(name)).unwrap();
    let Win16ExportStackCleanup::Fixed(cleanup) = export.stack_cleanup else {
        panic!("expected Pascal gate")
    };
    assert_eq!(arguments.len() * 2, usize::from(cleanup.callee_pop_bytes));
    let state = runtime.win16.as_mut().unwrap();
    let regs = &mut runtime.cpu.regs;
    let original_sp = regs.sp();
    let sp = original_sp - cleanup.callee_pop_bytes - 4;
    let frame: Vec<u8> = [0x12, regs.cs]
        .into_iter()
        .chain(arguments.iter().copied())
        .flat_map(u16::to_le_bytes)
        .collect();
    let pointer = state
        .selectors
        .pointer_from_raw(Selector(regs.ss), sp)
        .unwrap();
    state
        .selectors
        .write(&mut runtime.memory, pointer, &frame)
        .unwrap();
    let slot = state.bindings.len();
    state.bindings.push(ImportBinding::Supported(export));
    regs.set_sp(sp);
    regs.set_dx(0xca7e);
    regs.cs = state.gate_selector.0;
    regs.set_ip((slot * 2) as u16);
    assert_eq!(
        state
            .dispatch(
                &mut runtime.cpu,
                &mut runtime.memory,
                &mut runtime.dos,
                host,
                0
            )
            .unwrap(),
        None
    );
    assert_eq!(runtime.cpu.regs.sp(), original_sp);
    assert!(host.retirement.is_none());
    (runtime.cpu.regs.dx(), runtime.cpu.regs.ax())
}

fn register(runtime: &mut Runtime, host: &mut RegistrationHost) -> u16 {
    let state = runtime.win16.as_ref().unwrap();
    let name = state
        .selectors
        .pointer_from_raw(Selector(runtime.cpu.regs.ds), 0x10)
        .unwrap();
    state
        .selectors
        .write(&mut runtime.memory, name, b"Compat16.Test\0")
        .unwrap();
    let (dx, ax) = gate(
        runtime,
        host,
        b"RegisterWindowMessage",
        &[0x10, name.selector().raw().0],
    );
    assert_eq!(dx, 0xca7e);
    ax
}

#[test]
fn registered_messages_require_a_successful_host_number_in_this_runtime() {
    let mut first = fixture();
    let mut second = fixture();
    let mut host = RegistrationHost::default();
    assert_eq!(
        gate(&mut first, &mut host, b"RegisterWindowMessage", &[0, 0]).1,
        0
    );
    assert!(host.registrations.is_empty());
    for value in [0, 0xbfff, 0xc000, 0xc000, 0] {
        host.reply = value;
        assert_eq!(
            register(&mut first, &mut host),
            if value >= 0xc000 { value } else { 0 }
        );
    }
    assert_eq!(
        first
            .win16
            .as_ref()
            .unwrap()
            .registered_window_messages
            .len(),
        1
    );
    for (runtime, expected) in [(&mut second, 0), (&mut first, 1)] {
        assert_eq!(
            gate(
                runtime,
                &mut host,
                b"PostMessage",
                &[0, 0, 0, 0xc000, 0xffff]
            )
            .1,
            expected
        );
    }
    host.reply = 0xc000;
    assert_eq!(register(&mut second, &mut host), 0xc000);
    assert_eq!(
        gate(
            &mut second,
            &mut host,
            b"PostMessage",
            &[0, 0, 0, 0xc000, 0xffff]
        )
        .1,
        1
    );
    assert_eq!(host.deliveries.len(), 2);
    assert_eq!(host.registrations, vec![b"Compat16.Test".to_vec(); 6]);
}

#[test]
fn registered_messages_deliver_only_zero_words_to_windows_and_broadcast() {
    let mut runtime = fixture();
    let native = Win16HostWindow(0x1_03ff_ffff);
    let target = runtime
        .win16
        .as_mut()
        .unwrap()
        .allocate_window_handle(native)
        .unwrap();
    let mut host = RegistrationHost {
        reply: 0xffff,
        ..RegistrationHost::default()
    };
    assert_eq!(register(&mut runtime, &mut host), 0xffff);
    for (api, post, expected) in [
        (b"SendMessage".as_slice(), false, (0x1234, 0x5678)),
        (b"PostMessage".as_slice(), true, (0xca7e, 1)),
    ] {
        for (hwnd, destination) in [
            (target, Win16RegisteredMessageTarget::Window(native)),
            (0xffff, Win16RegisteredMessageTarget::Broadcast),
        ] {
            assert_eq!(
                gate(&mut runtime, &mut host, api, &[0, 0, 0, 0xffff, hwnd]),
                expected
            );
            assert_eq!(host.deliveries.last(), Some(&(destination, post, 0xffff)));
        }
        let count = host.deliveries.len();
        for words in [
            [0, 0, 0, 0xfffe, 0xffff], // unknown high ID
            [1, 0, 0, 0xffff, 0xffff], // low word of LPARAM
            [0, 1, 0, 0xffff, 0xffff], // high word of LPARAM
            [0, 0, 1, 0xffff, 0xffff], // WPARAM
            [0, 0, 0, 0xffff, 0xfffe], // unknown ordinary target
            [0, 0, 0, 0xffff, 0],      // null target
        ] {
            let result = gate(&mut runtime, &mut host, api, &words);
            assert_eq!(result, (if post { 0xca7e } else { 0 }, 0));
        }
        assert_eq!(host.deliveries.len(), count);
    }
}

#[test]
fn registered_messages_exhaust_the_word_range_without_admitting_unknown_receipts() {
    let mut runtime = fixture();
    let state = runtime.win16.as_mut().unwrap();
    let mut host = RegistrationHost {
        reply: 0xc0a5,
        ..RegistrationHost::default()
    };
    assert_eq!(
        state
            .register_window_message(Some(b"OnlyOne"), &mut host)
            .unwrap(),
        0xc0a5
    );
    for number in u16::MIN..=u16::MAX {
        assert_eq!(
            crate::Win16RegisteredMessageId::from_result(number).map(|id| id.get()),
            (number >= 0xc000).then_some(number)
        );
        assert_eq!(
            state
                .registered_message_call(0xffff, number, 0, 0, true)
                .is_some(),
            number == 0xc0a5
        );
    }
}

#[test]
fn registered_messages_leave_common_dialog_and_drag_list_notifications_on_their_dedicated_routes() {
    let mut runtime = fixture();
    let state = runtime.win16.as_mut().unwrap();
    let mut host = RegistrationHost {
        reply: 0xc0e1,
        ..RegistrationHost::default()
    };
    for name in [
        b"COMMDLG_FINDREPLACE".as_slice(),
        b"commdlg_help",
        b"commctrl_DragListMsg",
    ] {
        assert_eq!(
            state
                .register_window_message(Some(name), &mut host)
                .unwrap(),
            host.reply
        );
        for post in [false, true] {
            assert!(
                state
                    .registered_message_call(0xffff, host.reply, 0, 0, post)
                    .is_none()
            );
        }
        host.reply += 1;
    }
    assert_eq!(
        state
            .register_window_message(Some(b"commdlg_MyExtension"), &mut host)
            .unwrap(),
        host.reply
    );
    assert!(
        state
            .registered_message_call(0xffff, host.reply, 0, 0, false)
            .is_some()
    );
}

#[test]
fn registered_messages_keep_nonzero_private_words_on_the_existing_guest_window_path() {
    use crate::win16_runtime::message_calls::{SendMessagePreparation, prepare_send_message};
    use crate::win16_runtime::windows::WindowProcedure;
    use crate::{Win16HostClass, Win16MessageParam};

    let mut runtime = fixture();
    let state = runtime.win16.as_mut().unwrap();
    let native = Win16HostWindow(0x1234_5678);
    let hwnd = state.allocate_window_handle(native).unwrap();
    let class = Win16HostClass(11);
    state.window_procedures.insert(
        hwnd,
        WindowProcedure {
            class,
            address: 0x10000,
            instance: 0x20,
        },
    );
    let mut host = RegistrationHost {
        reply: 0xc0a5,
        ..RegistrationHost::default()
    };
    let id = state
        .register_window_message(Some(b"Opaque"), &mut host)
        .unwrap();
    let (w, l) = (0x1234, 0x89ab_cdef);
    assert!(
        state
            .registered_message_call(hwnd, id, w, l, false)
            .is_none()
    );
    assert!(
        state
            .registered_message_call(hwnd, id, w, l, true)
            .is_none()
    );
    let send = prepare_send_message(state, hwnd, id, w, l, &mut runtime.memory, &mut host).unwrap();
    let SendMessagePreparation::Prepared(request) = send else {
        panic!("expected a prepared message")
    };
    assert!(
        matches!(request.operation, Win16WindowOperation::MessageCall(Win16MessageCall::SendMessage {
            window, message, w_param, l_param: Win16MessageParam::GuestBits(value), guest_class,
        }) if (window, message, w_param, value, guest_class) == (native, id, w, l, Some(class)))
    );
    assert_eq!(
        state
            .prepare_message_call(hwnd, id, w, l, &mut host, false)
            .unwrap(),
        Some((native, Win16MessageParam::GuestBits(l), Some(class)))
    );
}

#[test]
fn registered_messages_post_peek_get_and_dispatch_reaches_a_borrowed_window_once() {
    use crate::{Win16MessageParam, Win16MessageSource};
    use win16_abi::Msg16;

    let mut runtime = fixture();
    let native = Win16HostWindow(0x1234_0000_5678);
    let hwnd = runtime
        .win16
        .as_mut()
        .unwrap()
        .map_window_handle(native, false)
        .unwrap();
    let mut host = RegistrationHost {
        reply: 0xffff,
        ..RegistrationHost::default()
    };
    let id = register(&mut runtime, &mut host);
    assert_eq!(
        gate(
            &mut runtime,
            &mut host,
            b"PostMessage",
            &[0, 0, 0, id, hwnd]
        )
        .1,
        1
    );
    let ds = runtime.cpu.regs.ds;
    let output = runtime
        .win16
        .as_ref()
        .unwrap()
        .selectors
        .pointer_from_raw(Selector(ds), 0x30)
        .unwrap();
    let expected = Msg16 {
        hwnd,
        message: id,
        w_param: 0,
        l_param: 0,
        time: 100,
        pt: win16_abi::Point16 { x: -5, y: 9 },
    };
    for (name, args) in [
        (b"PeekMessage".as_slice(), [0, 0, 0, 0, 0x30, ds].as_slice()),
        (b"GetMessage".as_slice(), [0, 0, 0, 0x30, ds].as_slice()),
    ] {
        assert_eq!(gate(&mut runtime, &mut host, name, args).1, 1);
        let state = runtime.win16.as_ref().unwrap();
        assert_eq!(
            Msg16::read_from(&state.selectors, &runtime.memory, output).unwrap(),
            expected
        );
    }
    assert!(host.posted.is_none());
    assert_eq!(
        gate(&mut runtime, &mut host, b"DispatchMessage", &[0x30, ds]),
        (0x1234, 0x5678)
    );
    let [sent] = host.dispatched.as_slice() else {
        panic!("expected one native dispatch")
    };
    assert_eq!(
        (
            sent.window,
            sent.message,
            sent.w_param,
            sent.l_param,
            sent.source
        ),
        (
            Some(native),
            id,
            0,
            Win16MessageParam::Scalar(0),
            Win16MessageSource::GuestMessage
        )
    );
    for edited in [
        Msg16 {
            w_param: 1,
            ..expected
        },
        Msg16 {
            l_param: 1,
            ..expected
        },
        Msg16 {
            message: 0xfffe,
            ..expected
        },
        Msg16 {
            hwnd: 0,
            ..expected
        },
    ] {
        edited
            .write_to(
                &runtime.win16.as_ref().unwrap().selectors,
                &mut runtime.memory,
                output,
            )
            .unwrap();
        assert_eq!(
            gate(&mut runtime, &mut host, b"DispatchMessage", &[0x30, ds]),
            (0, 0)
        );
    }
    assert_eq!(host.dispatched.len(), 1);
}

#[test]
fn registered_messages_native_scalar_receipt_rejects_unknown_ids_and_opaque_bits() {
    use crate::{Win16HostPoint, Win16HostQueuedMessage, Win16MessageParam, Win16MessageSource};
    let mut runtime = fixture();
    let state = runtime.win16.as_mut().unwrap();
    let native = Win16HostWindow(0x3456);
    state.map_window_handle(native, false).unwrap();
    let mut host = RegistrationHost {
        reply: 0xc345,
        ..RegistrationHost::default()
    };
    let id = state
        .register_window_message(Some(b"ZeroQueue"), &mut host)
        .unwrap();
    let valid = Win16HostQueuedMessage {
        source: Win16MessageSource::NativeQueue,
        window: Some(native),
        message: id,
        w_param: 0,
        l_param: Win16MessageParam::Scalar(0),
        time: 10,
        point: Win16HostPoint { x: 1, y: 2 },
    };
    let output = state
        .selectors
        .pointer_from_raw(Selector(runtime.cpu.regs.ds), 0x30)
        .unwrap();
    for invalid in [
        Win16HostQueuedMessage {
            message: 0xc346,
            ..valid
        },
        Win16HostQueuedMessage {
            w_param: 12,
            ..valid
        },
        Win16HostQueuedMessage {
            l_param: Win16MessageParam::Scalar(1),
            ..valid
        },
        Win16HostQueuedMessage {
            l_param: Win16MessageParam::GuestBits(0),
            ..valid
        },
        Win16HostQueuedMessage {
            window: None,
            ..valid
        },
    ] {
        assert_eq!(
            state
                .write_queued_message(output, Some(invalid), false, &mut runtime.memory)
                .unwrap_err()
                .kind(),
            crate::DiagnosticKind::InternalInvariant
        );
    }
}
