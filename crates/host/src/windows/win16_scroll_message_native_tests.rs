use super::super::super::{win16_message_calls, win16_window_input::decode_window_input};
use super::*;
use runtime::{
    Win16MessageCall, Win16MessageCallResult, Win16MessageParam, Win16WindowInputMessage,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{WM_HSCROLL, WM_VSCROLL};

thread_local! {
    static RECEIVED: Cell<Option<(u32, usize, isize)>> = const { Cell::new(None) };
}

// SAFETY: USER calls this procedure on the hidden window's owning thread.
unsafe extern "system" fn record_scroll(hwnd: HWND, message: u32, w: usize, l: isize) -> isize {
    if matches!(message, WM_HSCROLL | WM_VSCROLL) {
        RECEIVED.set(Some((message, w, l)));
        return 0x55aa;
    }
    // SAFETY: Forward the original native arguments within the same invocation.
    unsafe { DefWindowProcW(hwnd, message, w, l) }
}

#[test]
#[ignore = "requires a Windows USER desktop; creates hidden native windows"]
fn scroll_messages_preserve_thumb_position_and_scrollbar_identity() {
    on_worker(|state| {
        let class = RegisteredClass::new(Some(record_scroll));
        let mut windows = HiddenWindows::new(state);
        let (window, _) = windows.create(class.0.as_ptr());
        let (control, hwnd) = windows.create(windows_sys::core::w!("SCROLLBAR"));
        let procedure = query(state, window).unwrap().unwrap();
        let (response, _receive) = mpsc::channel();
        for (message, request, position, token, handle) in [
            (WM_HSCROLL, 4u16, 0xffffu16, Some(control), hwnd as isize),
            (WM_VSCROLL, 5, 0x8001, None, 0),
        ] {
            let typed = Win16WindowInputMessage::Scroll {
                vertical: message == WM_VSCROLL,
                request,
                position,
                control: token,
            };
            let packed = (usize::from(position) << 16) | usize::from(request);
            assert_eq!(
                decode_window_input(state, message, packed, handle).unwrap(),
                Some(typed)
            );
            let send = Win16MessageCall::SendMessage {
                window,
                message: message as u16,
                w_param: request,
                l_param: Win16MessageParam::WindowInput(typed),
                guest_class: None,
            };
            assert_eq!(
                win16_message_calls::execute(state, 0, send, &response).unwrap(),
                Win16MessageCallResult::Long(0x55aa)
            );
            assert_eq!(RECEIVED.take(), Some((message, packed, handle)));
            let result = call(
                state,
                procedure,
                window,
                None,
                Win16HostMessage::WindowInput(typed),
                None,
            );
            assert_eq!(result.unwrap().unwrap().value, 0x55aa);
            assert_eq!(RECEIVED.take(), Some((message, packed, handle)));
        }
        windows.destroy(control);
        assert_eq!(
            decode_window_input(state, WM_HSCROLL, 4, hwnd as isize).unwrap(),
            None
        );
        let stale = Win16WindowInputMessage::Scroll {
            vertical: false,
            request: 4,
            position: 0,
            control: Some(control),
        };
        assert!(
            call(
                state,
                procedure,
                window,
                None,
                Win16HostMessage::WindowInput(stale),
                None
            )
            .unwrap()
            .is_none()
        );
        assert_eq!(RECEIVED.take(), None);
    });
}

#[test]
#[ignore = "requires a Windows USER desktop and a live worker message queue"]
fn posted_native_thread_scroll_preserves_thumb_and_optional_control_on_peek_and_get() {
    use super::super::super::{win16_guest_notifications, win16_message_loop};
    use runtime::{Win16MessageFilter, Win16MessageSource, Win16MessageWindow};
    use windows_sys::Win32::UI::WindowsAndMessaging::PostThreadMessageW;

    on_worker(|state| {
        let queue = win16_guest_notifications::bind_task_queue(guest_core::OwnerId(1), 0x80, 1)
            .unwrap()
            .unwrap();
        let mut windows = HiddenWindows::new(state);
        let (token, hwnd) = windows.create(windows_sys::core::w!("SCROLLBAR"));
        let thread = crate::windows::win32_safe::current_thread_id();
        for (message, position, native_control, control) in [
            (WM_HSCROLL, 0xfff1u16, hwnd as isize, Some(token)),
            (WM_VSCROLL, 0x8001, 0, None),
        ] {
            let filter = Win16MessageFilter {
                window: Win16MessageWindow::ThreadOnly,
                min_message: message as u16,
                max_message: message as u16,
                task_queue: Some(queue),
            };
            let typed = Win16WindowInputMessage::Scroll {
                vertical: message == WM_VSCROLL,
                request: 5,
                position,
                control,
            };
            let (response, _receive) = mpsc::channel();
            let post = |parameter| Win16MessageCall::PostThreadMessage {
                message: message as u16,
                w_param: 5,
                l_param: parameter,
                guest_class: None,
            };
            assert_eq!(
                win16_message_calls::execute(
                    state,
                    0,
                    post(Win16MessageParam::GuestBits(0xffff_0000)),
                    &response
                )
                .unwrap(),
                Win16MessageCallResult::Boolean(false)
            );
            assert_eq!(
                win16_message_calls::execute(
                    state,
                    0,
                    post(Win16MessageParam::WindowInput(typed)),
                    &response
                )
                .unwrap(),
                Win16MessageCallResult::Boolean(true)
            );
            let win16_message_loop::MessagePoll::Message(posted) =
                win16_message_loop::peek_message(
                    state,
                    filter,
                    windows_sys::Win32::UI::WindowsAndMessaging::PM_REMOVE as u16,
                )
                .unwrap()
            else {
                panic!("missing typed worker post")
            };
            assert_eq!(
                posted.message.unwrap().l_param,
                Win16MessageParam::WindowInput(typed)
            );
            let packed = usize::from(position) << 16 | 5;
            // SAFETY: The worker owns the queue and the optional HWND stays live through GetMessage.
            assert_ne!(
                unsafe { PostThreadMessageW(thread, message, packed, native_control) },
                0
            );
            let win16_message_loop::MessagePoll::Message(peeked) =
                win16_message_loop::peek_message(state, filter, 0).unwrap()
            else {
                panic!("missing posted scroll on PeekMessage")
            };
            let peeked = peeked.message.unwrap();
            assert_eq!(peeked.source, Win16MessageSource::NativeQueue);
            assert_eq!(peeked.window, None);
            assert_eq!((peeked.message, peeked.w_param), (message as u16, 0));
            assert_eq!(peeked.l_param, Win16MessageParam::WindowInput(typed));
            let win16_message_loop::MessagePoll::Message(removed) =
                win16_message_loop::get_message(state, filter).unwrap()
            else {
                panic!("missing posted scroll on GetMessage")
            };
            assert_eq!(removed.message, Some(peeked));
            assert!(matches!(
                win16_message_loop::peek_message(state, filter, 0).unwrap(),
                win16_message_loop::MessagePoll::Empty
            ));
        }
    });
}
