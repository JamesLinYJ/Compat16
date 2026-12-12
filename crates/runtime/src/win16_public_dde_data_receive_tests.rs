use super::*;
use crate::win16_runtime::{CallbackFrameId, test_support::NoHost, windows::WindowProcedure};
use crate::{WM_DDE_DATA, Win16ClassicDdeTransferId as Id};
use win16_abi::global::GMEM_MOVEABLE;

const CLIENT: Win16HostWindow = Win16HostWindow(0x1000_1234);
const SERVER: Win16HostWindow = Win16HostWindow(0x2000_1234);
const RECEIPT: Id = Id(14);

fn setup(bytes: Option<Vec<u8>>) -> (Runtime, QueueHost, u32) {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], b"SHOWDATA.EXE").unwrap();
    runtime
        .win16
        .as_mut()
        .unwrap()
        .map_window_handle(CLIENT, true)
        .unwrap();
    let far = (u32::from(runtime.cpu.regs.ds) << 16) | 0x10;
    let host = QueueHost {
        request: None,
        acknowledge_notification: false,
        data: bytes,
        fail_next_ack: false,
        removed: false,
        retirement: None,
        operations: 0,
        dispatched: None,
        message: Win16HostQueuedMessage {
            source: Win16MessageSource::NativeQueue,
            window: Some(CLIENT),
            message: WM_DDE_DATA,
            w_param: 0,
            l_param: Win16MessageParam::DdeData {
                peer: SERVER,
                item: 42,
                receipt: RECEIPT,
            },
            time: 0x12345678,
            point: Win16HostPoint { x: -7, y: 9 },
        },
    };
    (runtime, host, far)
}

pub(super) fn read(runtime: &mut Runtime, host: &mut QueueHost, far: u32, remove: bool) -> Msg16 {
    let name = if remove {
        b"GetMessage".as_slice()
    } else {
        b"PeekMessage".as_slice()
    };
    assert_eq!(call(runtime, host, name, far), 1);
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
    Msg16::decode(&bytes)
}

pub(super) fn start_dispatch(
    runtime: &mut Runtime,
    host: &mut QueueHost,
    msg: Msg16,
) -> CallbackFrameId {
    let state = runtime.win16.as_mut().unwrap();
    state.window_procedures.insert(
        msg.hwnd,
        WindowProcedure {
            address: u32::from(runtime.cpu.regs.cs) << 16 | u32::from(runtime.cpu.regs.ip()),
            class: crate::Win16HostClass(4),
            instance: runtime.cpu.regs.ds,
        },
    );
    state.window_dispatch_context = Some(runtime.cpu.capture_context());
    let pc = (runtime.cpu.regs.cs, 0x12, u32::from(runtime.cpu.regs.sp()));
    let before = host.operations;
    state
        .begin_dispatch_message(&mut runtime.cpu.regs, &mut runtime.memory, host, msg, pc)
        .unwrap();
    assert_eq!(host.operations, before);
    let frame = state.window_callbacks.last().unwrap();
    assert_eq!(
        (
            frame.payload.message,
            frame.payload.w_param,
            frame.payload.l_param
        ),
        (msg.message, msg.w_param, msg.l_param)
    );
    frame.callback_id
}

pub(super) fn finish_dispatch(
    runtime: &mut Runtime,
    host: &mut QueueHost,
    callback: CallbackFrameId,
) {
    let state = runtime.win16.as_mut().unwrap();
    let frame = state.window_callbacks.last().unwrap();
    assert_eq!(frame.callback_id, callback);
    runtime.cpu.regs.ss = frame.saved.ss;
    runtime.cpu.regs.set_sp(frame.saved.sp());
    runtime.cpu.regs.set_ip(0);
    state
        .finish_window_callback(&mut runtime.cpu.regs, &mut runtime.memory, host)
        .unwrap();
    assert!(state.window_callbacks.is_empty());
}

