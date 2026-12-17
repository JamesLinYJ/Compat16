use crate::invocation::GuestMessage;

use super::*;
use crate::win16_runtime::{
    CallbackFrameId,
    test_support::tiny_ne_executable,
    windows::{WindowCallbackFrame, WindowClassRoot},
};
use crate::{Runtime, Win16HostCallback, Win16HostWindowOperationId};

const CLIENT: Win16HostWindow = Win16HostWindow(0x101);
const SERVER: Win16HostWindow = Win16HostWindow(0x202);
const CHILD: Win16HostWindow = Win16HostWindow(0x303);
const PEER: Win16HostWindow = Win16HostWindow(0x404);
const REQUEST: Win16DdeAtomPair = Win16DdeAtomPair {
    application: 0xc053,
    topic: 0,
};
const REPLY: Win16DdeAtomPair = Win16DdeAtomPair {
    application: 0xc053,
    topic: 0xf032,
};

fn runtime() -> Runtime {
    Runtime::load(&tiny_ne_executable(), &[], br"C:\DDE.EXE").unwrap()
}

fn packed(atoms: Win16DdeAtomPair) -> u32 {
    u32::from(atoms.application) | (u32::from(atoms.topic) << 16)
}

pub(in crate::win16_runtime) fn preparing(
    runtime: &mut Runtime,
    window: u16,
    native_window: Win16HostWindow,
    dialog: bool,
) {
    let state = runtime.win16.as_mut().unwrap();
    let id = 1 + state.window_callbacks.len() as u64;
    let callback = Win16HostCallback(id);
    let continuation = if dialog {
        WindowCallbackContinuation::HostDialog {
            callback,
            native_window,
            window,
            destroyed: false,
        }
    } else {
        WindowCallbackContinuation::Host {
            callback,
            native_window,
            window,
            destroyed: false,
        }
    };
    let mut frame = WindowCallbackFrame::guest(
        CallbackFrameId(id),
        runtime.cpu.regs.clone(),
        (
            GuestWindowPayload {
                message: 0,
                w_param: 0,
                l_param: 0,
                allocation: None,
                output: None,
                callback_dc: None,
                command_control: None,
                command_parent: None,
                common_dialog_request: None,
            },
            None,
        ),
        0,
        WindowClassRoot::Unresolved,
        (Some(Win16HostWindowOperationId(id)), None),
        continuation,
    );
    frame.entry_phase = WindowCallbackEntryPhase::Preparing;
    state.window_callbacks.push(frame);
}

fn push_initiation(runtime: &mut Runtime, client: Win16HostWindow, atoms: Win16DdeAtomPair) {
    let state = runtime.win16.as_mut().unwrap();
    state.window_dispatch_context = Some(runtime.cpu.capture_context());
    state
        .push_window_operation(
            runtime.cpu.regs.clone(),
            (0, 0, 0),
            WindowReturn::MessageCall(Win16MessageCallContinuation::DdeInitiate { client, atoms }),
        )
        .unwrap();
    state.window_operations.last_mut().unwrap().lifecycle = WindowOperationLifecycle::Started;
}

#[test]
fn wildcard_filter_matches_each_concrete_field_independently() {
    let words = [0, 1, 0xbfff, 0xc000, 0xc001, 0xffff];
    for application in words {
        for topic in words {
            let request = Win16DdeAtomPair { application, topic };
            let legal = |word| matches!(word, 0 | 0xc000..=0xffff);
            assert_eq!(request.is_request(), legal(application) && legal(topic));
            for app in words {
                for top in words {
                    let reply = Win16DdeAtomPair {
                        application: app,
                        topic: top,
                    };
                    let expected = (0xc000..=0xffff).contains(&app)
                        && (0xc000..=0xffff).contains(&top)
                        && [0, app].contains(&application)
                        && [0, top].contains(&topic);
                    assert_eq!(request.accepts(reply), expected);
                }
            }
        }
    }
}

