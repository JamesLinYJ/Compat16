use super::super::super::{win16_guest_notifications, win16_message_calls, win16_message_loop};
use super::*;
use crate::windows::win16_registered_names::{RegisteredMessages, register_message};
use runtime::{
    Win16MessageCallResult, Win16MessageFilter, Win16MessageParam, Win16MessageSource,
    Win16MessageWindow, Win16RegisteredMessageTarget, Win16WindowResult,
};

thread_local! {
    static EXPECTED: Cell<u32> = const {Cell::new(0)};
    static RECEIVED: Cell<Option<(usize, isize)>> = const {Cell::new(None)};
}

// SAFETY: USER invokes this procedure on the hidden window's owner thread.
unsafe extern "system" fn receive(hwnd: HWND, message: u32, w: usize, l: isize) -> isize {
    if message >= 0xc000 && message == EXPECTED.get() {
        RECEIVED.set(Some((w, l)));
        return -211;
    }
    // SAFETY: Forward the original native arguments for this invocation.
    unsafe { DefWindowProcW(hwnd, message, w, l) }
}

#[test]
#[ignore = "requires Windows USER; all send and post targets are the same hidden window"]
fn registered_messages_reach_the_hidden_window_through_send_post_and_dispatch() {
    on_worker(|state| {
        let class = RegisteredClass::new(Some(receive));
        let mut windows = HiddenWindows::new(state);
        let (token, hwnd) = windows.create(class.0.as_ptr());
        let target = Win16RegisteredMessageTarget::Window(token);
        let registered = Arc::clone(&state.borrow().registered_messages);
        let codec = state.borrow().text_codec;
        let id = register_message(
            codec,
            Some(b"Compat16 registered notification test"),
            Some(&registered),
        )
        .unwrap();
        assert!(registered.contains(u32::from(id)));
        assert_eq!(
            register_message(
                codec,
                Some(b"COMPAT16 REGISTERED NOTIFICATION TEST"),
                Some(&registered)
            )
            .unwrap(),
            id
        );
        let separate = RegisteredMessages::default();
        assert!(!separate.contains(u32::from(id)));
        for name in [
            b"COMMDLG_FINDREPLACE".as_slice(),
            b"commdlg_help",
            b"commctrl_DragListMsg",
        ] {
            let reserved = register_message(codec, Some(name), Some(&registered)).unwrap();
            assert!(reserved >= 0xc000);
            assert!(!registered.contains(u32::from(reserved)));
        }
        EXPECTED.set(u32::from(id));
        let deliver = |to, post| win16_message_calls::deliver_registered(state, to, post, id, hwnd);
        assert_eq!(deliver(target, false), Win16MessageCallResult::Long(-211));
        assert_eq!(RECEIVED.take(), Some((0, 0)));

        // The test supplies the same hidden window as the broadcast recipient.
        assert_eq!(
            deliver(Win16RegisteredMessageTarget::Broadcast, true),
            Win16MessageCallResult::Boolean(true)
        );
        let queue = win16_guest_notifications::bind_task_queue(guest_core::OwnerId(1), 0x80, 1)
            .unwrap()
            .unwrap();
        let filter = Win16MessageFilter {
            window: Win16MessageWindow::Window(token),
            min_message: id,
            max_message: id,
            task_queue: Some(queue),
        };
        let win16_message_loop::MessagePoll::Message(peek) =
            win16_message_loop::peek_message(state, filter, 0).unwrap()
        else {
            panic!("registered post missing from PeekMessage")
        };
        let msg = peek.message.unwrap();
        assert_eq!(msg.source, Win16MessageSource::NativeQueue);
        assert_eq!(
            (msg.window, msg.message, msg.w_param, msg.l_param),
            (Some(token), id, 0, Win16MessageParam::Scalar(0))
        );
        let win16_message_loop::MessagePoll::Message(taken) =
            win16_message_loop::get_message(state, filter).unwrap()
        else {
            panic!("registered post missing from GetMessage")
        };
        assert_eq!(taken.message, Some(msg));
        let msg = runtime::Win16HostQueuedMessage {
            source: Win16MessageSource::GuestMessage,
            ..msg
        };
        assert!(
            matches!(win16_message_loop::dispatch_message(state,msg).unwrap(), Win16WindowResult::Dispatched(value) if value as i32 == -211)
        );
        assert_eq!(RECEIVED.take(), Some((0, 0)));

        for (number, w_param, l_param) in [
            (id, 1, Win16MessageParam::Scalar(0)),
            (id, 0, Win16MessageParam::Scalar(1)),
            (id, 0, Win16MessageParam::GuestBits(0)),
            (id ^ 1, 0, Win16MessageParam::Scalar(0)),
        ] {
            let changed = runtime::Win16HostQueuedMessage {
                message: number,
                w_param,
                l_param,
                ..msg
            };
            assert!(matches!(
                win16_message_loop::dispatch_message(state, changed).unwrap(),
                Win16WindowResult::Dispatched(0)
            ));
            assert_eq!(RECEIVED.take(), None);
        }

        let captured = |trusted, w, l| {
            win16_message_calls::private_callback_input(state, trusted, u32::from(id), w, l)
        };
        for trusted in [false, true] {
            assert!(
                matches!(captured(trusted,0,0),Some(Win16HostMessage::GuestOpaque {message,w_param:0,l_param:0}) if message==id)
            );
        }
        assert!(captured(false, 1, 0).is_none());
        assert!(captured(false, 0, 1).is_none());
        assert!(matches!(
            captured(true, 1, 9),
            Some(Win16HostMessage::GuestOpaque {
                w_param: 1,
                l_param: 9,
                ..
            })
        ));
        windows.destroy(token);
        assert_eq!(deliver(target, false), Win16MessageCallResult::Long(0));
        assert_eq!(
            deliver(target, true),
            Win16MessageCallResult::Boolean(false)
        );
        assert_eq!(RECEIVED.take(), None);
    });
}
