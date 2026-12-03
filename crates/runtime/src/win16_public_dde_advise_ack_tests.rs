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
        request: None,
        acknowledge_notification: false,
        data: None,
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
                state.public_dde_item_ack_for_dispatch(&msg),
                Some(host.message.l_param)
            );
            assert!(
                state
                    .public_dde_item_ack_for_dispatch(&Msg16 {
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
                    .public_dde_item_ack_for_dispatch(&Msg16::decode(&bytes))
                    .is_none()
            );
        }
    }
}

#[test]
fn public_data_ack_distinguishes_reverse_direction_equal_ids_and_cross_kind_ambiguity() {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], b"ITEMACK.NE").unwrap();
    let state = runtime.win16.as_mut().unwrap();
    let left = state.map_window_handle(CLIENT, true).unwrap();
    let right = state.map_window_handle(SERVER, true).unwrap();
    // The application can play both roles. Both directions can use the same
    // numeric item and the same ID in independent host transfer namespaces.
    state.observe_public_dde_advise_for_ack(SERVER, CLIENT, ITEM, ID);
    state.observe_public_dde_data_for_ack(CLIENT, SERVER, ITEM, ID);
    let mut host = queue(0);
    host.fail_next_ack = true;
    assert_eq!(post(&mut runtime, &mut host, right, left, ITEM, 0x4055), 0);
    let data = Win16MessageParam::DdeDataAck {
        peer: CLIENT,
        item: ITEM,
        status: 0x4055,
        transfer: ID,
    };
    assert_eq!(host.dispatched.take().unwrap().l_param, data);
    assert_eq!(post(&mut runtime, &mut host, right, left, ITEM, 0x4055), 1);
    assert_eq!(host.dispatched.take().unwrap().l_param, data);
    assert_eq!(post(&mut runtime, &mut host, right, left, ITEM, 0x4055), 0);
    // Independent path can still answer the advisory request.
    assert_eq!(post(&mut runtime, &mut host, left, right, ITEM, 0x8007), 1);
    assert_eq!(
        host.dispatched.take().unwrap().l_param,
        Win16MessageParam::DdeAdviseAck {
            peer: SERVER,
            item: ITEM,
            status: 0x8007,
            transfer: ID,
        }
    );
    let state = runtime.win16.as_mut().unwrap();
    state.observe_public_dde_data_for_ack(CLIENT, SERVER, ITEM, Transfer(81));
    state.observe_public_dde_advise_for_ack(CLIENT, SERVER, ITEM, Transfer(81));
    let before = host.operations;
    assert_eq!(post(&mut runtime, &mut host, right, left, ITEM, 0x8000), 0);
    assert_eq!(host.operations, before);
}

#[test]
fn public_data_ack_service_gates_preserve_flags_and_settle_only_the_source_generation() {
    for (release, status) in [
        (false, 0x80f1u16),
        (true, 0x80f1),
        (false, 0x401e),
        (true, 0x401e),
    ] {
        let mut runtime = Runtime::load(&tiny_ne_executable(), &[], b"DATAACK.NE").unwrap();
        let far = u32::from(runtime.cpu.regs.ss) << 16 | 0x40;
        let state = runtime.win16.as_mut().unwrap();
        let source = state.map_window_handle(SERVER, true).unwrap();
        let destination = state.map_window_handle(CLIENT, false).unwrap();
        let handle = state
            .global_alloc_with_caller(
                GMEM_MOVEABLE | GMEM_DDESHARE | GMEM_ZEROINIT,
                6,
                runtime.cpu.regs.cs,
                &mut runtime.memory,
                &mut NoHost,
            )
            .unwrap();
        assert_ne!(handle, 0);
        let addr = state.global_lock(handle, &runtime.memory).unwrap();
        let pointer = state.selectors.pointer_from_far(addr).unwrap();
        state
            .write_text_bytes(
                &mut runtime.memory,
                pointer,
                &[0, if release { 0xa0 } else { 0x80 }, 1, 0, b'X', 0],
            )
            .unwrap();
        state.global_unlock(handle).unwrap();
        let mut host = queue(status);
        host.message.window = Some(SERVER);
        host.message.l_param = Win16MessageParam::DdeDataAck {
            peer: CLIENT,
            item: ITEM,
            status,
            transfer: ID,
        };
        let mut args = Vec::from(handle.to_le_bytes());
        for word in [ITEM, source, crate::WM_DDE_DATA, destination] {
            args.extend_from_slice(&word.to_le_bytes());
        }
        assert_eq!(
            call_with_args(&mut runtime, &mut host, b"PostMessage", &args),
            1
        );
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
                (msg.hwnd, msg.message, msg.w_param, msg.l_param),
                (
                    source,
                    WM_DDE_ACK,
                    destination,
                    (u32::from(ITEM) << 16) | u32::from(status)
                )
            );
            assert_eq!(
                state.public_dde_item_ack_for_dispatch(&msg),
                Some(host.message.l_param)
            );
            assert_eq!(
                state.global_handles.contains_key(&handle),
                !release || status & 0x8000 == 0
            );
        }
        assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 17);
        assert_eq!(host.dispatched.unwrap().l_param, host.message.l_param);
    }
}

