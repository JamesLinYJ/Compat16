use super::super::dde_request_receive_tests::ack;
use super::*;

fn incoming(release: bool) -> (Runtime, QueueHost, u32, Vec<u8>) {
    // The unused DDEPOKE bits are opaque. In particular bit 15 does not
    // mean fAckReq; POKE is acknowledged even when that bit is clear.
    let bytes = vec![0x53, if release { 0x20 } else { 0 }, 1, 0, b'7', 0, 0xcd];
    let (runtime, host, far) = incoming_block(bytes.clone());
    (runtime, host, far, bytes)
}

fn incoming_block(bytes: Vec<u8>) -> (Runtime, QueueHost, u32) {
    let (runtime, mut host, far) = setup(Some(bytes));
    host.message.message = crate::WM_DDE_POKE;
    host.message.l_param = Win16MessageParam::DdePoke {
        peer: SERVER,
        item: 42,
        receipt: RECEIPT,
    };
    (runtime, host, far)
}

#[test]
fn public_dde_poke_receive_ack_result_and_release_control_the_private_copy() {
    for release in [false, true] {
        for status in [0x4007, 0x8009] {
            let (mut runtime, mut host, far, bytes) = incoming(release);
            let before = runtime.win16.as_ref().unwrap().global_handles.len();
            let msg = read(&mut runtime, &mut host, far, false);
            assert_eq!(msg.message, crate::WM_DDE_POKE);
            assert_eq!(msg.l_param >> 16, 42);
            let handle = msg.l_param as u16;
            let state = runtime.win16.as_mut().unwrap();
            let original = state.global_handles[&handle];
            assert_eq!(state.global_handles.len(), before + 1);
            assert_eq!(
                state.copy_global_bytes(handle, &runtime.memory).unwrap(),
                Some(bytes.clone())
            );
            assert_ne!(
                state.heap.info(original).unwrap().allocation_flags
                    & win16_abi::global::GMEM_DDESHARE,
                0
            );
            assert_eq!(read(&mut runtime, &mut host, far, false), msg);
            assert_eq!(read(&mut runtime, &mut host, far, true), msg);
            let callback = start_dispatch(&mut runtime, &mut host, msg);
            host.fail_next_ack = true;
            assert_eq!(ack(&mut runtime, &mut host, msg, status), 0);
            assert_eq!(ack(&mut runtime, &mut host, msg, status), 1);
            assert_eq!(ack(&mut runtime, &mut host, msg, status), 0);
            assert_eq!(
                runtime
                    .win16
                    .as_mut()
                    .unwrap()
                    .copy_global_bytes(handle, &runtime.memory)
                    .unwrap(),
                Some(bytes)
            );
            finish_dispatch(&mut runtime, &mut host, callback);
            let state = runtime.win16.as_mut().unwrap();
            if release && status & 0x8000 != 0 {
                assert_eq!(state.global_handles.get(&handle), Some(&original));
                assert_eq!(state.global_free(handle).unwrap(), 0);
            }
            assert_eq!(state.global_handles.len(), before);
        }
    }
}

#[test]
fn public_dde_poke_receive_preserves_inline_bytes_on_peek_remove_and_ack() {
    for format in [4u16, 5, 6, 7, 11, 12] {
        let value = if format == 7 {
            [0x82, 0, 0xff]
        } else {
            [0x82, 0xfe, 0xff]
        };
        for (release, status) in [(false, 0x8000), (true, 0x4000), (true, 0x8000)] {
            let mut bytes = vec![0x53, if release { 0x20 } else { 0 }];
            bytes.extend_from_slice(&format.to_le_bytes());
            bytes.extend_from_slice(&value);
            let (mut runtime, mut host, far) = incoming_block(bytes.clone());
            let msg = read(&mut runtime, &mut host, far, false);
            assert_eq!(read(&mut runtime, &mut host, far, false), msg);
            assert_eq!(read(&mut runtime, &mut host, far, true), msg);
            let handle = msg.l_param as u16;
            let state = runtime.win16.as_mut().unwrap();
            assert_eq!(
                state
                    .copy_global_bytes(handle, &runtime.memory)
                    .unwrap()
                    .as_deref(),
                Some(bytes.as_slice())
            );
            assert_eq!(ack(&mut runtime, &mut host, msg, status), 1);
            let state = runtime.win16.as_mut().unwrap();
            let remaining = state.copy_global_bytes(handle, &runtime.memory).unwrap();
            assert_eq!(remaining, (release && status == 0x8000).then_some(bytes));
            if remaining.is_some() {
                assert_eq!(state.global_free(handle).unwrap(), 0);
            }
        }
    }
}

#[test]
fn public_dde_poke_receive_rejects_unterminated_oem_and_nested_handles_before_allocation() {
    for bytes in [vec![0, 0, 7, 0, 0x82], vec![0, 0, 2, 0, 0x24, 0]] {
        let (mut runtime, mut host, far) = incoming_block(bytes);
        let before = runtime.win16.as_ref().unwrap().global_handles.len();
        let mut args = vec![0; 8]; // PM_NOREMOVE, unfiltered
        args.extend_from_slice(&far.to_le_bytes());
        assert!(try_call_with_args(&mut runtime, &mut host, b"PeekMessage", &args).is_err());
        assert_eq!(runtime.win16.as_ref().unwrap().global_handles.len(), before);
        assert!(!host.removed);
    }
}

