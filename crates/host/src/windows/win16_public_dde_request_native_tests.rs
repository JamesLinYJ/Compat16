//! Directed public REQUEST transactions between hidden Windows USER endpoints.
use super::super::super::super::{
    win16_deferred_native_messages as deferred, win16_public_dde_advise as payload,
    win16_public_dde_advise_ack as ack, win16_public_dde_advise_retirement as retirement,
    win16_public_dde_data as data, win16_public_dde_request as request,
};
use super::*;
use runtime::{
    WM_DDE_ACK, WM_DDE_DATA, WM_DDE_REQUEST, Win16DdeItemAck, Win16DdeItemAckKind,
    Win16DdeRequestMatch, Win16MessageParam, Win16MessageSource,
};
use windows_sys::Win32::System::DataExchange::{GlobalAddAtomW, GlobalDeleteAtom, GlobalFindAtomW};
use windows_sys::Win32::UI::WindowsAndMessaging::{PM_NOREMOVE, PM_REMOVE, PeekMessageW};

fn read(hwnd: HWND, message: u16, remove: bool) -> MSG {
    let mut msg = MSG::default();
    // SAFETY: The dedicated worker owns this hidden HWND and the writable MSG.
    assert_ne!(
        unsafe {
            PeekMessageW(
                &mut msg,
                hwnd,
                message.into(),
                message.into(),
                if remove { PM_REMOVE } else { PM_NOREMOVE },
            )
        },
        0
    );
    msg
}

fn receipt(msg: runtime::Win16HostQueuedMessage) -> Win16DdeRequestMatch {
    let Win16MessageParam::DdeRequest { receipt, item, .. } = msg.l_param else {
        panic!("expected a native request")
    };
    Win16DdeRequestMatch {
        transfer: receipt,
        original_item: item,
    }
}

#[test]
#[ignore = "uses real USER queues and HGLOBALs on two dedicated hidden windows"]
fn request_positive_data_checks_response_format_endpoints_and_stable_receipt() {
    on_worker(|state| {
        let class = RegisteredClass::new(Some(capture_window));
        let mut windows = HiddenWindows::new(state);
        let (client, c) = windows.create(class.0.as_ptr());
        let (server, s) = windows.create(class.0.as_ptr());
        let item = 71;
        let id = request::post(state, server, client, item, 1)
            .unwrap()
            .unwrap();
        assert!(
            request::post(state, server, client, item, 1)
                .unwrap()
                .is_none()
        );
        let first = read(s, WM_DDE_REQUEST, false);
        assert_eq!(first.wParam, c as usize);
        assert_eq!(first.lParam as u32, 1 | (u32::from(item) << 16));
        let pending = receipt(request::queued(state, &first, false).unwrap().unwrap());
        assert_eq!(
            receipt(
                request::queued(state, &read(s, WM_DDE_REQUEST, false), false)
                    .unwrap()
                    .unwrap()
            ),
            pending
        );
        // A server may answer a peek. Only the positive response can settle this request.
        let update = [0, 0x20, 1, 0, b'u', 0];
        assert!(
            request::post_response(state, client, server, item, &update, pending)
                .unwrap()
                .is_none()
        );
        let other_format = [0, 0x30, 7, 0, b'o', 0];
        assert!(
            request::post_response(state, client, server, item, &other_format, pending)
                .unwrap()
                .is_none()
        );
        assert!(
            data::post(state, client, server, item, Some(&update))
                .unwrap()
                .is_some()
        );
        let unrelated = payload::queued(state, &read(c, WM_DDE_DATA, true), true)
            .unwrap()
            .unwrap();
        assert_eq!(unrelated.dde_data.unwrap().request, None);
        let bytes = [0, 0x30, 1, 0, b'v', 0];
        assert!(
            request::post_response(state, client, server, item, &bytes, pending)
                .unwrap()
                .is_some()
        );
        assert!(
            request::post_response(state, client, server, item, &bytes, pending)
                .unwrap()
                .is_none()
        );
        let answer = Win16DdeRequestMatch {
            transfer: id,
            original_item: item,
        };
        for remove in [false, false, true] {
            let payload = payload::queued(state, &read(c, WM_DDE_DATA, remove), remove)
                .unwrap()
                .unwrap()
                .dde_data
                .unwrap();
            assert_eq!(payload.request, Some(answer));
        }
        assert_eq!(
            receipt(
                request::queued(state, &read(s, WM_DDE_REQUEST, true), true)
                    .unwrap()
                    .unwrap()
            ),
            pending
        );
    });
}