#[test]
fn public_data_ack_confirmed_warm_subscription_settles_without_an_hglobal() {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], b"WARMACK.NE").unwrap();
    let far = u32::from(runtime.cpu.regs.ss) << 16 | 0x40;
    let state = runtime.win16.as_mut().unwrap();
    let source = state.map_window_handle(SERVER, true).unwrap();
    let destination = state.map_window_handle(CLIENT, false).unwrap();
    let original_globals = state.global_handles.clone();
    let mut host = queue(0x8000);
    host.message.window = Some(SERVER);
    host.message.l_param = Win16MessageParam::DdeDataAck {
        peer: CLIENT,
        item: ITEM,
        status: 0x8000,
        transfer: ID,
    };
    let mut args = Vec::from(0u16.to_le_bytes());
    for word in [ITEM, source, crate::WM_DDE_DATA, destination] {
        args.extend_from_slice(&word.to_le_bytes());
    }
    assert_eq!(
        call_with_args(&mut runtime, &mut host, b"PostMessage", &args),
        1
    );
    assert!(
        runtime
            .win16
            .as_ref()
            .unwrap()
            .posted_dde_data_matches(SERVER, CLIENT, ITEM, ID)
    );
    assert_eq!(call(&mut runtime, &mut host, b"GetMessage", far), 1);
    let state = runtime.win16.as_ref().unwrap();
    assert!(!state.posted_dde_data_matches(SERVER, CLIENT, ITEM, ID));
    assert_eq!(state.global_handles, original_globals);
}

#[test]
fn public_request_ack_negative_reply_keeps_original_item_across_failed_post() {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], b"RQREPLY.NE").unwrap();
    let far = u32::from(runtime.cpu.regs.ss) << 16 | 0x40;
    let state = runtime.win16.as_mut().unwrap();
    let client = state.map_window_handle(CLIENT, false).unwrap();
    let server = state.map_window_handle(SERVER, true).unwrap();
    let mut host = queue(0);
    host.message.window = Some(SERVER);
    host.message.message = crate::WM_DDE_REQUEST;
    host.message.l_param = Win16MessageParam::DdeRequest {
        peer: CLIENT,
        item: ITEM,
        format: 1,
        receipt: ID,
        native_removed: true,
    };
    assert_eq!(call(&mut runtime, &mut host, b"GetMessage", far), 1);
    let operations = host.operations;
    let replacement = ITEM + 1;
    assert_eq!(
        post(&mut runtime, &mut host, client, server, replacement, 0x8000),
        0
    );
    assert_eq!(host.operations, operations);
    host.fail_next_ack = true;
    assert_eq!(
        post(&mut runtime, &mut host, client, server, replacement, 0x401e),
        0
    );
    assert_eq!(
        post(&mut runtime, &mut host, client, server, replacement, 0x401e),
        1
    );
    assert_eq!(
        host.dispatched.take().unwrap().l_param,
        Win16MessageParam::DdeRequestAck {
            peer: SERVER,
            item: replacement,
            original_item: ITEM,
            status: 0x401e,
            transfer: ID,
        }
    );
    assert_eq!(post(&mut runtime, &mut host, client, server, ITEM, 0), 0);
    assert_eq!(host.operations, operations + 2);
}

