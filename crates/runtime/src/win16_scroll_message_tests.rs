use super::{SendMessagePreparation, prepare_send_message};
use crate::win16_runtime::messages::MessageOutput;
use crate::win16_runtime::test_support::{NoHost, tiny_ne_executable};
use crate::{
    Runtime, Win16HostMessage, Win16HostPoint, Win16HostQueuedMessage, Win16HostWindow,
    Win16MessageCall, Win16MessageParam, Win16MessageSource, Win16WindowInputMessage,
    Win16WindowOperation,
};
use win16_abi::{Msg16, SegmentedPointer};

const WM_HSCROLL: u16 = 0x0114;
const WM_VSCROLL: u16 = 0x0115;

#[test]
fn send_post_and_default_procedure_translate_both_scroll_directions() {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], br"C:\SCROLL.NE").unwrap();
    let state = runtime.win16.as_mut().unwrap();
    let receiver = Win16HostWindow(0x10001);
    let target = state.allocate_window_handle(receiver).unwrap();
    let native_control = Win16HostWindow(0x1_2345_8001);
    let control = state.allocate_window_handle(native_control).unwrap();
    assert_ne!(control, native_control.0 as u16);

    for (message, vertical) in [(WM_HSCROLL, false), (WM_VSCROLL, true)] {
        for (request, position) in [(4, 0x1234u16), (5, 0x8001), (1, 0xffff)] {
            for (hwnd, control_token) in [(0, None), (control, Some(native_control))] {
                let l_param = (u32::from(hwnd) << 16) | u32::from(position);
                let expected = Win16WindowInputMessage::Scroll {
                    vertical,
                    request,
                    position,
                    control: control_token,
                };

                let send = prepare_send_message(
                    state,
                    target,
                    message,
                    request,
                    l_param,
                    &mut runtime.memory,
                    &mut NoHost,
                )
                .unwrap();
                let SendMessagePreparation::Prepared {
                    operation:
                        Win16WindowOperation::MessageCall(Win16MessageCall::SendMessage {
                            window,
                            message: id,
                            w_param,
                            l_param: parameter,
                            ..
                        }),
                    ..
                } = send
                else {
                    panic!("expected a typed SendMessage operation")
                };
                assert_eq!((window, id, w_param), (receiver, message, request));
                assert_eq!(parameter, Win16MessageParam::WindowInput(expected));

                let (window, parameter, _) = state
                    .prepare_message_call(target, message, request, l_param, &mut NoHost, false)
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    (window, parameter),
                    (receiver, Win16MessageParam::WindowInput(expected))
                );

                let (default_message, output) = state
                    .translate_window_message(
                        target,
                        message,
                        request,
                        l_param,
                        &mut runtime.memory,
                        &mut NoHost,
                        false,
                    )
                    .unwrap()
                    .unwrap();
                assert!(
                    matches!(default_message, Win16HostMessage::WindowInput(input) if input == expected)
                );
                assert!(matches!(output, MessageOutput::None));
            }
        }
    }
}

#[test]
fn an_unmapped_scroll_control_is_rejected_before_send_or_post() {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], br"C:\SCROLL.NE").unwrap();
    let state = runtime.win16.as_mut().unwrap();
    let target = state
        .allocate_window_handle(Win16HostWindow(0xfffe))
        .unwrap();
    assert!(!state.window_handles.contains_key(&0xfffe));
    for message in [WM_HSCROLL, WM_VSCROLL] {
        let l_param = 0xfffe_4321;
        let send = prepare_send_message(
            state,
            target,
            message,
            5,
            l_param,
            &mut runtime.memory,
            &mut NoHost,
        )
        .unwrap();
        assert!(matches!(
            send,
            SendMessagePreparation::Immediate { value: 0, .. }
        ));
        assert!(
            state
                .prepare_message_call(target, message, 5, l_param, &mut NoHost, false)
                .unwrap()
                .is_none()
        );
        assert!(
            state
                .translate_window_message(
                    target,
                    message,
                    5,
                    l_param,
                    &mut runtime.memory,
                    &mut NoHost,
                    false,
                )
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn callback_and_embedded_queue_msg_reconstruct_guest_words_and_a_stable_borrowed_control() {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], br"C:\SCROLL.NE").unwrap();
    let state = runtime.win16.as_mut().unwrap();
    let receiver = Win16HostWindow(0x1_0001);
    let target = state.allocate_window_handle(receiver).unwrap();
    let native_control = Win16HostWindow(0x1_2345_8001);
    let output = SegmentedPointer::new(state.instance_selector, 0x40);
    let mut first_control = None;

    for (message, vertical) in [(WM_HSCROLL, false), (WM_VSCROLL, true)] {
        for (request, position) in [(4, 0x7fffu16), (5, 0x8001), (1, 0xfffe)] {
            for control in [None, Some(native_control)] {
                let input = Win16WindowInputMessage::Scroll {
                    vertical,
                    request,
                    position,
                    control,
                };
                let callback = state
                    .prepare_window_payload(
                        Win16HostMessage::WindowInput(input),
                        Some(target),
                        None,
                        &mut runtime.memory,
                        &mut NoHost,
                    )
                    .unwrap();
                assert_eq!(
                    (callback.message, callback.w_param, callback.l_param as u16),
                    (message, request, position)
                );
                let guest_control = (callback.l_param >> 16) as u16;
                if control.is_some() {
                    assert_ne!(guest_control, 0);
                    assert_ne!(guest_control, native_control.0 as u16);
                    assert_eq!(
                        state.window_handles.get(&guest_control),
                        Some(&native_control)
                    );
                    assert!(!state.owned_window_handles.contains(&guest_control));
                    assert_eq!(*first_control.get_or_insert(guest_control), guest_control);
                } else {
                    assert_eq!(guest_control, 0);
                }

                let queued = Win16HostQueuedMessage {
                    source: Win16MessageSource::NativeQueue,
                    window: Some(receiver),
                    message,
                    w_param: request,
                    l_param: Win16MessageParam::WindowInput(input),
                    time: 913,
                    point: Win16HostPoint { x: 17, y: -23 },
                };
                assert_eq!(
                    state
                        .write_queued_message(output, Some(queued), false, &mut runtime.memory)
                        .unwrap(),
                    1
                );
                let msg = Msg16::read_from(&state.selectors, &runtime.memory, output).unwrap();
                assert_eq!(
                    (msg.hwnd, msg.message, msg.w_param, msg.l_param),
                    (target, message, request, callback.l_param)
                );
                assert_eq!((msg.time, msg.pt.x, msg.pt.y), (913, 17, -23));
            }
        }
    }
}

#[test]
fn every_window_input_message_id_matches_the_guest_codec_on_null_parameters() {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], br"C:\SCROLL.NE").unwrap();
    let state = runtime.win16.as_mut().unwrap();
    for message in u16::MIN..=u16::MAX {
        let input = state.window_input_from_guest(message, 0, 0);
        assert_eq!(
            Win16WindowInputMessage::accepts(message),
            input.is_some(),
            "classifier and guest decoder disagree on {message:#06x}"
        );
        if let Some(input) = input {
            assert_eq!(input.message_id(), message);
            assert_eq!(state.window_input_to_guest(input).unwrap(), (message, 0, 0));
        }
    }
}
