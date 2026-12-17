use crate::invocation::GuestMessage;

use super::*;
use crate::WM_DDE_TERMINATE;
use crate::win16_runtime::{
    public_dde::tests::preparing, test_support::NoHost,
    user_services_controls::Win16UserFamilyPreparation, windows::WindowCallbackEntryPhase,
};
use crate::{Win16HostDialogOperation, Win16HostMessage, Win16HostUserServiceOperation};
use win16_abi::{Win16ReturnKind, Win16UserDialogRequest, Win16UserFamilyRequest};

const LOCAL: Win16HostWindow = Win16HostWindow(0x1111_9876);
const PEER: Win16HostWindow = Win16HostWindow(0x2222_9876);

fn queue_message() -> Win16HostQueuedMessage {
    Win16HostQueuedMessage {
        source: Win16MessageSource::NativeQueue,
        window: Some(LOCAL),
        message: WM_DDE_TERMINATE,
        w_param: 0,
        l_param: Win16MessageParam::DdeTerminate { peer: PEER },
        time: 0x1234,
        point: Win16HostPoint { x: -7, y: 3 },
    }
}

#[test]
fn dde_terminate_post_peek_get_translate_dispatch_and_dialog_keep_exact_peer() {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], b"TERM.EXE").unwrap();
    let mut host = QueueHost {
        request: None,
        acknowledge_notification: false,
        data: None,
        fail_next_ack: false,
        message: queue_message(),
        removed: false,
        retirement: None,
        operations: 0,
        dispatched: None,
    };
    let local = runtime
        .win16
        .as_mut()
        .unwrap()
        .map_window_handle(LOCAL, true)
        .unwrap();
    let far = (u32::from(runtime.cpu.regs.ds) << 16) | 0x10;
    let mut seen = None;
    for name in [b"PeekMessage".as_slice(), b"GetMessage"] {
        assert_eq!(call(&mut runtime, &mut host, name, far), 1);
        let state = runtime.win16.as_ref().unwrap();
        let ptr = state.selectors.pointer_from_far(far).unwrap();
        let mut bytes = [0; Msg16::SIZE];
        state
            .selectors
            .read(&runtime.memory, ptr, &mut bytes)
            .unwrap();
        let msg = Msg16::decode(&bytes);
        assert_eq!(
            (
                msg.hwnd,
                msg.message,
                msg.l_param,
                msg.time,
                msg.pt.x,
                msg.pt.y
            ),
            (local, WM_DDE_TERMINATE, 0, 0x1234, -7, 3)
        );
        assert_eq!(state.window_handles.get(&msg.w_param), Some(&PEER));
        assert!(!state.owned_window_handles.contains(&msg.w_param));
        if let Some(previous) = seen {
            assert_eq!(msg, previous);
        }
        seen = Some(msg);
    }
    let msg = seen.unwrap();
    for (name, result) in [
        (b"TranslateMessage".as_slice(), 0),
        (b"DispatchMessage", 17),
    ] {
        assert_eq!(call(&mut runtime, &mut host, name, far), result);
        assert_eq!(
            host.dispatched.take().unwrap(),
            Win16HostQueuedMessage {
                source: Win16MessageSource::GuestMessage,
                ..queue_message()
            }
        );
    }
    let state = runtime.win16.as_mut().unwrap();
    let prepared = state
        .prepare_user_family(
            Win16UserFamilyRequest::Dialog(Win16UserDialogRequest::IsMessage {
                dialog: local,
                message: msg,
            }),
            &mut runtime.memory,
            &mut NoHost,
            Win16ReturnKind::Word,
        )
        .unwrap();
    let Win16UserFamilyPreparation::WindowService {
        operation:
            Win16HostUserServiceOperation::Dialog(Win16HostDialogOperation::IsMessage {
                message, ..
            }),
        ..
    } = prepared
    else {
        panic!("IsDialogMessage did not translate termination");
    };
    assert_eq!(
        message,
        Win16HostQueuedMessage {
            source: Win16MessageSource::GuestMessage,
            ..queue_message()
        }
    );
    let peer = msg.w_param;
    for (receiver, sender, l_param, expected) in [
        (peer, local, 0u32, 1),
        (peer, peer, 0, 0),
        (0, local, 0, 0),
        (u16::MAX, local, 0, 0),
        (0x7abc, local, 0, 0),
        (peer, 0x7abc, 0, 0),
        (peer, local, 0x1234, 0),
    ] {
        let mut args = Vec::from(l_param.to_le_bytes());
        args.extend_from_slice(&sender.to_le_bytes());
        args.extend_from_slice(&WM_DDE_TERMINATE.to_le_bytes());
        args.extend_from_slice(&receiver.to_le_bytes());
        let before = host.operations;
        assert_eq!(
            call_with_args(&mut runtime, &mut host, b"PostMessage", &args),
            expected
        );
        assert_eq!(host.operations - before, u64::from(expected));
        if expected != 0 {
            let posted = host.dispatched.take().unwrap();
            assert_eq!(
                (
                    posted.window,
                    posted.message,
                    posted.w_param,
                    posted.l_param
                ),
                (
                    Some(PEER),
                    WM_DDE_TERMINATE,
                    0,
                    Win16MessageParam::DdeTerminate { peer: LOCAL }
                )
            );
        }
    }
}