#[test]
fn public_dde_data_receive_warm_notification_preserves_item_and_allocates_no_global() {
    let (mut runtime, mut host, far) = setup(None);
    let count = runtime.win16.as_ref().unwrap().global_handles.len();
    let msg = read(&mut runtime, &mut host, far, false);
    assert_eq!(read(&mut runtime, &mut host, far, false), msg);
    assert_eq!(read(&mut runtime, &mut host, far, true), msg);
    assert_eq!(msg.l_param, 42 << 16);
    assert_eq!(call(&mut runtime, &mut host, b"TranslateMessage", far), 0);
    let state = runtime.win16.as_ref().unwrap();
    assert_eq!(state.global_handles.len(), count);
    assert!(
        state
            .public_dde_item_ack_post(msg.w_param, msg.hwnd, 42 << 16 | 0x8000)
            .is_none()
    );
    let callback = start_dispatch(&mut runtime, &mut host, msg);
    finish_dispatch(&mut runtime, &mut host, callback);
    assert_eq!(runtime.win16.as_ref().unwrap().global_handles.len(), count);
}

#[test]
fn public_dde_data_receive_ack_during_callback_preserves_bytes_until_return_for_all_release_polarities()
 {
    for release in [false, true] {
        for positive in [false, true] {
            let flags: u16 = 0x9011 | if release { 0x2000 } else { 0 };
            let mut bytes = Vec::from(flags.to_le_bytes());
            bytes.extend_from_slice(&[1, 0, b'7', 0, 0xf3]);
            let (mut runtime, mut host, far) = setup(Some(bytes.clone()));
            let msg = read(&mut runtime, &mut host, far, false);
            assert_eq!(read(&mut runtime, &mut host, far, true), msg);
            let handle = msg.l_param as u16;
            let callback = start_dispatch(&mut runtime, &mut host, msg);
            let state = runtime.win16.as_mut().unwrap();
            let original = state.global_handles[&handle];
            let call = state.public_dde_item_ack_post(msg.w_param, msg.hwnd, 42 << 16 | 0x8000);
            assert!(matches!(
                call,
                Some(crate::Win16MessageCall::PostMessage {
                    l_param: Win16MessageParam::DdeDataAck {
                        peer: CLIENT,
                        item: 42,
                        transfer: RECEIPT,
                        ..
                    },
                    ..
                })
            ));
            state.retire_received_dde_data(RECEIPT, positive).unwrap();
            assert_eq!(
                state.copy_global_bytes(handle, &runtime.memory).unwrap(),
                Some(bytes)
            );
            finish_dispatch(&mut runtime, &mut host, callback);
            let state = runtime.win16.as_mut().unwrap();
            if release && positive {
                assert_eq!(state.global_handles.get(&handle), Some(&original));
                assert_eq!(state.global_free(handle).unwrap(), 0);
            } else {
                assert!(!state.global_handles.contains_key(&handle));
            }
        }
    }
}

#[test]
fn public_dde_data_receive_free_during_preview_keeps_word_through_remove_and_excludes_reuse() {
    let (mut runtime, mut host, far) = setup(Some(vec![0, 0x20, 7, 0, b'x', 0, 0xfe]));
    let msg = read(&mut runtime, &mut host, far, false);
    let handle = msg.l_param as u16;
    let state = runtime.win16.as_mut().unwrap();
    let old = state.global_handles[&handle];
    assert_eq!(state.global_free(handle).unwrap(), handle);
    assert_eq!(read(&mut runtime, &mut host, far, false), msg);
    assert_eq!(read(&mut runtime, &mut host, far, true), msg);
    let state = runtime.win16.as_mut().unwrap();
    assert!(!state.global_handles.contains_key(&handle));
    let reused = state
        .global_alloc_with_context(GMEM_MOVEABLE, 7, None, &mut runtime.memory, &mut NoHost)
        .unwrap();
    assert_eq!(reused, handle);
    assert_ne!(state.global_handles[&handle], old);
    let before = host.operations;
    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
    assert_eq!(before, host.operations);
    assert_eq!(
        runtime.win16.as_mut().unwrap().global_free(reused).unwrap(),
        0
    );
}