#[test]
fn public_request_ack_requester_observes_returned_atom_and_consumes_only_one_reply() {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], b"RQCLIENT.NE").unwrap();
    let far = u32::from(runtime.cpu.regs.ss) << 16 | 0x40;
    let state = runtime.win16.as_mut().unwrap();
    let client = state.map_window_handle(CLIENT, true).unwrap();
    let server = state.map_window_handle(SERVER, false).unwrap();
    let mut host = queue(0);
    let status = 0x40d1;
    let replacement = ITEM + 3;
    host.message.l_param = Win16MessageParam::DdeRequestAck {
        peer: SERVER,
        item: replacement,
        original_item: ITEM,
        status,
        transfer: ID,
    };
    let args: Vec<_> = [1, ITEM, client, crate::WM_DDE_REQUEST, server]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect();
    assert_eq!(
        call_with_args(&mut runtime, &mut host, b"PostMessage", &args),
        1
    );
    assert!(
        runtime
            .win16
            .as_ref()
            .unwrap()
            .posted_dde_request_matches(CLIENT, SERVER, ITEM, ID)
    );
    for name in [b"PeekMessage".as_slice(), b"PeekMessage", b"GetMessage"] {
        assert_eq!(call(&mut runtime, &mut host, name, far), 1);
        let state = runtime.win16.as_ref().unwrap();
        let mut bytes = [0; Msg16::SIZE];
        state
            .selectors
            .read(
                &runtime.memory,
                state.selectors.pointer_from_far(far).unwrap(),
                &mut bytes,
            )
            .unwrap();
        let msg = Msg16::decode(&bytes);
        assert_eq!(
            (msg.hwnd, msg.w_param, msg.message, msg.l_param),
            (
                client,
                server,
                WM_DDE_ACK,
                u32::from(replacement) << 16 | u32::from(status)
            )
        );
        assert!(!state.posted_dde_request_matches(CLIENT, SERVER, ITEM, ID));
        assert_eq!(
            state.public_dde_item_ack_for_dispatch(&msg),
            Some(host.message.l_param)
        );
    }
    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 17);
    assert_eq!(
        host.dispatched.take().unwrap().l_param,
        host.message.l_param
    );
}

#[test]
fn public_unadvise_ack_server_checks_wildcard_and_commits_only_successful_post() {
    for (item, actual, status) in [
        (0, 0, 0x80e5),
        (0, 0, 0x4017),
        (ITEM, ITEM + 1, 0x805a),
        (41, 41, 0x4042),
    ] {
        let mut runtime = Runtime::load(&tiny_ne_executable(), &[], b"UNADVSRV.NE").unwrap();
        let far = u32::from(runtime.cpu.regs.ss) << 16 | 0x40;
        let state = runtime.win16.as_mut().unwrap();
        let client = state.map_window_handle(CLIENT, false).unwrap();
        let server = state.map_window_handle(SERVER, true).unwrap();
        let mut host = queue(0);
        host.message.window = Some(SERVER);
        host.message.message = crate::WM_DDE_UNADVISE;
        host.message.l_param = Win16MessageParam::DdeUnadvise {
            peer: CLIENT,
            item,
            format: 0xfff0,
            receipt: ID,
            native_removed: true,
        };
        assert_eq!(call(&mut runtime, &mut host, b"GetMessage", far), 1);
        let operations = host.operations;
        let wrong = if item == 0 { 41 } else { 0 };
        assert_eq!(
            post(&mut runtime, &mut host, client, server, wrong, status),
            0
        );
        assert_eq!(host.operations, operations);
        host.fail_next_ack = true;
        assert_eq!(
            post(&mut runtime, &mut host, client, server, actual, status),
            0
        );
        assert_eq!(
            post(&mut runtime, &mut host, client, server, actual, status),
            1
        );
        assert_eq!(
            host.dispatched.take().unwrap().l_param,
            Win16MessageParam::DdeUnadviseAck {
                peer: SERVER,
                item: actual,
                original_item: item,
                status,
                transfer: ID,
            }
        );
        assert_eq!(
            post(&mut runtime, &mut host, client, server, item, status),
            0
        );
        assert_eq!(host.operations, operations + 2);
    }
}

#[test]
fn public_unadvise_ack_client_gets_actual_status_and_atom_with_one_settlement() {
    for (original, item, status) in [(0, 0, 0x8019u16), (0, 0, 0x400f), (ITEM, ITEM + 3, 0x8007)] {
        let mut runtime = Runtime::load(&tiny_ne_executable(), &[], b"UNADVCLI.NE").unwrap();
        let far = u32::from(runtime.cpu.regs.ss) << 16 | 0x40;
        let state = runtime.win16.as_mut().unwrap();
        let client = state.map_window_handle(CLIENT, true).unwrap();
        let server = state.map_window_handle(SERVER, false).unwrap();
        let mut host = queue(0);
        host.message.l_param = Win16MessageParam::DdeUnadviseAck {
            peer: SERVER,
            item,
            status,
            transfer: ID,
            original_item: original,
        };
        let args: Vec<_> = [0xfff0, original, client, crate::WM_DDE_UNADVISE, server]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(
            call_with_args(&mut runtime, &mut host, b"PostMessage", &args),
            1
        );
        assert!(
            runtime
                .win16
                .as_ref()
                .unwrap()
                .posted_dde_unadvise_matches(CLIENT, SERVER, original, ID)
        );
        for name in [b"PeekMessage".as_slice(), b"PeekMessage", b"GetMessage"] {
            assert_eq!(call(&mut runtime, &mut host, name, far), 1);
            let state = runtime.win16.as_ref().unwrap();
            assert!(!state.posted_dde_unadvise_matches(CLIENT, SERVER, original, ID));
            let mut bytes = [0; Msg16::SIZE];
            state
                .selectors
                .read(
                    &runtime.memory,
                    state.selectors.pointer_from_far(far).unwrap(),
                    &mut bytes,
                )
                .unwrap();
            let msg = Msg16::decode(&bytes);
            assert_eq!(
                (msg.hwnd, msg.w_param, msg.message, msg.l_param),
                (
                    client,
                    server,
                    WM_DDE_ACK,
                    u32::from(item) << 16 | u32::from(status)
                )
            );
            assert_eq!(
                state.public_dde_item_ack_for_dispatch(&msg),
                Some(host.message.l_param)
            );
        }
        assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 17);
    }
}