#[test]
#[ignore = "uses a dedicated hidden HWND and real PackDDElParam/UnpackDDElParam"]
fn request_negative_ack_needs_one_request_but_data_distinguishes_its_format() {
    on_worker(|state| {
        let class = RegisteredClass::new(Some(capture_window));
        let mut windows = HiddenWindows::new(state);
        let (client, c) = windows.create(class.0.as_ptr());
        let (server, s) = windows.create(class.0.as_ptr());
        let item = 82;
        let first = request::post(state, server, client, item, 1)
            .unwrap()
            .unwrap();
        let second = request::post(state, server, client, item, 7)
            .unwrap()
            .unwrap();
        let r1 = receipt(
            request::queued(state, &read(s, WM_DDE_REQUEST, true), true)
                .unwrap()
                .unwrap(),
        );
        let r2 = receipt(
            request::queued(state, &read(s, WM_DDE_REQUEST, true), true)
                .unwrap()
                .unwrap(),
        );
        let reply = Win16DdeItemAck {
            kind: Win16DdeItemAckKind::Request {
                original_item: item,
            },
            peer: server,
            item,
            status: 0x4005,
            transfer: r1.transfer,
        };
        assert!(!ack::post_item(state, client, reply).unwrap());
        assert!(
            request::post_response(state, client, server, item, &[0, 0x30, 7, 0, b'x', 0], r2)
                .unwrap()
                .is_some()
        );
        assert_eq!(
            payload::queued(state, &read(c, WM_DDE_DATA, true), true)
                .unwrap()
                .unwrap()
                .dde_data
                .unwrap()
                .request
                .unwrap()
                .transfer,
            second
        );
        assert!(
            !ack::post_item(
                state,
                client,
                Win16DdeItemAck {
                    status: 0x8000,
                    ..reply
                }
            )
            .unwrap()
        );
        assert!(ack::post_item(state, client, reply).unwrap());
        for removed in [false, true] {
            let ack = ack::queued(state, &read(c, WM_DDE_ACK, removed), removed)
                .unwrap()
                .unwrap();
            assert!(
                matches!(ack.l_param,Win16MessageParam::DdeRequestAck{transfer,status:0x4005,..} if transfer==first)
            );
        }
    });
}

#[test]
#[ignore = "operates only on the explicitly created hidden request endpoints"]
fn identical_scalar_requests_have_distinct_removals_and_dispatch_the_original_once() {
    on_worker(|state| {
        let class = RegisteredClass::new(Some(count_request));
        let mut windows = HiddenWindows::new(state);
        let (_, c) = windows.create(class.0.as_ptr());
        let (_, s) = windows.create(class.0.as_ptr());
        for _ in 0..2 {
            // SAFETY: This is a scalar REQUEST directed at the test's own HWND.
            assert_ne!(
                unsafe { PostMessageW(s, WM_DDE_REQUEST.into(), c as usize, 1 | (25 << 16)) },
                0
            );
        }
        let mut ids = Vec::new();
        for _ in 0..2 {
            // Force identical native metadata, including 32-bit offscreen coordinates.
            let mut peek = read(s, WM_DDE_REQUEST, false);
            peek.time = 23;
            peek.pt.x = 40000;
            peek.pt.y = -40000;
            let p = receipt(request::queued(state, &peek, false).unwrap().unwrap());
            let mut removed = read(s, WM_DDE_REQUEST, true);
            removed.time = peek.time;
            removed.pt = peek.pt;
            let mut request_msg = request::queued(state, &removed, true).unwrap().unwrap();
            assert_eq!(receipt(request_msg), p);
            request_msg.source = Win16MessageSource::GuestMessage;
            request_msg.point.x = i32::from(removed.pt.x as i16);
            request_msg.point.y = i32::from(removed.pt.y as i16);
            let mut wrong = request_msg;
            wrong.time += 1;
            assert_eq!(request::dispatch(state, wrong), 0);
            assert_eq!(request::dispatch(state, request_msg), 79);
            assert_eq!(request::dispatch(state, request_msg), 0);
            ids.push(p.transfer);
        }
        assert_ne!(ids[0], ids[1]);
    });
}

