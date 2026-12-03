use super::dde_data_receive_tests::read;
use super::dde_request_receive_tests::{ack, run_window_proc};
use super::*;
use crate::{WM_DDE_UNADVISE, Win16ClassicDdeTransferId as Id, Win16DdeRequestMatch as Bind};

fn unadvise(format: u16, item: u16) -> (Runtime, QueueHost, u32) {
    let (runtime, mut host, far) = super::dde_request_receive_tests::setup();
    let Win16MessageParam::DdeRequest { peer, receipt, .. } = host.message.l_param else {
        unreachable!()
    };
    host.message.message = WM_DDE_UNADVISE;
    host.message.l_param = Win16MessageParam::DdeUnadvise {
        peer,
        format,
        item,
        receipt,
        native_removed: false,
    };
    (runtime, host, far)
}

#[test]
fn public_dde_unadvise_receive_all_wildcard_combinations_preserve_words_on_peek_get_dispatch() {
    for (format, item) in [(0, 0), (0xc321, 0), (0, 42), (0xabcd, 0xc123)] {
        let (mut runtime, mut host, far) = unadvise(format, item);
        let globals = runtime.win16.as_ref().unwrap().global_handles.len();
        let msg = read(&mut runtime, &mut host, far, false);
        assert_eq!(
            (msg.message, msg.l_param),
            (WM_DDE_UNADVISE, (u32::from(item) << 16) | u32::from(format))
        );
        assert_eq!(msg, read(&mut runtime, &mut host, far, false));
        assert_eq!(msg, read(&mut runtime, &mut host, far, true));
        assert_eq!(call(&mut runtime, &mut host, b"TranslateMessage", far), 0);
        let server = host.message.window.unwrap();
        let Win16MessageParam::DdeUnadvise {
            peer: client,
            receipt,
            ..
        } = host.message.l_param
        else {
            unreachable!()
        };
        run_window_proc(&mut runtime, &mut host, far, msg, |state| {
            assert_eq!(
                state.received_dde_unadvise_for_ack(server, client, item),
                Some(Bind {
                    original_item: item,
                    transfer: receipt
                })
            );
            assert!(!state.owned_window_handles.contains(&msg.w_param));
        });
        assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
        assert_eq!(
            runtime.win16.as_ref().unwrap().global_handles.len(),
            globals
        );
    }
}

#[test]
fn public_dde_unadvise_receive_zero_item_reply_failed_post_then_ack_or_nack_only_once() {
    for status in [0x8025, 0x4007] {
        let (mut runtime, mut host, far) = unadvise(7, 0);
        let msg = read(&mut runtime, &mut host, far, false);
        host.fail_next_ack = true;
        assert_eq!(ack(&mut runtime, &mut host, msg, status), 0);
        assert_eq!(ack(&mut runtime, &mut host, msg, status), 1);
        let Win16MessageParam::DdeUnadvise { receipt, .. } = host.message.l_param else {
            unreachable!()
        };
        assert_eq!(
            host.dispatched.take().unwrap().l_param,
            Win16MessageParam::DdeUnadviseAck {
                peer: host.message.window.unwrap(),
                item: 0,
                original_item: 0,
                status,
                transfer: receipt
            }
        );
        assert_eq!(read(&mut runtime, &mut host, far, false), msg);
        assert_eq!(read(&mut runtime, &mut host, far, true), msg);
        assert_eq!(ack(&mut runtime, &mut host, msg, status), 0);
        assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
        assert!(host.dispatched.is_none());
    }
}

#[test]
fn public_dde_unadvise_receive_native_dispatch_requires_remove_and_consumes_after_some_zero_only() {
    let (mut runtime, mut host, far) = unadvise(7, 0);
    let msg = read(&mut runtime, &mut host, far, false);
    let count = host.operations;
    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
    assert_eq!(host.operations, count);
    assert_eq!(read(&mut runtime, &mut host, far, true), msg);
    host.fail_next_ack = true;
    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
    let envelope = host.dispatched.take().unwrap();
    assert_eq!(envelope.source, Win16MessageSource::GuestMessage);
    assert!(matches!(
        envelope.l_param,
        Win16MessageParam::DdeUnadvise {
            format: 7,
            item: 0,
            native_removed: true,
            ..
        }
    ));
    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
    assert_eq!(host.dispatched.take(), Some(envelope));
    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
    assert_eq!(ack(&mut runtime, &mut host, msg, 0x8000), 0);
    assert!(host.dispatched.is_none());
}

#[test]
fn public_dde_unadvise_receive_ambiguous_zero_ack_and_retired_alias_cannot_consume_a_request() {
    let (mut runtime, mut host, far) = unadvise(0, 0);
    let msg = read(&mut runtime, &mut host, far, true);
    let Win16MessageParam::DdeUnadvise { peer, receipt, .. } = host.message.l_param else {
        unreachable!()
    };
    host.message.l_param = Win16MessageParam::DdeUnadvise {
        peer,
        format: 7,
        item: 0,
        receipt: Id(receipt.0 + 1),
        native_removed: false,
    };
    host.removed = false;
    let _ = read(&mut runtime, &mut host, far, true);
    assert_eq!(ack(&mut runtime, &mut host, msg, 0x8000), 0);
    let state = runtime.win16.as_mut().unwrap();
    assert!(
        state
            .received_dde_unadvise_for_ack(host.message.window.unwrap(), peer, 0)
            .is_none()
    );
    // A zero original item cannot authorize a nonzero reply.
    assert!(
        state
            .received_dde_unadvise_for_ack(host.message.window.unwrap(), peer, 42)
            .is_none()
    );
    state.retire_window_handle(msg.hwnd).unwrap();
    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
    assert!(host.dispatched.is_none());
}