#[test]
fn public_dde_data_receive_no_ack_borrowed_copy_lives_until_processing_finishes() {
    let bytes = vec![0x0f, 0x10, 6, 0, 0xde, 0xad]; // CF_TIFF is an inline byte stream.
    let (mut runtime, mut host, far) = setup(Some(bytes.clone()));
    let msg = read(&mut runtime, &mut host, far, true);
    let callback = start_dispatch(&mut runtime, &mut host, msg);
    let state = runtime.win16.as_mut().unwrap();
    assert!(
        state
            .public_dde_item_ack_post(msg.w_param, msg.hwnd, 42 << 16)
            .is_none()
    );
    let handle = msg.l_param as u16;
    assert_eq!(
        state.copy_global_bytes(handle, &runtime.memory).unwrap(),
        Some(bytes)
    );
    finish_dispatch(&mut runtime, &mut host, callback);
    let state = runtime.win16.as_mut().unwrap();
    assert!(!state.global_handles.contains_key(&handle));
}

#[test]
fn public_dde_data_receive_proven_warm_subscription_can_post_a_data_ack_without_an_allocation() {
    let (mut runtime, mut host, far) = setup(None);
    host.acknowledge_notification = true;
    let initial = runtime.win16.as_ref().unwrap().global_handles.len();
    let msg = read(&mut runtime, &mut host, far, true);
    assert_eq!(msg.l_param, 42 << 16);
    let mut args = Vec::from(((42u32 << 16) | 0x8105).to_le_bytes());
    args.extend_from_slice(&msg.hwnd.to_le_bytes());
    args.extend_from_slice(&crate::WM_DDE_ACK.to_le_bytes());
    args.extend_from_slice(&msg.w_param.to_le_bytes());
    assert_eq!(
        call_with_args(&mut runtime, &mut host, b"PostMessage", &args),
        1
    );
    let posted = host.dispatched.take().unwrap();
    assert_eq!(posted.window, Some(SERVER));
    assert!(matches!(
        posted.l_param,
        Win16MessageParam::DdeDataAck {
            peer: CLIENT,
            item: 42,
            status: 0x8105,
            transfer: RECEIPT
        }
    ));
    assert_eq!(
        call_with_args(&mut runtime, &mut host, b"PostMessage", &args),
        0
    );
    assert_eq!(
        runtime.win16.as_ref().unwrap().global_handles.len(),
        initial
    );
}

