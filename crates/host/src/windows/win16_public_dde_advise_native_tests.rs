//! The native message queue is filtered to this test's hidden receiving window.
use super::super::super::super::win16_public_dde_advise as advise;
use super::*;
use crate::windows::win16_classic_dde_wire as wire;
use runtime::{WM_DDE_ADVISE, Win16MessageParam, Win16MessageSource};
use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL};
use windows_sys::Win32::UI::WindowsAndMessaging::{PM_NOREMOVE, PM_REMOVE, PeekMessageW};

thread_local! {
    static REPLAYED: Cell<u16> = const { Cell::new(0) };
}

unsafe extern "system" fn accept_options(hwnd: HWND, message: u32, w: usize, l: isize) -> isize {
    if message == u32::from(WM_DDE_ADVISE) {
        if let Ok((options, item)) = wire::unpack_and_free(WM_DDE_ADVISE, l) {
            REPLAYED.set(item as u16);
            // SAFETY: This native receiver accepts the original options and owns the block.
            unsafe { GlobalFree(options as HGLOBAL) };
        }
        return 17;
    }
    // SAFETY: Forward this unchanged WndProc invocation to the native default.
    unsafe { DefWindowProcW(hwnd, message, w, l) }
}

fn read(hwnd: HWND, flags: u32) -> MSG {
    let mut native = MSG::default();
    // SAFETY: The test created this hidden HWND and the output is a writable local MSG.
    let found = unsafe {
        PeekMessageW(
            &mut native,
            hwnd,
            u32::from(WM_DDE_ADVISE),
            u32::from(WM_DDE_ADVISE),
            flags,
        )
    };
    assert_ne!(found, 0);
    native
}

#[test]
#[ignore = "requires Windows USER; posts only to isolated hidden windows"]
fn advise_peek_remove_reuses_bytes_and_receipt_and_native_dispatch_transfers_the_original_once() {
    on_worker(|state| {
        let class = RegisteredClass::new(Some(accept_options));
        let mut windows = HiddenWindows::new(state);
        let (client, _) = windows.create(class.0.as_ptr());
        let (server, hwnd) = windows.create(class.0.as_ptr());
        let item = 42;
        let bytes = [0xc5, 0x80, 0x11, 0xc0, 0xab, 0xcd];
        let outgoing = advise::post(state, server, client, item, &bytes)
            .unwrap()
            .unwrap();
        assert!(
            advise::post(state, server, client, item, &[0, 0, 1, 0])
                .unwrap()
                .is_none()
        );
        assert!(
            advise::post(state, server, client, 0, &bytes)
                .unwrap()
                .is_none()
        );
        // MSG16 exposes signed WORD coordinates, even on a larger virtual desktop.
        let native_at_large_point = |flags| {
            let mut actual = read(hwnd, flags);
            actual.pt.x = 40_000;
            actual.pt.y = -40_000;
            actual
        };
        let preview = advise::queued(state, &native_at_large_point(PM_NOREMOVE), false)
            .unwrap()
            .unwrap();
        let data = preview.dde_advise.unwrap();
        assert!(data.options.starts_with(&bytes));
        assert!(!data.native_removed);
        let msg = preview.message.unwrap();
        let replay = runtime::Win16HostQueuedMessage {
            source: Win16MessageSource::GuestMessage,
            point: runtime::Win16HostPoint {
                x: -25_536,
                y: 25_536,
            },
            ..msg
        };
        assert_eq!(advise::dispatch(state, replay), 0);
        let removed = advise::queued(state, &native_at_large_point(PM_REMOVE), true)
            .unwrap()
            .unwrap();
        assert_eq!(removed.message, Some(msg));
        let removed = removed.dde_advise.unwrap();
        assert!(removed.native_removed);
        assert_eq!(removed.options, data.options);
        assert_eq!(removed.receipt, data.receipt);
        assert!(
            matches!(msg.l_param, Win16MessageParam::DdeAdvise { peer, receipt, item: 42 } if peer == client && receipt == data.receipt)
        );
        assert_eq!(advise::dispatch(state, replay), 17);
        assert_eq!(REPLAYED.take(), item);
        assert_eq!(advise::dispatch(state, replay), 0);
        state
            .borrow_mut()
            .public_dde_advise
            .settle_outgoing(client, server, item, outgoing, true)
            .unwrap();
    });
}