#[test]
fn dde_terminate_rejects_wrong_queue_shapes_edited_dispatch_and_retired_default() {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], b"TERM.EXE").unwrap();
    let state = runtime.win16.as_mut().unwrap();
    let local = state.map_window_handle(LOCAL, true).unwrap();
    let original = queue_message();
    for invalid in [
        Win16HostQueuedMessage {
            window: None,
            ..original
        },
        Win16HostQueuedMessage {
            w_param: 1,
            ..original
        },
        Win16HostQueuedMessage {
            message: crate::WM_DDE_ACK,
            ..original
        },
        Win16HostQueuedMessage {
            l_param: Win16MessageParam::Scalar(0),
            ..original
        },
        Win16HostQueuedMessage {
            source: Win16MessageSource::GuestMessage,
            ..original
        },
        Win16HostQueuedMessage {
            l_param: Win16MessageParam::DdeTerminate {
                peer: Win16HostWindow(0),
            },
            ..original
        },
    ] {
        assert!(invalid.checked_queue_target(&Default::default()).is_err());
    }
    assert!(
        Win16HostQueuedMessage {
            window: Some(PEER),
            ..original
        }
        .dde_terminate_receiver(&state.window_handles, &state.owned_window_handles)
        .is_err()
    );
    preparing(&mut runtime, local, LOCAL, false);
    let state = runtime.win16.as_mut().unwrap();
    let payload = state
        .prepare_window_payload(
            Win16HostMessage::DdeTerminate { peer: PEER },
            Some(local),
            None,
            &mut runtime.memory,
            &mut NoHost,
        )
        .unwrap();
    let peer = payload.w_param;
    let frame = state.window_callbacks.last_mut().unwrap();
    frame.entry_phase = WindowCallbackEntryPhase::GuestCallback;
    frame.payload = payload;
    let original = Msg16 {
        hwnd: local,
        message: WM_DDE_TERMINATE,
        w_param: peer,
        l_param: 0,
        ..Msg16::default()
    };
    let (default, _) = state
        .translate_window_message(
            local,
            GuestMessage {
                message: WM_DDE_TERMINATE,
                w_param: peer,
                l_param: 0,
            },
            &mut runtime.memory,
            &mut NoHost,
            false,
        )
        .unwrap()
        .unwrap();
    assert!(matches!(
        default,
        Win16HostMessage::DdeTerminate { peer: PEER }
    ));
    for msg in [
        Msg16 {
            hwnd: peer,
            ..original
        },
        Msg16 {
            w_param: 0,
            ..original
        },
        Msg16 {
            l_param: 1,
            ..original
        },
        Msg16 {
            message: crate::WM_DDE_ACK,
            ..original
        },
    ] {
        assert!(
            state
                .active_public_dde_message(msg.hwnd, msg.message, msg.w_param, msg.l_param)
                .is_none()
        );
        assert!(state.public_dde_terminate_dispatch(&msg).is_none());
    }
    state.window_callbacks.pop();
    assert!(
        state
            .active_public_dde_message(local, WM_DDE_TERMINATE, peer, 0)
            .is_none()
    );
}