#[test]
fn public_unadvise_ack_identical_to_prior_advise_ack_dispatches_both_to_guest() {
    use super::dde_data_receive_tests::read;
    use super::dde_request_receive_tests::run_window_proc;

    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], b"ACKS.NE").unwrap();
    let far = u32::from(runtime.cpu.regs.ds) << 16 | 0x10;
    let state = runtime.win16.as_mut().unwrap();
    let client = state.map_window_handle(CLIENT, true).unwrap();
    let server = state.map_window_handle(SERVER, false).unwrap();
    let options = state
        .global_alloc_with_caller(
            GMEM_DDESHARE | GMEM_MOVEABLE | GMEM_ZEROINIT,
            4,
            runtime.cpu.regs.cs,
            &mut runtime.memory,
            &mut NoHost,
        )
        .unwrap();
    let token = Win16ClassicDdeGuestGlobal {
        owner: state.tasks.current().unwrap(),
        handle: options,
        generation: state.global_handles[&options].generation(),
    };
    state
        .posted_dde_advises
        .record(CLIENT, SERVER, ITEM, token, ID)
        .unwrap();
    let mut host = queue(0x8000);
    let first = read(&mut runtime, &mut host, far, true);
    run_window_proc(&mut runtime, &mut host, far, first, |_| {});

    host.removed = false;
    host.message.l_param = Win16MessageParam::DdeUnadviseAck {
        peer: SERVER,
        item: ITEM,
        status: 0x8000,
        transfer: Transfer(72),
        original_item: ITEM,
    };
    let args: Vec<_> = [0xfff0, ITEM, client, crate::WM_DDE_UNADVISE, server]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect();
    assert_eq!(
        call_with_args(&mut runtime, &mut host, b"PostMessage", &args),
        1
    );
    assert_eq!(read(&mut runtime, &mut host, far, false), first);
    let second = read(&mut runtime, &mut host, far, true);
    assert_eq!(first, second);
    run_window_proc(&mut runtime, &mut host, far, second, |_| {});

    let state = runtime.win16.as_mut().unwrap();
    assert!(state.public_dde_item_ack_for_dispatch(&second).is_none());
    assert!(!state.can_dispatch_dde_item_ack_to_guest(&Msg16 {
        time: second.time + 1,
        ..second
    }));
    state.window_procedures.remove(&client);
    let calls = host.operations;
    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
    assert_eq!(host.operations, calls);
}

