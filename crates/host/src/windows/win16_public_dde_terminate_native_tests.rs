use super::super::super::super::{
    win16_guest_notifications, win16_message_calls, win16_message_loop, win16_window_default,
};
use super::*;
use runtime::{
    Win16MessageCall, Win16MessageFilter, Win16MessageParam, Win16MessageSource,
    Win16MessageWindow, Win16WindowResult,
};

thread_local! {
    static DELIVERY: Cell<Option<(usize,Win16HostWindow,isize)>> = const { Cell::new(None) };
}

// SAFETY: The window and its synchronous parameters belong to this test's worker.
unsafe extern "system" fn receive(hwnd: HWND, message: u32, w: usize, l: isize) -> isize {
    if message == win16_public_dde::TERMINATE {
        if let Some(state) = win16_window_worker::worker_context()
            && let Ok(Some(peer)) = win16_public_dde::terminate_peer(&state, w, l)
        {
            DELIVERY.set(Some((hwnd as usize, peer, l)));
        }
        return 0;
    }
    // SAFETY: Forward unmodified native parameters for this invocation.
    unsafe { DefWindowProcW(hwnd, message, w, l) }
}

#[test]
#[ignore = "requires Windows USER; all posts target isolated hidden windows"]
fn posted_terminate_keeps_peer_identity_until_dispatch_and_leaves_both_windows_live() {
    on_worker(|state| {
        let class = RegisteredClass::new(Some(receive));
        let mut windows = HiddenWindows::new(state);
        let (client, c) = windows.create(class.0.as_ptr());
        let (server, s) = windows.create(class.0.as_ptr());
        let queue = win16_guest_notifications::bind_task_queue(guest_core::OwnerId(1), 0x80, 1)
            .unwrap()
            .unwrap();
        let (tx, _rx) = mpsc::channel();
        let post = |to, peer| {
            win16_message_calls::execute(
                state,
                0,
                Win16MessageCall::PostMessage {
                    window: to,
                    message: runtime::WM_DDE_TERMINATE,
                    w_param: 0,
                    l_param: Win16MessageParam::DdeTerminate { peer },
                    guest_class: None,
                },
                &tx,
            )
            .unwrap()
        };
        assert_eq!(post(server, client), Win16MessageCallResult::Boolean(true));
        let filter = Win16MessageFilter {
            window: Win16MessageWindow::Window(server),
            min_message: runtime::WM_DDE_TERMINATE,
            max_message: runtime::WM_DDE_TERMINATE,
            task_queue: Some(queue),
        };
        let peek = || match win16_message_loop::peek_message(state, filter, 0).unwrap() {
            win16_message_loop::MessagePoll::Message(delivery) => delivery.message,
            win16_message_loop::MessagePoll::Empty => None,
            _ => panic!("unexpected USER queue result"),
        };
        let record = peek().unwrap();
        assert_eq!(peek(), Some(record));
        assert_eq!(
            (record.source, record.window, record.w_param, record.l_param),
            (
                Win16MessageSource::NativeQueue,
                Some(server),
                0,
                Win16MessageParam::DdeTerminate { peer: client }
            )
        );
        assert!(
            matches!(win16_message_loop::get_message(state,filter).unwrap(),win16_message_loop::MessagePoll::Message(delivery) if delivery.message==Some(record))
        );
        assert_eq!(peek(), None);
        assert_eq!(DELIVERY.take(), None);
        let guest = runtime::Win16HostQueuedMessage {
            source: Win16MessageSource::GuestMessage,
            ..record
        };
        assert!(!win16_message_loop::translate_message(state, guest).unwrap());
        assert!(matches!(
            win16_message_loop::dispatch_message(state, guest).unwrap(),
            Win16WindowResult::Dispatched(0)
        ));
        assert_eq!(DELIVERY.take(), Some((s as usize, client, 0)));
        assert_eq!(win16_public_dde::live_window(state, client), Some(c));
        assert_eq!(win16_public_dde::live_window(state, server), Some(s));
        assert!(
            win16_window_default::default_message(
                state,
                server,
                None,
                Win16HostMessage::DdeTerminate { peer: client },
                None
            )
            .unwrap()
            .is_none()
        );
        assert!(
            win16_public_dde::terminate_peer(state, 0, 0)
                .unwrap()
                .is_none()
        );
        assert!(
            win16_public_dde::terminate_peer(state, c as usize, 1)
                .unwrap()
                .is_none()
        );
        let remote = RemoteServer::start(Peers {
            client: c as usize,
            decoy: s as usize,
            pair: Win16DdeAtomPair {
                application: 0,
                topic: 0,
            },
        });
        let remote_token = win16_public_dde::terminate_peer(state, remote.hwnd as usize, 0)
            .unwrap()
            .unwrap();
        assert_eq!(
            post(server, remote_token),
            Win16MessageCallResult::Boolean(false)
        );
        assert_eq!(
            post(remote_token, client),
            Win16MessageCallResult::Boolean(true)
        );
        drop(remote);
        assert_eq!(win16_public_dde::live_window(state, remote_token), None);
        windows.destroy(client);
        assert_eq!(post(server, client), Win16MessageCallResult::Boolean(false));
        assert!(matches!(
            win16_message_loop::dispatch_message(state, guest).unwrap(),
            Win16WindowResult::Dispatched(0)
        ));
        assert_eq!(DELIVERY.take(), None);
    });
}