#[test]
fn public_dde_unadvise_receive_rejects_relabelled_family_and_changed_preview_receipt() {
    for change_family in [false, true] {
        let (mut runtime, mut host, far) = unadvise(1, 42);
        let _ = read(&mut runtime, &mut host, far, false);
        if change_family {
            host.message.message = crate::WM_DDE_REQUEST;
        } else {
            host.message.time += 1;
        }
        let mut args = vec![0; 6];
        args.extend_from_slice(&far.to_le_bytes());
        assert!(try_call_with_args(&mut runtime, &mut host, b"GetMessage", &args).is_err());
    }
}

#[test]
fn public_dde_unadvise_receive_same_worker_ticket_number_in_two_families_preserves_request_authority()
 {
    let (mut runtime, mut host, far) = super::dde_request_receive_tests::setup();
    let _request = read(&mut runtime, &mut host, far, true);
    let Win16MessageParam::DdeRequest {
        peer,
        format,
        item,
        receipt,
        ..
    } = host.message.l_param
    else {
        unreachable!()
    };
    host.message.message = WM_DDE_UNADVISE;
    host.message.l_param = Win16MessageParam::DdeUnadvise {
        peer,
        format: 0,
        item: 0,
        receipt,
        native_removed: false,
    };
    host.removed = false;
    let cancel = read(&mut runtime, &mut host, far, true);
    assert_eq!(ack(&mut runtime, &mut host, cancel, 0x8000), 1);
    let state = runtime.win16.as_ref().unwrap();
    let server = host.message.window.unwrap();
    assert!(
        state
            .received_dde_unadvise_for_ack(server, peer, 0)
            .is_none()
    );
    assert_eq!(
        state.received_dde_request_for_response(server, peer, item, format),
        Some(Bind {
            transfer: receipt,
            original_item: item
        })
    );
}

#[test]
fn public_dde_unadvise_receive_and_request_identical_removed_msgs_each_dispatch_once_without_selecting_native_or_reply()
 {
    for cancel in [false, true] {
        let (mut runtime, mut host, far) = if cancel {
            unadvise(1, 42)
        } else {
            super::dde_request_receive_tests::setup()
        };
        let first = read(&mut runtime, &mut host, far, true);
        let (client, item, format) = match &mut host.message.l_param {
            Win16MessageParam::DdeRequest {
                peer,
                item,
                format,
                receipt,
                ..
            }
            | Win16MessageParam::DdeUnadvise {
                peer,
                item,
                format,
                receipt,
                ..
            } => {
                receipt.0 += 1;
                (*peer, *item, *format)
            }
            _ => unreachable!(),
        };
        let server = host.message.window.unwrap();
        host.removed = false;
        let identical = read(&mut runtime, &mut host, far, true);
        assert_eq!(first, identical);
        let calls = host.operations;
        // A native procedure would need to take a particular removed envelope.
        assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
        assert_eq!(host.operations, calls);
        for msg in [first, identical] {
            run_window_proc(&mut runtime, &mut host, far, msg, |state| {
                let candidate = if cancel {
                    state.received_dde_unadvise_for_ack(server, client, item)
                } else {
                    state.received_dde_request_for_response(server, client, item, format)
                };
                assert!(candidate.is_none());
            });
            // Removing the guest procedure now must not turn the previously
            // assigned guest credit into a choice of a native envelope.
            let procedure = runtime
                .win16
                .as_mut()
                .unwrap()
                .window_procedures
                .remove(&msg.hwnd)
                .unwrap();
            assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
            assert_eq!(host.operations, calls);
            runtime
                .win16
                .as_mut()
                .unwrap()
                .window_procedures
                .insert(msg.hwnd, procedure);
            assert_eq!(ack(&mut runtime, &mut host, msg, 0), 0);
        }
        assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
        assert_eq!(host.operations, calls);
    }
}

#[test]
fn public_dde_unadvise_receive_identical_successive_transactions_each_accept_their_own_ack() {
    let (mut runtime, mut host, far) = unadvise(7, 0);
    let mut previous = None;
    for _ in 0..2 {
        let msg = read(&mut runtime, &mut host, far, true);
        if let Some(earlier) = previous {
            assert_eq!(msg, earlier);
        }
        previous = Some(msg);
        assert_eq!(ack(&mut runtime, &mut host, msg, 0x8000), 1);
        let Win16MessageParam::DdeUnadvise { receipt, .. } = &mut host.message.l_param else {
            unreachable!()
        };
        assert!(matches!(host.dispatched.take().unwrap().l_param,
            Win16MessageParam::DdeUnadviseAck{transfer,status:0x8000,..} if transfer==*receipt));
        receipt.0 += 1;
        host.removed = false;
    }
}