#[test]
fn public_poke_ack_retires_only_positive_released_source_and_echoes_the_reply_atom() {
    use super::dde_data_receive_tests::read;

    for release in [false, true] {
        for status in [0x80f1u16, 0x401e] {
            let mut runtime = Runtime::load(&tiny_ne_executable(), &[], b"POKEACK.NE").unwrap();
            let far = u32::from(runtime.cpu.regs.ss) << 16 | 0x40;
            let state = runtime.win16.as_mut().unwrap();
            let client = state.map_window_handle(CLIENT, true).unwrap();
            let server = state.map_window_handle(SERVER, false).unwrap();
            let handle = state
                .global_alloc_with_caller(
                    GMEM_MOVEABLE | GMEM_DDESHARE,
                    6,
                    runtime.cpu.regs.cs,
                    &mut runtime.memory,
                    &mut NoHost,
                )
                .unwrap();
            assert_ne!(handle, 0);
            let addr = state.global_lock(handle, &runtime.memory).unwrap();
            let pointer = state.selectors.pointer_from_far(addr).unwrap();
            state
                .write_text_bytes(
                    &mut runtime.memory,
                    pointer,
                    &[0, if release { 0x20 } else { 0 }, 1, 0, b'X', 0],
                )
                .unwrap();
            state.global_unlock(handle).unwrap();
            let mut host = queue(status);
            let reply_item = ITEM + 1;
            host.message.l_param = Win16MessageParam::DdePokeAck {
                peer: SERVER,
                item: reply_item,
                original_item: ITEM,
                status,
                transfer: ID,
            };
            let args: Vec<_> = [handle, ITEM, client, crate::WM_DDE_POKE, server]
                .into_iter()
                .flat_map(u16::to_le_bytes)
                .collect();
            assert_eq!(
                call_with_args(&mut runtime, &mut host, b"PostMessage", &args),
                1
            );
            assert!(
                runtime
                    .win16
                    .as_ref()
                    .unwrap()
                    .posted_dde_poke_matches(CLIENT, SERVER, ITEM, ID)
            );
            let first = read(&mut runtime, &mut host, far, false);
            assert_eq!(
                (first.hwnd, first.w_param, first.message, first.l_param),
                (
                    client,
                    server,
                    WM_DDE_ACK,
                    u32::from(reply_item) << 16 | u32::from(status)
                )
            );
            assert_eq!(read(&mut runtime, &mut host, far, false), first);
            assert_eq!(read(&mut runtime, &mut host, far, true), first);
            let state = runtime.win16.as_ref().unwrap();
            assert!(!state.posted_dde_poke_matches(CLIENT, SERVER, ITEM, ID));
            assert_eq!(
                state.global_handles.contains_key(&handle),
                !release || status & 0x8000 == 0
            );
            assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 17);
            assert_eq!(
                host.dispatched.as_ref().unwrap().l_param,
                host.message.l_param
            );
        }
    }
}

#[test]
fn public_poke_ack_receiver_retries_failed_post_but_cannot_rearm_a_completed_item() {
    use super::dde_data_receive_tests::read;

    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], b"POKESVR.NE").unwrap();
    let far = u32::from(runtime.cpu.regs.ss) << 16 | 0x40;
    let state = runtime.win16.as_mut().unwrap();
    let server = state.map_window_handle(SERVER, true).unwrap();
    let mut host = queue(0);
    host.message.window = Some(SERVER);
    host.message.message = crate::WM_DDE_POKE;
    host.message.l_param = Win16MessageParam::DdePoke {
        peer: CLIENT,
        item: ITEM,
        receipt: ID,
    };
    host.data = Some(vec![0, 0x20, 1, 0, b'X', 0]);
    let msg = read(&mut runtime, &mut host, far, false);
    let client = msg.w_param;
    let reply_item = ITEM + 1;
    host.fail_next_ack = true;
    assert_eq!(
        post(&mut runtime, &mut host, client, server, reply_item, 0x40ec),
        0
    );
    let expected = Win16MessageParam::DdePokeAck {
        peer: SERVER,
        item: reply_item,
        original_item: ITEM,
        status: 0x40ec,
        transfer: ID,
    };
    assert_eq!(host.dispatched.take().unwrap().l_param, expected);
    assert_eq!(
        post(&mut runtime, &mut host, client, server, reply_item, 0x40ec),
        1
    );
    assert_eq!(host.dispatched.take().unwrap().l_param, expected);
    assert_eq!(read(&mut runtime, &mut host, far, true), msg);
    let ops = host.operations;
    assert_eq!(
        post(&mut runtime, &mut host, client, server, ITEM, 0x8000),
        0
    );
    assert_eq!(host.operations, ops);
}

#[test]
fn public_poke_ack_rejects_equal_numeric_transfers_from_two_families() {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], b"POKEROUT.NE").unwrap();
    let state = runtime.win16.as_mut().unwrap();
    let server = state.map_window_handle(SERVER, true).unwrap();
    let client = state.map_window_handle(CLIENT, false).unwrap();
    state.observe_public_dde_poke_for_ack(SERVER, CLIENT, ITEM, ID);
    state.observe_public_dde_advise_for_ack(SERVER, CLIENT, ITEM, ID);
    let mut host = queue(0);
    for status in [0x8000, 0x4065] {
        assert_eq!(
            post(&mut runtime, &mut host, client, server, ITEM, status),
            0
        );
    }
    assert_eq!(host.operations, 0);
    let accepted = crate::Win16DdeItemAckKind::Poke { original_item: 19 };
    assert!(accepted.accepts_fields(19, 0x4088));
    assert!(!accepted.accepts_fields(20, 0x8000));
    assert!(!accepted.accepts_fields(0, 0x8000));
}