unsafe extern "system" fn count_request(hwnd: HWND, msg: u32, w: usize, l: isize) -> isize {
    if msg == u32::from(WM_DDE_REQUEST) {
        return if l == 1 | (25 << 16) && w != 0 { 79 } else { 0 };
    }
    // SAFETY: Forward the original invocation to the native default procedure.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

#[test]
#[ignore = "uses two directed hidden windows and unique global atom names"]
fn request_retirement_releases_unseen_deferred_atom_and_preserves_an_exposed_reference() {
    retire_items::<WM_DDE_REQUEST>();
}

#[test]
#[ignore = "uses two directed hidden windows and unique global atom names"]
fn unadvise_retirement_releases_only_an_unseen_item_even_after_the_previewed_item_is_rebound() {
    retire_items::<{ runtime::WM_DDE_UNADVISE }>();
}

fn retire_items<const MESSAGE: u16>() {
    on_worker(|state| {
        let class = RegisteredClass::new(Some(capture_window));
        let mut windows = HiddenWindows::new(state);
        let (client, _) = windows.create(class.0.as_ptr());
        let (server, s) = windows.create(class.0.as_ptr());
        let post = |item| {
            if MESSAGE == WM_DDE_REQUEST {
                request::post(state, server, client, item, 1)
            } else {
                request::post_unadvise(state, server, client, item, 1)
            }
        };
        let names = ["unseen", "peeked"].map(|suffix| {
            format!(
                "Compat16.Scalar.{}.{MESSAGE}.{suffix}\0",
                std::process::id()
            )
            .encode_utf16()
            .collect::<Vec<_>>()
        });
        // SAFETY: Each name is NUL-terminated and each operation acquires one native reference.
        let [unseen, peeked] = names
            .each_ref()
            .map(|n| unsafe { GlobalAddAtomW(n.as_ptr()) });
        assert_ne!(unseen, 0);
        assert_ne!(peeked, 0);
        post(unseen).unwrap().unwrap();
        let raw = read(s, MESSAGE, true);
        deferred::reserve_slot(state)
            .unwrap()
            .defer(raw, Some(server))
            .unwrap();
        post(peeked).unwrap().unwrap();
        let raw = read(s, MESSAGE, false);
        assert!(request::queued(state, &raw, false).unwrap().is_some());
        // The guest is entitled to delete the transferred atom after peeking.
        // A fresh reference acquired afterward must survive discard of that preview.
        unsafe { GlobalDeleteAtom(peeked) };
        let rebound = unsafe { GlobalAddAtomW(names[1].as_ptr()) };
        assert_ne!(rebound, 0);
        retirement::retire(state, server, s).unwrap();
        assert_eq!(unsafe { GlobalFindAtomW(names[0].as_ptr()) }, 0);
        assert_eq!(unsafe { GlobalFindAtomW(names[1].as_ptr()) }, rebound);
        unsafe { GlobalDeleteAtom(rebound) };
    });
}

unsafe extern "system" fn refuse_native(hwnd: HWND, msg: u32, w: usize, l: isize) -> isize {
    use crate::windows::win16_classic_dde_wire as wire;
    if let Ok(kind @ (WM_DDE_REQUEST | runtime::WM_DDE_ADVISE | WM_DDE_DATA)) = u16::try_from(msg) {
        let fields = if kind == WM_DDE_REQUEST {
            wire::unpack_without_free(kind, l)
        } else {
            wire::unpack_and_free(kind, l)
        };
        let Ok((_, item)) = fields else { return -1 };
        let Ok(mut ack) = wire::PackedDdeLParam::new(WM_DDE_ACK, 0x4007, item) else {
            return -2;
        };
        // SAFETY: This dedicated receiver returns the atom and ownership via its negative ACK.
        if unsafe { PostMessageW(w as HWND, WM_DDE_ACK.into(), hwnd as usize, ack.value()) } == 0 {
            return -3;
        }
        ack.transfer_to_receiver();
        return 0;
    }
    // SAFETY: Forward unmodified messages to the native default procedure.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

#[test]
#[ignore = "uses real USER to distinguish zero native results from unmatched DDE payloads"]
fn successful_zero_native_dispatch_transfers_reply_rights_for_request_advise_and_data() {
    use super::super::super::super::win16_message_loop::dispatch_message;
    use runtime::{WM_DDE_ADVISE, Win16WindowResult};
    on_worker(|state| {
        let class = RegisteredClass::new(Some(refuse_native));
        let mut windows = HiddenWindows::new(state);
        let (client, source) = windows.create(class.0.as_ptr());
        let (server, dest) = windows.create(class.0.as_ptr());
        let item = 98;
        for kind in [WM_DDE_REQUEST, WM_DDE_ADVISE, WM_DDE_DATA] {
            let id = match kind {
                WM_DDE_REQUEST => request::post(state, server, client, item, 1)
                    .unwrap()
                    .unwrap(),
                WM_DDE_ADVISE => payload::post(state, server, client, item, &[0, 0, 1, 0])
                    .unwrap()
                    .unwrap(),
                _ => {
                    data::post(state, server, client, item, Some(&[0, 0xa0, 1, 0, b'z', 0]))
                        .unwrap()
                        .unwrap()
                        .0
                }
            };
            let queued = |removed| {
                let native = read(dest, kind, removed);
                let mut msg = if kind == WM_DDE_REQUEST {
                    request::queued(state, &native, removed).unwrap().unwrap()
                } else {
                    payload::queued(state, &native, removed)
                        .unwrap()
                        .unwrap()
                        .message
                        .unwrap()
                };
                msg.source = Win16MessageSource::GuestMessage;
                msg.point.x = i32::from(msg.point.x as i16);
                msg.point.y = i32::from(msg.point.y as i16);
                msg
            };
            assert!(matches!(
                dispatch_message(state, queued(false)).unwrap(),
                Win16WindowResult::DdeDispatched(None)
            ));
            let msg = queued(true);
            let mut wrong = msg;
            wrong.time = msg.time.wrapping_add(1);
            assert!(matches!(
                dispatch_message(state, wrong).unwrap(),
                Win16WindowResult::DdeDispatched(None)
            ));
            assert!(matches!(
                dispatch_message(state, msg).unwrap(),
                Win16WindowResult::DdeDispatched(Some(0))
            ));
            assert!(matches!(
                dispatch_message(state, msg).unwrap(),
                Win16WindowResult::DdeDispatched(None)
            ));
            let (reply_kind, receiver_id) = match msg.l_param {
                Win16MessageParam::DdeRequest { receipt, .. } => (
                    Win16DdeItemAckKind::Request {
                        original_item: item,
                    },
                    receipt,
                ),
                Win16MessageParam::DdeAdvise { receipt, .. } => {
                    (Win16DdeItemAckKind::Advise, receipt)
                }
                Win16MessageParam::DdeData { receipt, .. } => (Win16DdeItemAckKind::Data, receipt),
                _ => unreachable!(),
            };
            assert!(
                !ack::post_item(
                    state,
                    client,
                    Win16DdeItemAck {
                        kind: reply_kind,
                        peer: server,
                        item,
                        status: 0x4007,
                        transfer: receiver_id
                    }
                )
                .unwrap()
            );
            let reply = ack::queued(state, &read(source, WM_DDE_ACK, true), true)
                .unwrap()
                .unwrap()
                .l_param
                .dde_item_ack()
                .unwrap();
            assert_eq!(
                (reply.kind, reply.transfer, reply.status),
                (reply_kind, id, 0x4007)
            );
        }
    });
}