#[test]
#[ignore = "requires Windows USER; tests a response before the request is removed"]
fn negatively_answered_preview_survives_the_clients_release_until_the_server_removes_it() {
    on_worker(|state| {
        let class = RegisteredClass::new(Some(accept_options));
        let mut windows = HiddenWindows::new(state);
        let (client, _) = windows.create(class.0.as_ptr());
        let (server, hwnd) = windows.create(class.0.as_ptr());
        let item = 22;
        let outgoing = advise::post(state, server, client, item, &[0, 0x40, 1, 0])
            .unwrap()
            .unwrap();
        let preview = advise::queued(state, &read(hwnd, PM_NOREMOVE), false)
            .unwrap()
            .unwrap();
        let receipt = preview.dde_advise.unwrap().receipt;
        {
            let mut worker = state.borrow_mut();
            assert_eq!(
                worker.public_dde_advise.incoming_id(server, client, item),
                Some(receipt)
            );
            worker
                .public_dde_advise
                .settle_incoming(server, client, item, receipt, false)
                .unwrap();
            assert_eq!(
                worker.public_dde_advise.incoming_id(server, client, item),
                None
            );
            worker
                .public_dde_advise
                .settle_outgoing(client, server, item, outgoing, false)
                .unwrap();
        }
        for (flag, removed) in [(PM_NOREMOVE, false), (PM_REMOVE, true)] {
            let data = advise::queued(state, &read(hwnd, flag), removed)
                .unwrap()
                .unwrap()
                .dde_advise
                .unwrap();
            assert_eq!(data.receipt, receipt);
            assert!(data.options.starts_with(&[0, 0x40, 1, 0]));
            assert_eq!(data.native_removed, removed);
        }
        assert_eq!(
            state
                .borrow()
                .public_dde_advise
                .incoming_id(server, client, item),
            None
        );
    });
}

#[test]
#[ignore = "requires Windows USER; retires a local deferred envelope and a queued envelope"]
fn retirement_releases_unseen_native_options_for_the_exact_recipient_only() {
    use super::super::super::super::{
        win16_deferred_native_messages, win16_public_dde_advise_retirement,
    };
    use windows_sys::Win32::System::Memory::GlobalSize;
    on_worker(|state| {
        let class = RegisteredClass::new(Some(accept_options));
        let mut windows = HiddenWindows::new(state);
        let (client, _) = windows.create(class.0.as_ptr());
        let (server, hwnd) = windows.create(class.0.as_ptr());
        let (other, other_hwnd) = windows.create(class.0.as_ptr());
        for (destination, item) in [(server, 6), (server, 7), (other, 8)] {
            assert!(
                advise::post(state, destination, client, item, &[0, 0, 1, 0])
                    .unwrap()
                    .is_some()
            );
        }
        let deferred = read(hwnd, PM_REMOVE);
        let deferred_block = wire::unpack_without_free(WM_DDE_ADVISE, deferred.lParam)
            .unwrap()
            .0 as HGLOBAL;
        let pending = read(hwnd, PM_NOREMOVE);
        let pending_block = wire::unpack_without_free(WM_DDE_ADVISE, pending.lParam)
            .unwrap()
            .0 as HGLOBAL;
        let slot = win16_deferred_native_messages::reserve_slot(state).unwrap();
        slot.defer(deferred, Some(server)).unwrap();
        win16_public_dde_advise_retirement::retire(state, server, hwnd).unwrap();
        // SAFETY: GlobalSize only queries the handles. No intervening allocation can rebind either.
        assert_eq!(unsafe { GlobalSize(deferred_block) }, 0);
        assert_eq!(unsafe { GlobalSize(pending_block) }, 0);
        let other_msg = read(other_hwnd, PM_REMOVE);
        let (block, item) = wire::unpack_and_free(WM_DDE_ADVISE, other_msg.lParam).unwrap();
        assert_eq!(item, 8);
        // SAFETY: The test's other receiver owns its independent options block.
        assert!(unsafe { GlobalFree(block as HGLOBAL) }.is_null());
    });
}
