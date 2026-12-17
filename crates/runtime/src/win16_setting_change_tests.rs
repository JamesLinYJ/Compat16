//! Windows 3.1 Programmer's Reference, volume 3, WM_WININICHANGE and WM_DEVMODECHANGE.
use crate::invocation::GuestMessage;

use super::MessageOutput;
use crate::win16_runtime::message_calls::{SendMessagePreparation, prepare_send_message};
use crate::win16_runtime::test_support::{NoHost, tiny_ne_executable};
use crate::{
    Runtime, Win16HostDialogMessage, Win16HostMessage, Win16HostWindow, Win16SettingChange,
    Win16WindowOperation,
};

#[test]
fn setting_change_preserves_name_nullness_and_ansi_bytes_in_window_and_dialog_calls() {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], br"C:\SETTINGS.NE").unwrap();
    let state = runtime.win16.as_mut().unwrap();
    let receiver = Win16HostWindow(0x10001);
    let target = state.allocate_window_handle(receiver).unwrap();

    for kind in [Win16SettingChange::Profile, Win16SettingChange::DeviceMode] {
        for source in [None, Some(&b""[..]), Some(&b"\x82\xa0Printer"[..])] {
            if source.is_none() && kind == Win16SettingChange::DeviceMode {
                continue;
            }
            let named = Win16HostMessage::SettingChange {
                kind,
                name: source.map(<[u8]>::to_vec),
            };
            let payload = state
                .prepare_window_payload(named, Some(target), None, &mut runtime.memory, &mut NoHost)
                .unwrap();
            assert_eq!((payload.message, payload.w_param), (kind.message_id(), 0));
            assert_eq!(payload.l_param == 0, source.is_none());
            assert_eq!(payload.allocation.is_some(), source.is_some());
            assert!(payload.output.is_none());

            let send = prepare_send_message(
                state,
                target,
                kind.message_id(),
                0,
                payload.l_param,
                &mut runtime.memory,
                &mut NoHost,
            )
            .unwrap();
            let SendMessagePreparation::Prepared(request) = send else {
                panic!("expected a prepared message")
            };
            let Win16WindowOperation::Send { window, message } = request.operation else {
                panic!("setting notification must use synchronous typed delivery");
            };
            assert_eq!(window, receiver);
            assert!(
                matches!(&message, Win16HostMessage::SettingChange { kind: id, name }
                if *id == kind && name.as_deref() == source)
            );

            let dialog = state
                .prepare_dialog_callback_payload(
                    Win16HostDialogMessage::Message(message),
                    &mut runtime.memory,
                    &mut NoHost,
                )
                .unwrap();
            assert_eq!((dialog.message, dialog.w_param), (kind.message_id(), 0));
            assert_eq!(dialog.l_param == 0, source.is_none());
            if let Some(bytes) = source {
                assert_ne!(dialog.l_param, payload.l_param);
                let mut terminated = bytes.to_vec();
                terminated.push(0);
                let ptr = state.selectors.pointer_from_far(dialog.l_param).unwrap();
                let mut actual = vec![0xff; terminated.len()];
                state
                    .selectors
                    .read(&runtime.memory, ptr, &mut actual)
                    .unwrap();
                assert_eq!(actual, terminated);
            }
            for retained_procedure in [false, true] {
                let (default, output) = state
                    .translate_window_message(
                        target,
                        GuestMessage {
                            message: kind.message_id(),
                            w_param: 0,
                            l_param: dialog.l_param,
                        },
                        &mut runtime.memory,
                        &mut NoHost,
                        retained_procedure,
                    )
                    .unwrap()
                    .unwrap();
                assert!(matches!(output, MessageOutput::None));
                assert!(
                    matches!(default, Win16HostMessage::SettingChange { kind: id, name }
                    if id == kind && name.as_deref() == source)
                );
            }
        }
    }
}

#[test]
fn device_change_needs_a_pointer_and_setting_names_cannot_embed_nul() {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], br"C:\SETTINGS.NE").unwrap();
    let state = runtime.win16.as_mut().unwrap();
    let target = state
        .allocate_window_handle(Win16HostWindow(0x10001))
        .unwrap();
    let kind = Win16SettingChange::DeviceMode;
    let send = prepare_send_message(
        state,
        target,
        kind.message_id(),
        0,
        0,
        &mut runtime.memory,
        &mut NoHost,
    )
    .unwrap();
    assert!(matches!(
        send,
        SendMessagePreparation::Immediate { value: 0, .. }
    ));
    for (kind, name) in [
        (kind, None),
        (Win16SettingChange::Profile, Some(b"a\0b".to_vec())),
    ] {
        assert!(
            state
                .prepare_window_payload(
                    Win16HostMessage::SettingChange { kind, name },
                    Some(target),
                    None,
                    &mut runtime.memory,
                    &mut NoHost
                )
                .is_err()
        );
    }
}

#[test]
fn synchronous_setting_broadcast_snapshots_the_guest_name_before_delivery() {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], b"SETTINGS.NE").unwrap();
    let state = runtime.win16.as_mut().unwrap();
    let ptr = state
        .selectors
        .pointer_from_raw(guest_core::Selector(runtime.cpu.regs.ds), 0x10)
        .unwrap();
    for kind in [Win16SettingChange::Profile, Win16SettingChange::DeviceMode] {
        for source in [None, Some(b"".as_slice()), Some(b"devices".as_slice())] {
            let l_param = if let Some(name) = source {
                let mut bytes = name.to_vec();
                bytes.push(0);
                state
                    .selectors
                    .write(&mut runtime.memory, ptr, &bytes)
                    .unwrap();
                ptr.far_value()
            } else {
                0
            };
            let prepared = prepare_send_message(
                state,
                u16::MAX,
                kind.message_id(),
                0,
                l_param,
                &mut runtime.memory,
                &mut NoHost,
            )
            .unwrap();
            if kind == Win16SettingChange::DeviceMode && source.is_none() {
                assert!(matches!(
                    prepared,
                    SendMessagePreparation::Immediate { value: 0, .. }
                ));
                continue;
            }
            state
                .selectors
                .write(&mut runtime.memory, ptr, b"X\0")
                .unwrap();
            let SendMessagePreparation::Prepared(request) = prepared else {
                panic!("expected a prepared message")
            };
            let Win16WindowOperation::MessageCall(crate::Win16MessageCall::SendSettingBroadcast {
                kind: sent,
                name,
            }) = request.operation
            else {
                panic!("expected an owned synchronous broadcast")
            };
            assert_eq!((sent, name.as_deref()), (kind, source));
        }
        // A bad selector cannot be treated as a native string or as NULL.
        assert!(
            prepare_send_message(
                state,
                u16::MAX,
                kind.message_id(),
                0,
                0xffff_0008,
                &mut runtime.memory,
                &mut NoHost
            )
            .is_err()
        );
    }
}