#[test]
fn public_dde_poke_receive_early_ack_keeps_the_actual_remove_readable() {
    let (mut runtime, mut host, far, bytes) = incoming(false);
    let first = read(&mut runtime, &mut host, far, false);
    let handle = first.l_param as u16;
    assert_eq!(ack(&mut runtime, &mut host, first, 0x4000), 1);
    assert_eq!(read(&mut runtime, &mut host, far, false), first);
    assert_eq!(read(&mut runtime, &mut host, far, true), first);
    assert_eq!(
        runtime
            .win16
            .as_mut()
            .unwrap()
            .copy_global_bytes(handle, &runtime.memory)
            .unwrap(),
        Some(bytes.clone())
    );
    // A different item can reuse the plain WORD only after the application
    // has entered its next queue read. The old receipt is then exhausted.
    let previous = runtime.win16.as_ref().unwrap().global_handles[&handle];
    host.removed = false; // the previous queue entry was consumed
    host.message.l_param = Win16MessageParam::DdePoke {
        peer: SERVER,
        item: 43,
        receipt: Id(15),
    };
    let second = read(&mut runtime, &mut host, far, true);
    let state = runtime.win16.as_mut().unwrap();
    assert_ne!(state.global_handles.get(&handle), Some(&previous));
    assert_eq!(ack(&mut runtime, &mut host, second, 0x8000), 1);
    assert!(
        !runtime
            .win16
            .as_ref()
            .unwrap()
            .global_handles
            .contains_key(&(second.l_param as u16))
    );
}

#[test]
fn public_dde_poke_receive_native_dispatch_requires_unmodified_bytes_and_one_removal() {
    let (mut runtime, mut host, far, bytes) = incoming(true);
    let msg = read(&mut runtime, &mut host, far, false);
    let handle = msg.l_param as u16;
    let before = host.operations;
    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
    assert_eq!(host.operations, before);
    assert_eq!(read(&mut runtime, &mut host, far, true), msg);
    let state = runtime.win16.as_mut().unwrap();
    let locked = state.global_lock(handle, &runtime.memory).unwrap();
    let address = state.selectors.pointer_from_far(locked).unwrap();
    state.global_unlock(handle).unwrap();
    let mut edited = bytes.clone();
    edited[4] = b'8';
    state
        .write_text_bytes(&mut runtime.memory, address, &edited)
        .unwrap();
    let before = host.operations;
    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
    assert_eq!(host.operations, before);
    runtime
        .win16
        .as_mut()
        .unwrap()
        .write_text_bytes(&mut runtime.memory, address, &bytes)
        .unwrap();
    host.fail_next_ack = true;
    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
    assert_eq!(host.operations, before + 1);
    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
    assert_eq!(host.operations, before + 2);
    assert_eq!(host.dispatched.unwrap().l_param, host.message.l_param);
    assert!(
        !runtime
            .win16
            .as_ref()
            .unwrap()
            .global_handles
            .contains_key(&handle)
    );
    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
    assert_eq!(host.operations, before + 2);
}

#[test]
fn public_dde_poke_receive_uses_separate_data_and_poke_receipt_namespaces() {
    let (mut runtime, mut host, far, _) = incoming(false);
    let original = read(&mut runtime, &mut host, far, false);
    let before = runtime.win16.as_ref().unwrap().global_handles.len();
    let state = runtime.win16.as_mut().unwrap();
    assert_eq!(
        state
            .copy_global_bytes(original.l_param as u16, &runtime.memory)
            .unwrap()
            .unwrap()[4],
        b'7'
    );
    // Native DATA uses an independent transfer number namespace.
    host.message.message = WM_DDE_DATA;
    host.message.l_param = Win16MessageParam::DdeData {
        peer: SERVER,
        item: 42,
        receipt: RECEIPT,
    };
    let data = read(&mut runtime, &mut host, far, true);
    assert_ne!(data.l_param as u16, original.l_param as u16);
    assert_eq!(
        runtime.win16.as_ref().unwrap().global_handles.len(),
        before + 1
    );
}

#[test]
fn public_dde_poke_receive_rejects_changed_bytes_on_repeated_peek() {
    let (mut runtime, mut host, far, bytes) = incoming(false);
    let first = read(&mut runtime, &mut host, far, false);
    let before = runtime.win16.as_ref().unwrap().global_handles.len();
    host.data.as_mut().unwrap()[4] = b'8';
    let mut args = vec![0; 8]; // PM_NOREMOVE and an unfiltered queue read
    args.extend_from_slice(&far.to_le_bytes());
    assert!(try_call_with_args(&mut runtime, &mut host, b"PeekMessage", &args).is_err());
    let state = runtime.win16.as_mut().unwrap();
    assert_eq!(state.global_handles.len(), before);
    assert_eq!(
        state
            .copy_global_bytes(first.l_param as u16, &runtime.memory)
            .unwrap(),
        Some(bytes)
    );
}

#[test]
fn public_dde_poke_receive_accepts_ack_after_guest_frees_its_copy_before_reply() {
    let (mut runtime, mut host, far, _) = incoming(true);
    let msg = read(&mut runtime, &mut host, far, true);
    let handle = msg.l_param as u16;
    let replacement = {
        let state = runtime.win16.as_mut().unwrap();
        let old = state.global_handles[&handle];
        assert_eq!(state.global_free(handle).unwrap(), 0);
        let new = state
            .global_alloc_with_context(GMEM_MOVEABLE, 7, None, &mut runtime.memory, &mut NoHost)
            .unwrap();
        assert_eq!(new, handle);
        assert_ne!(state.global_handles[&handle], old);
        state.global_handles[&handle]
    };
    assert_eq!(ack(&mut runtime, &mut host, msg, 0x8000), 1);
    let state = runtime.win16.as_mut().unwrap();
    assert_eq!(state.global_handles[&handle], replacement);
    assert_eq!(state.global_free(handle).unwrap(), 0);
}
