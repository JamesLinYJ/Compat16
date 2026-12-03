//! Exercise actual USER import gates after recording the corresponding transfer.
use super::*;
use crate::win16_runtime::test_support::NoHost;
use crate::{WM_DDE_ACK, Win16ClassicDdeGuestGlobal, Win16ClassicDdeTransferId as Transfer};
use win16_abi::global::{GMEM_DDESHARE, GMEM_MOVEABLE, GMEM_ZEROINIT};
const CLIENT: Win16HostWindow = Win16HostWindow(123);
const SERVER: Win16HostWindow = Win16HostWindow(456);
const ITEM: u16 = 0xc033;
const ID: Transfer = Transfer(71);

fn queue(status: u16) -> QueueHost {
    QueueHost {
        fail_next_ack: false,
        message: Win16HostQueuedMessage {
            source: Win16MessageSource::NativeQueue,
            window: Some(CLIENT),
            message: WM_DDE_ACK,
            w_param: 0,
            l_param: Win16MessageParam::DdeAdviseAck {
                peer: SERVER,
                item: ITEM,
                status,
                transfer: ID,
            },
            time: 921,
            point: Win16HostPoint { x: -9, y: 31 },
        },
        removed: false,
        retirement: None,
        operations: 0,
        dispatched: None,
    }
}

fn post(
    runtime: &mut Runtime,
    host: &mut QueueHost,
    client: u16,
    server: u16,
    item: u16,
    status: u16,
) -> u16 {
    let mut args = Vec::from(status.to_le_bytes());
    for word in [item, server, WM_DDE_ACK, client] {
        args.extend_from_slice(&word.to_le_bytes());
    }
    call_with_args(runtime, host, b"PostMessage", &args)
}

#[test]
fn public_advise_ack_failed_post_can_retry_success_once_and_repeated_peek_cannot_rearm() {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], b"ACK.NE").unwrap();
    let state = runtime.win16.as_mut().unwrap();
    let client = state.map_window_handle(CLIENT, false).unwrap();
    let server = state.map_window_handle(SERVER, true).unwrap();
    let mut host = queue(0);
    assert_eq!(
        post(&mut runtime, &mut host, client, server, ITEM, 0x405a),
        0
    );
    assert_eq!(host.operations, 0);
    runtime
        .win16
        .as_mut()
        .unwrap()
        .observe_public_dde_advise_for_ack(SERVER, CLIENT, ITEM, ID);
    host.fail_next_ack = true;
    assert_eq!(
        post(&mut runtime, &mut host, client, server, ITEM, 0x405a),
        0
    );
    assert_eq!(host.operations, 1);
    assert_eq!(
        post(&mut runtime, &mut host, client, server, ITEM + 1, 0x405a),
        0
    );
    assert_eq!(
        post(&mut runtime, &mut host, client, server, ITEM, 0x405a),
        1
    );
    assert_eq!(
        host.dispatched.take().unwrap().l_param,
        Win16MessageParam::DdeAdviseAck {
            peer: SERVER,
            item: ITEM,
            status: 0x405a,
            transfer: ID
        }
    );
    runtime
        .win16
        .as_mut()
        .unwrap()
        .observe_public_dde_advise_for_ack(SERVER, CLIENT, ITEM, ID);
    assert_eq!(
        post(&mut runtime, &mut host, client, server, ITEM, 0x405a),
        0
    );
    assert_eq!(host.operations, 2);
    for id in [72, 73] {
        runtime
            .win16
            .as_mut()
            .unwrap()
            .observe_public_dde_advise_for_ack(SERVER, CLIENT, ITEM, Transfer(id));
    }
    assert_eq!(
        post(&mut runtime, &mut host, client, server, ITEM, 0x8000),
        0
    );
    assert_eq!(host.operations, 2);
}

#[test]
fn public_advise_ack_queue_retains_status_and_item_and_settles_each_generation_once() {
    for status in [0x8005u16, 0x4019] {
        let mut runtime = Runtime::load(&tiny_ne_executable(), &[], b"ACK.NE").unwrap();
        let far = u32::from(runtime.cpu.regs.ss) << 16 | 0x40;
        let state = runtime.win16.as_mut().unwrap();
        let local = state.map_window_handle(CLIENT, true).unwrap();
        let peer = state.map_window_handle(SERVER, false).unwrap();
        let handle = state
            .global_alloc_with_caller(
                GMEM_DDESHARE | GMEM_MOVEABLE | GMEM_ZEROINIT,
                4,
                runtime.cpu.regs.cs,
                &mut runtime.memory,
                &mut NoHost,
            )
            .unwrap();
        assert_ne!(handle, 0);
        let identity = state.global_handles[&handle];
        let token = Win16ClassicDdeGuestGlobal {
            owner: state.tasks.current().unwrap(),
            handle,
            generation: identity.generation(),
        };
        state
            .posted_dde_advises
            .record(CLIENT, SERVER, ITEM, token, ID)
            .unwrap();
        let mut host = queue(status);
        for (i, name) in [b"PeekMessage".as_slice(), b"PeekMessage", b"GetMessage"]
            .into_iter()
            .enumerate()
        {
            if i == 1 && status & 0x8000 == 0 {
                runtime
                    .win16
                    .as_mut()
                    .unwrap()
                    .retire_window_handle(peer)
                    .unwrap();
            }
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
                    msg.w_param,
                    msg.l_param,
                    msg.time,
                    msg.pt.x,
                    msg.pt.y
                ),
                (
                    local,
                    WM_DDE_ACK,
                    peer,
                    (u32::from(ITEM) << 16) | u32::from(status),
                    921,
                    -9,
                    31
                )
            );
            assert_eq!(
                state.global_handles.contains_key(&handle),
                status & 0x8000 == 0
            );
            assert_eq!(
                state.public_advise_ack_for_dispatch(&msg),
                Some(host.message.l_param)
            );
            assert!(
                state
                    .public_advise_ack_for_dispatch(&Msg16 {
                        l_param: msg.l_param ^ 1,
                        ..msg
                    })
                    .is_none()
            );
        }
        assert_eq!(call(&mut runtime, &mut host, b"TranslateMessage", far), 0);
        if status & 0x8000 != 0 {
            assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 17);
            assert_eq!(
                host.dispatched.take().unwrap().l_param,
                host.message.l_param
            );
        } else {
            let operations = host.operations;
            assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
            assert_eq!(host.operations, operations);
            let state = runtime.win16.as_mut().unwrap();
            state.window_handles.insert(peer, Win16HostWindow(789));
            let ptr = state.selectors.pointer_from_far(far).unwrap();
            let mut bytes = [0; Msg16::SIZE];
            state
                .selectors
                .read(&runtime.memory, ptr, &mut bytes)
                .unwrap();
            assert!(
                state
                    .public_advise_ack_for_dispatch(&Msg16::decode(&bytes))
                    .is_none()
            );
        }
    }
}