#[test]
#[ignore = "requires Windows USER; destroys the hidden responder before the client peeks"]
fn posted_confirmation_keeps_the_original_peer_only_for_the_waiting_receiver() {
    on_worker(|state| {
        let class = RegisteredClass::new(Some(receive));
        let mut windows = HiddenWindows::new(state);
        let (client, c) = windows.create(class.0.as_ptr());
        let (server, s) = windows.create(class.0.as_ptr());
        let (_other, other) = windows.create(class.0.as_ptr());
        let queue = win16_guest_notifications::bind_task_queue(guest_core::OwnerId(1), 0x80, 1)
            .unwrap()
            .unwrap();
        let filter = |window| Win16MessageFilter {
            window: Win16MessageWindow::Window(window),
            min_message: runtime::WM_DDE_TERMINATE,
            max_message: runtime::WM_DDE_TERMINATE,
            task_queue: Some(queue),
        };
        assert!(win16_public_dde::post_terminate(state, server, client));
        assert!(
            matches!(win16_message_loop::get_message(state,filter(server)).unwrap(),
            win16_message_loop::MessagePoll::Message(delivery) if delivery.message.unwrap().l_param==Win16MessageParam::DdeTerminate{peer:client})
        );
        assert!(win16_public_dde::post_terminate(state, client, server));
        windows.destroy(server);
        let old = Win16MessageParam::DdeTerminateRetired { peer: server };
        for _ in 0..2 {
            assert!(
                matches!(win16_message_loop::peek_message(state,filter(client),0).unwrap(),
                win16_message_loop::MessagePoll::Message(delivery) if delivery.message.unwrap().l_param==old)
            );
        }
        let mut native = MSG {
            hwnd: other,
            message: win16_public_dde::TERMINATE,
            wParam: s as usize,
            ..MSG::default()
        };
        assert!(
            win16_public_dde::queued_terminate(state, &native, false)
                .unwrap()
                .is_none()
        );
        assert!(
            matches!(win16_message_loop::get_message(state,filter(client)).unwrap(),
            win16_message_loop::MessagePoll::Message(delivery) if delivery.message.unwrap().l_param==old)
        );
        native.hwnd = c;
        assert!(
            win16_public_dde::queued_terminate(state, &native, false)
                .unwrap()
                .is_none()
        );
        assert!(!win16_public_dde::post_terminate(state, server, client));
        assert_eq!(win16_public_dde::live_window(state, server), None);
    });
}