#[test]
fn initiate_supports_known_direct_target_and_explicit_broadcast_with_owned_sender() {
    let mut runtime = runtime();
    let state = runtime.win16.as_mut().unwrap();
    let client = state.map_window_handle(CLIENT, true).unwrap();
    let server = state.map_window_handle(SERVER, false).unwrap();
    assert!(matches!(
        state.public_dde_send(server, WM_DDE_INITIATE, client, packed(REQUEST)),
        Some(Win16MessageCall::DdeInitiate {
            server: Some(SERVER),
            client: CLIENT,
            atoms: REQUEST
        })
    ));
    assert!(matches!(
        state.public_dde_send(0xffff, WM_DDE_INITIATE, client, packed(REQUEST)),
        Some(Win16MessageCall::DdeInitiate {
            server: None,
            client: CLIENT,
            atoms: REQUEST
        })
    ));
    for (target, sender, value) in [
        (0, client, 0),
        (0x7777, client, 0),
        (server, 0, 0),
        (server, server, 0),
        (server, client, 1),
        (server, client, 1 << 16),
    ] {
        assert!(
            state
                .public_dde_send(target, WM_DDE_INITIATE, sender, value)
                .is_none()
        );
    }
    assert!(
        state
            .public_dde_send(server, WM_DDE_ACK, client, packed(REPLY))
            .is_none()
    );
}

#[test]
fn callback_allows_owned_conversation_child_to_ack_only_original_request_and_client() {
    for dialog in [false, true] {
        let mut runtime = runtime();
        let state = runtime.win16.as_mut().unwrap();
        let server = state.map_window_handle(SERVER, true).unwrap();
        let child = state.map_window_handle(CHILD, true).unwrap();
        let other = state.map_window_handle(PEER, false).unwrap();
        preparing(&mut runtime, server, SERVER, dialog);
        let state = runtime.win16.as_mut().unwrap();
        let payload = state
            .public_dde_callback(Some(server), WM_DDE_INITIATE, CLIENT, REQUEST)
            .unwrap();
        let client = payload.w_param;
        assert_eq!(
            (payload.message, payload.l_param),
            (WM_DDE_INITIATE, packed(REQUEST))
        );
        assert_eq!(state.window_handles.get(&client), Some(&CLIENT));
        assert!(!state.owned_window_handles.contains(&client));
        let frame = state.window_callbacks.last_mut().unwrap();
        frame.entry_phase = WindowCallbackEntryPhase::GuestCallback;
        frame.payload = payload;
        assert!(matches!(
            state.public_dde_send(client, WM_DDE_ACK, child, packed(REPLY)),
            Some(Win16MessageCall::DdeInitiateAck {
                client: CLIENT,
                server: CHILD,
                atoms: REPLY
            })
        ));
        for (target, sender, value) in [
            (other, child, packed(REPLY)),
            (client, other, packed(REPLY)),
            (client, child, packed(REQUEST)),
            (client, child, packed(REPLY) ^ 1),
            (client, child, 0x0001_8000),
        ] {
            assert!(
                state
                    .public_dde_send(target, WM_DDE_ACK, sender, value)
                    .is_none()
            );
        }
        // A recycled guest alias cannot redirect the response to a new native client.
        state.window_handles.insert(client, PEER);
        assert!(
            state
                .public_dde_send(client, WM_DDE_ACK, child, packed(REPLY))
                .is_none()
        );
        state.window_handles.insert(client, CLIENT);
        state.window_callbacks.pop();
        assert!(
            state
                .public_dde_send(client, WM_DDE_ACK, child, packed(REPLY))
                .is_none()
        );
    }
}