#[test]
fn dde_terminate_delayed_reply_restores_original_hwnd_only_as_data_at_peek_remove() {
    use crate::win16_runtime::public_dde::TerminateReplay;
    use crate::win16_runtime::windows::WindowProcedure;
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], b"TERM.EXE").unwrap();
    let app_entry = u32::from(runtime.cpu.regs.cs) << 16 | u32::from(runtime.cpu.regs.ip());
    let mut host = QueueHost {
        request: None,
        acknowledge_notification: false,
        data: None,
        fail_next_ack: false,
        message: queue_message(),
        removed: false,
        retirement: None,
        operations: 0,
        dispatched: None,
    };
    let state = runtime.win16.as_mut().unwrap();
    let local = state.map_window_handle(LOCAL, true).unwrap();
    let alias = state.map_window_handle(PEER, false).unwrap();
    let mut args = Vec::from(0u32.to_le_bytes());
    args.extend_from_slice(&local.to_le_bytes());
    args.extend_from_slice(&WM_DDE_TERMINATE.to_le_bytes());
    args.extend_from_slice(&alias.to_le_bytes());
    assert_eq!(
        call_with_args(&mut runtime, &mut host, b"PostMessage", &args),
        1
    );
    let far = (u32::from(runtime.cpu.regs.ds) << 16) | 0x10;
    assert_eq!(call(&mut runtime, &mut host, b"PeekMessage", far), 1);
    assert!(!host.removed);
    let state = runtime.win16.as_mut().unwrap();
    let ptr = state.selectors.pointer_from_far(far).unwrap();
    let mut original = [0; Msg16::SIZE];
    state
        .selectors
        .read(&runtime.memory, ptr, &mut original)
        .unwrap();
    state.retire_window_handle(alias).unwrap();
    assert!(!state.window_handles.contains_key(&alias));
    host.message.l_param = Win16MessageParam::DdeTerminateRetired { peer: PEER };
    let mut peek = Vec::from(1u16.to_le_bytes()); // PM_REMOVE
    peek.extend_from_slice(&[0; 6]);
    peek.extend_from_slice(&far.to_le_bytes());
    assert_eq!(
        call_with_args(&mut runtime, &mut host, b"PeekMessage", &peek),
        1
    );
    assert!(host.removed);
    let state = runtime.win16.as_mut().unwrap();
    let mut after_exit = [0; Msg16::SIZE];
    state
        .selectors
        .read(&runtime.memory, ptr, &mut after_exit)
        .unwrap();
    assert_eq!(after_exit, original);
    let msg = Msg16::decode(&after_exit);
    assert_eq!(msg.w_param, alias);
    assert!(!state.window_handles.contains_key(&alias));
    assert!(state.public_dde_terminate_post(alias, local, 0).is_none());
    // A cross-process receiver may still have its former borrowed mapping.
    // The host's retirement receipt prevents a new post using that stale token.
    state.window_handles.insert(alias, PEER);
    assert!(state.public_dde_terminate_post(alias, local, 0).is_none());
    state.window_handles.remove(&alias);
    assert!(state.public_dde_terminate_dispatch(&msg).is_none());
    assert_eq!(state.dde_terminate_replay(&msg), TerminateReplay::Retired);
    assert_eq!(
        state.dde_terminate_replay(&Msg16 {
            time: msg.time + 1,
            ..msg
        }),
        TerminateReplay::Refused
    );
    state.window_procedures.insert(
        local,
        WindowProcedure {
            class: crate::Win16HostClass(5),
            address: app_entry,
            instance: runtime.cpu.regs.ds,
        },
    );
    state.window_dispatch_context = Some(runtime.cpu.capture_context());
    let to = (runtime.cpu.regs.cs, 0x12, u32::from(runtime.cpu.regs.sp()));
    let calls = host.operations;
    state
        .begin_dispatch_message(
            &mut runtime.cpu.regs,
            &mut runtime.memory,
            &mut host,
            msg,
            to,
        )
        .unwrap();
    let frame = state.window_callbacks.last().unwrap();
    assert_eq!(
        (
            frame.payload.message,
            frame.payload.w_param,
            frame.payload.l_param
        ),
        (WM_DDE_TERMINATE, alias, 0)
    );
    assert_eq!(host.operations, calls);
    state.window_handles.insert(alias, Win16HostWindow(0x5555));
    assert_eq!(state.dde_terminate_replay(&msg), TerminateReplay::Refused);
}

#[test]
fn dde_terminate_receipts_distinguish_multiple_msgs_and_never_authorize_alias_reuse() {
    use crate::win16_runtime::public_dde::{TerminateReceipts, TerminateReplay};
    let mut receipts = TerminateReceipts::default();
    let msg = Msg16 {
        hwnd: 7,
        message: WM_DDE_TERMINATE,
        w_param: 9,
        l_param: 0,
        ..Msg16::default()
    };
    let next = Msg16 { time: 9, ..msg };
    let host = queue_message();
    receipts.posted(LOCAL, PEER, 9);
    receipts.observed(&host, msg);
    receipts.observed(&host, next);
    receipts.posted(LOCAL, PEER, 9);
    receipts.retire_receiver(PEER);
    for m in [msg, next] {
        assert_eq!(receipts.replay(LOCAL, &m, None), TerminateReplay::Retired);
        assert_eq!(
            receipts.replay(LOCAL, &m, Some(Win16HostWindow(77))),
            TerminateReplay::Refused
        );
    }
    let other = Win16HostWindow(77);
    receipts.observed(
        &Win16HostQueuedMessage {
            l_param: Win16MessageParam::DdeTerminate { peer: other },
            ..host
        },
        msg,
    );
    assert_eq!(receipts.replay(LOCAL, &msg, None), TerminateReplay::Refused);
    receipts.posted(LOCAL, PEER, 10);
    assert_eq!(receipts.alias(Some(LOCAL), PEER), None);
    receipts.retire_receiver(LOCAL);
    assert_eq!(receipts.alias(Some(LOCAL), PEER), None);
    assert_eq!(receipts.replay(LOCAL, &msg, None), TerminateReplay::Live);
}
