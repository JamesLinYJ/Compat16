//! Shared native request preparation for SendMessage and the second stage of
//! SendDlgItemMessage. It may translate or validate guest-owned payloads and
//! report compatibility gaps, but it does not begin or send a native request.

use crate::invocation::GuestMessage;

use guest_core::memory::Memory;
use win16_abi::Win16ReturnKind;

use super::{Win16MessageCallContinuation, Win16State, WindowReturn};
use crate::{
    RuntimeError, RuntimeHost, Win16HostStaticIconOperation, Win16MessageCall, Win16WindowOperation,
};

/// An immediate Win16 return or a fully translated native operation. Keeping
/// the operation and continuation together lets a compound caller defer its
/// one native begin until its existing source has reached the required phase.
pub(in crate::win16_runtime) enum SendMessagePreparation {
    Immediate {
        value: u32,
        return_kind: Win16ReturnKind,
    },
    Prepared(Box<PreparedSendMessage>),
}

pub(in crate::win16_runtime) struct PreparedSendMessage {
    pub operation: Win16WindowOperation,
    pub continuation: WindowReturn,
}

pub(in crate::win16_runtime) fn prepare_send_message(
    state: &mut Win16State,
    guest_window: u16,
    message: u16,
    w_param: u16,
    l_param: u32,
    memory: &mut Memory,
    host: &mut impl RuntimeHost,
) -> Result<SendMessagePreparation, RuntimeError> {
    if let Some(call) =
        state.registered_message_call(guest_window, message, w_param, l_param, false)
    {
        return Ok(prepared_message_call(call));
    }
    if matches!(
        message,
        super::super::public_dde::WM_DDE_INITIATE | super::super::public_dde::WM_DDE_ACK
    ) {
        if let Some(call) = state.public_dde_send(guest_window, message, w_param, l_param) {
            return Ok(prepared_message_call(call));
        }
        if message == super::super::public_dde::WM_DDE_INITIATE {
            return Ok(immediate_zero());
        }
        // A later-stage ACK retains the ordinary message route. Its high word may be an HGLOBAL.
    }
    if guest_window == super::HWND_BROADCAST {
        let call = if let Some(kind) = crate::Win16SettingChange::from_raw(message) {
            state
                .setting_name_from_guest(kind, l_param, memory)?
                .map(|name| Win16MessageCall::SendSettingBroadcast { kind, name })
        } else {
            super::broadcast::prepare_broadcast_call(state, message, w_param, l_param, host, true)
        };
        return Ok(match call {
            Some(call) => prepared_message_call(call),
            None => immediate_zero(),
        });
    }
    if super::super::messages_mdi::is_mdi_message(message) {
        let Some(endpoint) = state.mdi_endpoint_for_guest_window(guest_window) else {
            host.report_diagnostic(&crate::Diagnostic::warning(
                crate::DiagnosticKind::CompatibilityGap,
                format!(
                    "Win16 SendMessage MDI message 0x{message:04X} has no verified MDI endpoint"
                ),
            ));
            return Ok(immediate_zero());
        };
        let Some(&window) = state.window_handles.get(&guest_window) else {
            return Ok(immediate_zero());
        };
        let mdi_client =
            matches!(endpoint, crate::Win16MdiEndpoint::Client).then_some((guest_window, window));
        let Some((payload, output)) = state.translate_mdi_message(
            endpoint,
            mdi_client,
            GuestMessage {
                message,
                w_param,
                l_param,
            },
            memory,
            host,
        )?
        else {
            return Ok(immediate_zero());
        };
        return Ok(SendMessagePreparation::Prepared(Box::new(
            PreparedSendMessage {
                operation: Win16WindowOperation::Send {
                    window,
                    message: payload,
                },
                continuation: WindowReturn::Message { output },
            },
        )));
    }

    // Preserve the original Win16 control ABI for a guest subclass. Its call
    // to the saved procedure performs the eventual native control conversion.
    if message >= super::WM_USER && state.native_subclass_procedure(guest_window).is_some() {
        let Some(&window) = state.window_handles.get(&guest_window) else {
            return Ok(immediate_zero());
        };
        return Ok(SendMessagePreparation::Prepared(Box::new(
            PreparedSendMessage {
                operation: Win16WindowOperation::Send {
                    window,
                    message: crate::Win16HostMessage::GuestOpaque {
                        message,
                        w_param,
                        l_param,
                    },
                },
                continuation: WindowReturn::Message {
                    output: super::super::messages::MessageOutput::None,
                },
            },
        )));
    }
    if message >= super::WM_USER
        && !state.window_procedures.contains_key(&guest_window)
        && !state.dialog_procedures.contains_key(&guest_window)
    {
        let identity = state.control_identity(guest_window, None, host)?;
        if let Some(identity) = identity {
            if identity.family != crate::Win16HostControlFamily::Static {
                let payload = state.prepare_control_message(
                    guest_window,
                    GuestMessage {
                        message,
                        w_param,
                        l_param,
                    },
                    None,
                    identity,
                    memory,
                    host,
                )?;
                let Some((payload, output)) = payload else {
                    return Ok(immediate_zero());
                };
                let Some(&window) = state.window_handles.get(&guest_window) else {
                    return Ok(immediate_zero());
                };
                return Ok(SendMessagePreparation::Prepared(Box::new(
                    PreparedSendMessage {
                        operation: Win16WindowOperation::Send {
                            window,
                            message: payload,
                        },
                        continuation: WindowReturn::Message { output },
                    },
                )));
            }
        } else {
            host.report_diagnostic(&crate::Diagnostic::warning(crate::DiagnosticKind::CompatibilityGap,
                format!("Win16 SendMessage 0x{message:04X} has no control-family conversion; returned zero")));
            return Ok(immediate_zero());
        }
    }
    if super::super::messages::is_static_icon_message(message)
        && !state.window_procedures.contains_key(&guest_window)
        && !state.dialog_procedures.contains_key(&guest_window)
    {
        let Some(&window) = state.window_handles.get(&guest_window) else {
            return Ok(immediate_zero());
        };
        let operation = if message == super::WM_USER + 1 {
            Win16HostStaticIconOperation::Get
        } else if w_param == 0 {
            Win16HostStaticIconOperation::Set { icon: None }
        } else if let Some(icon) = state.guest_images.icon(w_param) {
            Win16HostStaticIconOperation::Set { icon: Some(icon) }
        } else {
            // HICON16 is a guest token; an unknown value is not a native HICON.
            return Ok(immediate_zero());
        };
        return Ok(SendMessagePreparation::Prepared(Box::new(
            PreparedSendMessage {
                operation: Win16WindowOperation::StaticIcon {
                    window,
                    procedure: None,
                    operation,
                },
                continuation: WindowReturn::Icon {
                    window: guest_window,
                    message,
                },
            },
        )));
    }

    if super::super::messages::is_window_text_message(message)
        || crate::Win16SettingChange::from_raw(message).is_some()
        || message == super::super::messages::WM_PAINT
        || crate::Win16OwnerDrawMessage::accepts(message)
        || message == super::super::messages::WM_SETFONT
        || matches!(
            message,
            super::WM_NCCALCSIZE
                | super::WM_CTLCOLOR
                | super::super::messages::WM_NCPAINT
                | super::super::window_payloads::window_position_payloads::WM_WINDOWPOSCHANGING
                | super::super::window_payloads::window_position_payloads::WM_WINDOWPOSCHANGED
        )
    {
        let Some(&window) = state
            .window_handles
            .get(&guest_window)
            .filter(|_| guest_window != 0)
        else {
            return Ok(immediate_zero());
        };
        let Some((payload, output)) = state.translate_window_message(
            guest_window,
            GuestMessage {
                message,
                w_param,
                l_param,
            },
            memory,
            host,
            false,
        )?
        else {
            return Ok(immediate_zero());
        };
        return Ok(SendMessagePreparation::Prepared(Box::new(
            PreparedSendMessage {
                operation: Win16WindowOperation::Send {
                    window,
                    message: payload,
                },
                continuation: WindowReturn::Message { output },
            },
        )));
    }

    let Some((target, parameter, guest_class)) =
        state.prepare_message_call(guest_window, message, w_param, l_param, host, true)?
    else {
        return Ok(immediate_zero());
    };
    Ok(prepared_message_call(Win16MessageCall::SendMessage {
        window: target,
        message,
        w_param,
        l_param: parameter,
        guest_class,
    }))
}