#[test]
fn inbound_ack_uses_innermost_started_send_for_exact_client_and_expires_on_return() {
    let mut runtime = runtime();
    let state = runtime.win16.as_mut().unwrap();
    let client = state.map_window_handle(CLIENT, true).unwrap();
    preparing(&mut runtime, client, CLIENT, false);
    let callback = |runtime: &mut Runtime| {
        runtime
            .win16
            .as_mut()
            .unwrap()
            .public_dde_callback(Some(client), WM_DDE_ACK, CHILD, REPLY)
    };
    assert!(callback(&mut runtime).is_err());
    push_initiation(&mut runtime, PEER, REQUEST);
    assert!(callback(&mut runtime).is_err());
    push_initiation(&mut runtime, CLIENT, REQUEST);
    let received = callback(&mut runtime).unwrap();
    let state = runtime.win16.as_mut().unwrap();
    assert_eq!(
        (received.message, received.l_param),
        (WM_DDE_ACK, packed(REPLY))
    );
    assert_eq!(state.window_handles.get(&received.w_param), Some(&CHILD));
    assert!(!state.owned_window_handles.contains(&received.w_param));
    let different = Win16DdeAtomPair {
        topic: 0xc100,
        ..REQUEST
    };
    push_initiation(&mut runtime, CLIENT, different);
    assert!(callback(&mut runtime).is_err());
    runtime.win16.as_mut().unwrap().window_operations.pop();
    let state = runtime.win16.as_mut().unwrap();
    state.window_operations.last_mut().unwrap().lifecycle = WindowOperationLifecycle::Returned;
    assert!(callback(&mut runtime).is_err());
}

#[test]
fn default_and_call_window_proc_recover_only_the_exact_active_typed_message() {
    use crate::win16_runtime::test_support::NoHost;
    for (message, receiver, peer, atoms) in [
        (WM_DDE_INITIATE, SERVER, CLIENT, REQUEST),
        (WM_DDE_ACK, CLIENT, CHILD, REPLY),
    ] {
        let mut runtime = runtime();
        if message == WM_DDE_ACK {
            push_initiation(&mut runtime, CLIENT, REQUEST);
        }
        let window = runtime
            .win16
            .as_mut()
            .unwrap()
            .map_window_handle(receiver, true)
            .unwrap();
        preparing(&mut runtime, window, receiver, false);
        let state = runtime.win16.as_mut().unwrap();
        let payload = state
            .public_dde_callback(Some(window), message, peer, atoms)
            .unwrap();
        let alias = payload.w_param;
        let l_param = payload.l_param;
        let frame = state.window_callbacks.last_mut().unwrap();
        frame.entry_phase = WindowCallbackEntryPhase::GuestCallback;
        frame.payload = payload;
        let source = state
            .active_window_message(window, message, alias, l_param)
            .unwrap();
        for forwarded in [false, true] {
            if forwarded {
                // This is the capability propagated by begin_guest_procedure_call only
                // when the original guest argument tuple compares equal.
                let frame = state.window_callbacks.last_mut().unwrap();
                frame.continuation = WindowCallbackContinuation::GuestProcedureCall {
                    forwarded: Some(source),
                };
                frame.host_operation = None;
                frame.public_dde_peer = None;
            }
            for native_procedure in [false, true] {
                let (translated, _) = state
                    .translate_window_message(
                        window,
                        GuestMessage {
                            message,
                            w_param: alias,
                            l_param,
                        },
                        &mut runtime.memory,
                        &mut NoHost,
                        native_procedure,
                    )
                    .unwrap()
                    .unwrap();
                match translated {
                    Win16HostMessage::DdeInitiate {
                        client: CLIENT,
                        atoms: REQUEST,
                    } if message == WM_DDE_INITIATE => {}
                    Win16HostMessage::DdeInitiateAck {
                        server: CHILD,
                        atoms: REPLY,
                    } if message == WM_DDE_ACK => {}
                    other => panic!("wrong default-procedure message: {other:?}"),
                }
            }
            for (hwnd, sender, value) in [
                (0, alias, l_param),
                (window, 0, l_param),
                (window, alias, l_param ^ 1),
            ] {
                assert!(
                    state
                        .active_public_dde_message(hwnd, message, sender, value)
                        .is_none()
                );
            }
        }
        state.window_handles.insert(alias, PEER);
        assert!(
            state
                .active_public_dde_message(window, message, alias, l_param)
                .is_none()
        );
        state.window_callbacks.pop();
        assert!(
            state
                .active_public_dde_message(window, message, alias, l_param)
                .is_none()
        );
    }
}
