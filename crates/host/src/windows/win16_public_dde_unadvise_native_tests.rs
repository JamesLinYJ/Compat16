//! Directed WM_DDE_UNADVISE cases on the real Windows USER queue.
use super::super::super::super::{
    win16_message_loop, win16_public_dde_advise_ack as ack, win16_public_dde_request as scalar,
};
use super::*;
use runtime::{
    WM_DDE_ACK, WM_DDE_UNADVISE, Win16DdeItemAck, Win16DdeItemAckKind as Kind, Win16MessageParam,
    Win16MessageSource, Win16WindowResult,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{PM_NOREMOVE, PM_REMOVE, PeekMessageW};

fn read(hwnd: HWND, message: u16, remove: bool) -> MSG {
    let mut native = MSG::default();
    // SAFETY: Only this worker owns the test HWND and writable MSG.
    assert_ne!(
        unsafe {
            PeekMessageW(
                &mut native,
                hwnd,
                message.into(),
                message.into(),
                if remove { PM_REMOVE } else { PM_NOREMOVE },
            )
        },
        0
    );
    native
}
fn establish(
    state: &Rc<RefCell<WorkerState>>,
    client: Win16HostWindow,
    server: Win16HostWindow,
    item: u16,
    format: u16,
) {
    let mut worker = state.borrow_mut();
    let links = &mut worker.public_dde_advise.links;
    let proposal = links
        .capture(
            client,
            server,
            item,
            &win16_abi::dde_abi::DdeAdvise16 {
                format,
                flags: 0xc000,
            }
            .encode(),
        )
        .unwrap();
    links.confirm(proposal);
}

#[test]
#[ignore = "requires real USER queues; all requests and replies target dedicated hidden windows"]
fn blank_unadvise_allows_both_ack_outcomes_and_latches_the_exact_preview() {
    on_worker(|state| {
        let class = RegisteredClass::new(Some(capture_window));
        let mut windows = HiddenWindows::new(state);
        let (client, c) = windows.create(class.0.as_ptr());
        let (server, s) = windows.create(class.0.as_ptr());
        establish(state, client, server, 7, 1);
        establish(state, server, client, 10, 1);
        let warm = || {
            state
                .borrow()
                .public_dde_advise
                .links
                .warm_ack(server, client, 7)
        };
        let reverse = || {
            state
                .borrow()
                .public_dde_advise
                .links
                .warm_ack(client, server, 10)
        };
        for status in [0x4009, 0x8102u16] {
            assert_eq!(warm(), Some(true));
            let out = scalar::post_unadvise(state, server, client, 0, 0)
                .unwrap()
                .unwrap();
            assert!(
                scalar::post_unadvise(state, server, client, 0, 9)
                    .unwrap()
                    .is_none()
            );
            assert_eq!(warm(), None);
            let first = read(s, WM_DDE_UNADVISE, false);
            assert_eq!(first.lParam, 0);
            let original = scalar::queued(state, &first, false).unwrap().unwrap();
            let Win16MessageParam::DdeUnadvise {
                peer,
                item: 0,
                format: 0,
                receipt,
                native_removed: false,
            } = original.l_param
            else {
                panic!("missing zero-word UNADVISE")
            };
            assert_eq!(peer, client);
            let reply = Win16DdeItemAck {
                kind: Kind::Unadvise { original_item: 0 },
                peer: server,
                item: 0,
                status,
                transfer: receipt,
            };
            assert!(!ack::post_item(state, client, Win16DdeItemAck { item: 7, ..reply }).unwrap());
            assert!(ack::post_item(state, client, reply).unwrap());
            assert!(!ack::post_item(state, client, reply).unwrap());
            let expected = (status & 0x8000 == 0).then_some(true);
            for removed in [false, true] {
                let response = ack::queued(state, &read(c, WM_DDE_ACK, removed), removed)
                    .unwrap()
                    .unwrap();
                assert_eq!(response.l_param.dde_item_ack().unwrap().transfer, out);
                assert_eq!(warm(), expected);
            }
            let repeated = scalar::queued(state, &read(s, WM_DDE_UNADVISE, false), false)
                .unwrap()
                .unwrap();
            assert_eq!(repeated, original);
            let taken = scalar::queued(state, &read(s, WM_DDE_UNADVISE, true), true)
                .unwrap()
                .unwrap();
            assert!(
                matches!(taken.l_param,Win16MessageParam::DdeUnadvise{receipt:r,native_removed:true,..} if r==receipt)
            );
            assert_eq!(reverse(), Some(true));
        }
    });
}

unsafe extern "system" fn native_stop(hwnd: HWND, message: u32, w: usize, l: isize) -> isize {
    if message == u32::from(WM_DDE_UNADVISE) {
        use crate::windows::win16_classic_dde_wire as wire;
        let Ok((_, item)) = wire::unpack_without_free(WM_DDE_UNADVISE, l) else {
            return -1;
        };
        let Ok(mut ack) = wire::PackedDdeLParam::new(WM_DDE_ACK, 0x8000, item) else {
            return -2;
        };
        // SAFETY: Reply to the hidden HWND recorded in this original native message.
        if unsafe { PostMessageW(w as HWND, WM_DDE_ACK.into(), hwnd as usize, ack.value()) } == 0 {
            return -3;
        }
        ack.transfer_to_receiver();
        return 0;
    }
    // SAFETY: All other invocations retain their original native parameters.
    unsafe { DefWindowProcW(hwnd, message, w, l) }
}

#[test]
#[ignore = "exercises two actual MSG removals and two one-shot native dispatches on hidden windows"]
fn identical_scalar_unadvises_do_not_share_a_removal_or_invalidate_other_items() {
    on_worker(|state| {
        let class = RegisteredClass::new(Some(native_stop));
        let mut windows = HiddenWindows::new(state);
        let (client, c) = windows.create(class.0.as_ptr());
        let (server, s) = windows.create(class.0.as_ptr());
        establish(state, client, server, 7, 1);
        establish(state, client, server, 8, 1);
        // A direct native peer has no outbound receipt in our worker. Its actual
        // async ACK may go to an independent pump, so only this scope becomes unknown.
        for _ in 0..2 {
            assert_ne!(
                unsafe { PostMessageW(s, WM_DDE_UNADVISE.into(), c as usize, (7 << 16) | 1) },
                0
            );
        }
        let mut ids = Vec::new();
        for _ in 0..2 {
            let mut preview = read(s, WM_DDE_UNADVISE, false);
            preview.time = 7;
            preview.pt.x = 40000;
            preview.pt.y = -40000;
            let mut msg = read(s, WM_DDE_UNADVISE, true);
            msg.time = preview.time;
            msg.pt = preview.pt;
            let peek = scalar::queued(state, &preview, false).unwrap().unwrap();
            let mut observed = scalar::queued(state, &msg, true).unwrap().unwrap();
            let Win16MessageParam::DdeUnadvise { receipt, .. } = peek.l_param else {
                panic!("missing receipt")
            };
            ids.push(receipt);
            assert!(
                matches!(observed.l_param,Win16MessageParam::DdeUnadvise{receipt:r,native_removed:true,..} if r==receipt)
            );
            observed.source = Win16MessageSource::GuestMessage;
            observed.point.x = i32::from(msg.pt.x as i16);
            observed.point.y = i32::from(msg.pt.y as i16);
            let mut wrong = observed;
            wrong.time += 1;
            assert!(matches!(
                win16_message_loop::dispatch_message(state, wrong).unwrap(),
                Win16WindowResult::DdeDispatched(None)
            ));
            assert!(matches!(
                win16_message_loop::dispatch_message(state, observed).unwrap(),
                Win16WindowResult::DdeDispatched(Some(0))
            ));
            assert!(matches!(
                win16_message_loop::dispatch_message(state, observed).unwrap(),
                Win16WindowResult::DdeDispatched(None)
            ));
        }
        // This independent native pump consumes both replies; the worker never sees them.
        for _ in 0..2 {
            let ack = read(c, WM_DDE_ACK, true);
            assert_eq!(ack.wParam, s as usize);
            assert_eq!(
                crate::windows::win16_classic_dde_wire::unpack_and_free(WM_DDE_ACK, ack.lParam)
                    .unwrap(),
                (0x8000, 7)
            );
        }
        assert_ne!(ids[0], ids[1]);
        let state = state.borrow();
        assert_eq!(
            state.public_dde_advise.links.warm_ack(server, client, 7),
            None
        );
        assert_eq!(
            state.public_dde_advise.links.warm_ack(server, client, 8),
            Some(true)
        );
    });
}