#[test]
fn public_dde_data_native_dispatch_requires_exact_removed_response_and_retires_shadow_after_zero_return()
 {
    let original = [0, 0xb0, 1, 0, b'7', 0]; // response, release, acknowledgment requested
    let (mut runtime, mut host, far) = setup(Some(original.to_vec()));
    let request = crate::Win16DdeRequestMatch {
        transfer: Id(71),
        original_item: 42,
    };
    let state = runtime.win16.as_mut().unwrap();
    state
        .posted_dde_requests
        .record(
            crate::win16_host_message_calls::DdeScalarPost::Request,
            state.tasks.current().unwrap(),
            CLIENT,
            SERVER,
            42,
            1,
            request.transfer,
        )
        .unwrap();
    host.request = Some(request);
    // The Win16 MSG sees signed WORDs. The host restores the original native
    // coordinates only after matching this narrowed pair against its receipt.
    host.message.point = Win16HostPoint {
        x: 65543,
        y: -32769,
    };
    let preview = read(&mut runtime, &mut host, far, false);
    let before = host.operations;
    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
    assert_eq!(host.operations, before);
    let msg = read(&mut runtime, &mut host, far, true);
    assert_eq!(preview, msg);
    assert_eq!((msg.pt.x, msg.pt.y), (7, 32767));
    let handle = msg.l_param as u16;
    let state = runtime.win16.as_mut().unwrap();
    assert!(!state.posted_dde_request_matches(CLIENT, SERVER, 42, request.transfer));
    let saved = state.global_handles[&handle];
    let change = state.global_lock(handle, &runtime.memory).unwrap();
    let ptr = state.selectors.pointer_from_far(change).unwrap();
    state
        .write_text_bytes(&mut runtime.memory, ptr, &[0, 0xb0, 1, 0, b'8', 0])
        .unwrap();
    state.global_unlock(handle).unwrap();
    let before = host.operations;
    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
    assert_eq!(host.operations, before);
    runtime
        .win16
        .as_mut()
        .unwrap()
        .write_text_bytes(&mut runtime.memory, ptr, &original)
        .unwrap();

    host.fail_next_ack = true;
    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
    assert_eq!(host.operations, before + 1);
    let state = runtime.win16.as_ref().unwrap();
    assert_eq!(state.global_handles.get(&handle), Some(&saved));
    assert!(
        state
            .public_dde_item_ack_post(msg.w_param, msg.hwnd, 42 << 16 | 0x8000)
            .is_some()
    );

    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
    assert_eq!(host.operations, before + 2);
    let sent = host.dispatched.unwrap();
    assert_eq!(sent.source, Win16MessageSource::GuestMessage);
    assert_eq!(sent.window, Some(CLIENT));
    assert_eq!(sent.point, Win16HostPoint { x: 7, y: 32767 });
    assert_eq!(sent.l_param, host.message.l_param);
    let state = runtime.win16.as_ref().unwrap();
    assert!(!state.global_handles.contains_key(&handle));
    assert!(
        state
            .public_dde_item_ack_post(msg.w_param, msg.hwnd, 42 << 16 | 0x8000)
            .is_none()
    );
    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
    assert_eq!(host.operations, before + 2);
}

#[test]
fn public_dde_data_native_dispatch_warm_receipt_is_one_shot_and_forwards_without_guest_global() {
    let (mut runtime, mut host, far) = setup(None);
    host.acknowledge_notification = true;
    let count = runtime.win16.as_ref().unwrap().global_handles.len();
    let msg = read(&mut runtime, &mut host, far, true);
    assert_eq!(msg.l_param, 42 << 16);
    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
    assert_eq!(host.dispatched.unwrap().l_param, host.message.l_param);
    let state = runtime.win16.as_ref().unwrap();
    assert_eq!(state.global_handles.len(), count);
    assert!(
        state
            .public_dde_item_ack_post(msg.w_param, msg.hwnd, 42 << 16 | 0x8000)
            .is_none()
    );
    let before = host.operations;
    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
    assert_eq!(host.operations, before);
}

#[test]
fn public_dde_data_identical_removed_warm_notifications_each_reach_guest_proc_without_selecting_an_ack()
 {
    for acknowledges in [false, true] {
        let (mut runtime, mut host, far) = setup(None);
        host.acknowledge_notification = acknowledges;
        let msg = read(&mut runtime, &mut host, far, true);
        host.removed = false;
        let Win16MessageParam::DdeData { receipt, .. } = &mut host.message.l_param else {
            unreachable!()
        };
        receipt.0 += 1;
        assert_eq!(read(&mut runtime, &mut host, far, true), msg);
        let calls = host.operations;
        // Native dispatch needs one actual envelope. Two matches cannot identify it.
        assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
        assert_eq!(host.operations, calls);
        for callback in 0..2 {
            if callback == 1 {
                runtime
                    .win16
                    .as_mut()
                    .unwrap()
                    .window_procedures
                    .remove(&msg.hwnd);
                assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
                assert_eq!(host.operations, calls);
            }
            super::dde_request_receive_tests::run_window_proc(
                &mut runtime,
                &mut host,
                far,
                msg,
                |state| {
                    assert!(
                        state
                            .public_dde_item_ack_post(msg.w_param, msg.hwnd, msg.l_param | 0x8000)
                            .is_none()
                    );
                },
            );
        }
        assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
        assert_eq!(host.operations, calls);
    }
}

#[path = "win16_public_dde_poke_receive_tests.rs"]
mod poke_tests;