fn prepared_message_call(call: Win16MessageCall) -> SendMessagePreparation {
    let continuation = match &call {
        Win16MessageCall::DdeInitiate { client, atoms, .. } => {
            Win16MessageCallContinuation::DdeInitiate {
                client: *client,
                atoms: *atoms,
            }
        }
        _ => Win16MessageCallContinuation::Dword {
            return_kind: Win16ReturnKind::Dword,
        },
    };
    SendMessagePreparation::Prepared(Box::new(PreparedSendMessage {
        operation: Win16WindowOperation::MessageCall(call),
        continuation: WindowReturn::MessageCall(continuation),
    }))
}

fn immediate_zero() -> SendMessagePreparation {
    SendMessagePreparation::Immediate {
        value: 0,
        return_kind: Win16ReturnKind::Dword,
    }
}

#[cfg(test)]
mod tests {
    use crate::invocation::GuestMessage;
    use crate::win16_runtime::messages::MessageOutput;
    use crate::win16_runtime::test_support::{NoHost, tiny_ne_executable};
    use crate::{
        Runtime, Win16HostMessage, Win16HostWindow, Win16MessageParam, Win16ScalarMessage,
    };

    #[test]
    fn child_activate_reaches_the_child_callback_and_default_procedure() {
        // Windows 3.1 Programmer's Reference, vol. 3 p. 93 and vol. 2 p. 209.
        const WM_CHILDACTIVATE: u16 = 0x0022;
        let mut runtime = Runtime::load(&tiny_ne_executable(), &[], br"C:\MDI.NE").unwrap();
        let state = runtime.win16.as_mut().unwrap();
        let native_child = Win16HostWindow(0x10001);
        let child = state.allocate_window_handle(native_child).unwrap();
        state.mdi_children.insert(child);

        for send in [true, false] {
            let (target, param, _) = state
                .prepare_message_call(child, WM_CHILDACTIVATE, 0, 0, &mut NoHost, send)
                .unwrap()
                .unwrap();
            assert_eq!(target, native_child);
            assert!(matches!(param, Win16MessageParam::Scalar(0)));
        }
        let (message, output) = state
            .translate_window_message(
                child,
                GuestMessage {
                    message: WM_CHILDACTIVATE,
                    w_param: 0,
                    l_param: 0,
                },
                &mut runtime.memory,
                &mut NoHost,
                false,
            )
            .unwrap()
            .unwrap();
        assert!(matches!(output, MessageOutput::None));
        assert!(matches!(
            message,
            Win16HostMessage::Scalar {
                kind: Win16ScalarMessage::ChildActivate,
                w_param: 0,
                l_param: 0,
            }
        ));
        let payload = state
            .prepare_window_payload(message, Some(child), None, &mut runtime.memory, &mut NoHost)
            .unwrap();
        assert_eq!(
            (payload.message, payload.w_param, payload.l_param),
            (WM_CHILDACTIVATE, 0, 0)
        );
        assert!(payload.allocation.is_none() && payload.output.is_none());
    }
}
