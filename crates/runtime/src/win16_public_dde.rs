//! USER's typed DDE initiation and termination routes. Data-stage ACKs have a different layout.
use super::Win16State;
use super::window_payloads::GuestWindowPayload;
use super::windows::{
    ForwardedWindowMessage, WindowCallbackContinuation, WindowCallbackEntryPhase,
    WindowOperationLifecycle, WindowReturn,
};
use crate::win16_host_message_calls::Win16MessageCallContinuation;
use crate::{
    DiagnosticKind as Kind, RuntimeError, Win16DdeAtomPair, Win16HostMessage, Win16HostWindow,
    Win16MessageCall,
};

pub(super) const WM_DDE_INITIATE: u16 = 0x03e0;
pub(super) const WM_DDE_ACK: u16 = 0x03e4;

fn atom_pair(value: u32) -> Win16DdeAtomPair {
    Win16DdeAtomPair {
        application: value as u16,
        topic: (value >> 16) as u16,
    }
}

impl Win16State {
    pub(super) fn owned_dde_window(&self, guest: u16) -> Option<Win16HostWindow> {
        if !self.owned_window_handles.contains(&guest) {
            return None;
        }
        self.window_handles.get(&guest).copied()
    }

    fn preparing_dde_receiver(&self) -> Option<(u16, Win16HostWindow)> {
        let frame = self.window_callbacks.last()?;
        if frame.entry_phase != WindowCallbackEntryPhase::Preparing
            || frame.host_operation.is_none()
        {
            return None;
        }
        let (receiver, native) = match frame.continuation {
            WindowCallbackContinuation::Host {
                window,
                native_window,
                ..
            }
            | WindowCallbackContinuation::HostDialog {
                window,
                native_window,
                ..
            } => (window, native_window),
            _ => return None,
        };
        (self.owned_dde_window(receiver) == Some(native)).then_some((receiver, native))
    }

    fn active_dde_source(&self) -> Option<(ForwardedWindowMessage, Win16HostWindow)> {
        let frame = self.window_callbacks.last()?;
        if frame.entry_phase != WindowCallbackEntryPhase::GuestCallback {
            return None;
        }
        let receiver = match frame.continuation {
            WindowCallbackContinuation::Host { window, .. }
            | WindowCallbackContinuation::HostDialog { window, .. }
                if frame.host_operation.is_some() =>
            {
                window
            }
            WindowCallbackContinuation::GuestProcedureCall {
                forwarded: Some(source),
            } => source.window,
            _ => return None,
        };
        let source = self.active_window_message(
            receiver,
            frame.payload.message,
            frame.payload.w_param,
            frame.payload.l_param,
        )?;
        let peer = source.public_dde_peer?;
        (self.owned_dde_window(receiver) == Some(source.native_window)
            && self.window_handles.get(&source.w_param) == Some(&peer))
        .then_some((source, peer))
    }

    pub(super) fn active_public_dde_message(
        &self,
        window: u16,
        message: u16,
        w_param: u16,
        l_param: u32,
    ) -> Option<Win16HostMessage> {
        let (source, peer) = self.active_dde_source()?;
        if (window, message, w_param, l_param)
            != (
                source.window,
                source.message,
                source.w_param,
                source.l_param,
            )
        {
            return None;
        }
        let atoms = atom_pair(source.l_param);
        match message {
            crate::WM_DDE_TERMINATE if source.l_param == 0 => {
                Some(Win16HostMessage::DdeTerminate { peer })
            }
            WM_DDE_INITIATE => Some(Win16HostMessage::DdeInitiate {
                client: peer,
                atoms,
            }),
            WM_DDE_ACK => Some(Win16HostMessage::DdeInitiateAck {
                server: peer,
                atoms,
            }),
            _ => None,
        }
    }

    pub(super) fn public_dde_send(
        &self,
        destination: u16,
        message: u16,
        sender: u16,
        l_param: u32,
    ) -> Option<Win16MessageCall> {
        let local = self.owned_dde_window(sender)?;
        let atoms = atom_pair(l_param);
        match message {
            WM_DDE_INITIATE if atoms.is_request() => {
                let server = if destination == u16::MAX {
                    None
                } else {
                    Some(*self.window_handles.get(&destination)?)
                };
                Some(Win16MessageCall::DdeInitiate {
                    server,
                    client: local,
                    atoms,
                })
            }
            WM_DDE_ACK => {
                let (source, client) = self.active_dde_source()?;
                if source.message != WM_DDE_INITIATE
                    || source.w_param != destination
                    || !atom_pair(source.l_param).accepts(atoms)
                {
                    return None;
                }
                Some(Win16MessageCall::DdeInitiateAck {
                    client,
                    server: local,
                    atoms,
                })
            }
            _ => None,
        }
    }

    pub(super) fn public_dde_callback(
        &mut self,
        receiver: Option<u16>,
        message: u16,
        peer: Win16HostWindow,
        atoms: Win16DdeAtomPair,
    ) -> Result<GuestWindowPayload, RuntimeError> {
        let invalid = || {
            RuntimeError::new(
                Kind::InvalidInput,
                "DDE handshake does not match its live USER window or initiation",
            )
        };
        let (window, native) = self.preparing_dde_receiver().ok_or_else(invalid)?;
        if receiver != Some(window) || peer.0 == 0 {
            return Err(invalid());
        }
        match message {
            WM_DDE_INITIATE if atoms.is_request() => {}
            WM_DDE_ACK => {
                // Select the innermost active send for this client before checking its
                // filter. A nested mismatch cannot consume an older wildcard exchange.
                let request = self.window_operations.iter().rev().find_map(|operation| {
                    if operation.lifecycle != WindowOperationLifecycle::Started {
                        return None;
                    }
                    match operation.result.as_ref()? {
                        WindowReturn::MessageCall(Win16MessageCallContinuation::DdeInitiate {
                            client,
                            atoms,
                        }) if *client == native => Some(*atoms),
                        _ => None,
                    }
                });
                if !request.is_some_and(|request| request.accepts(atoms)) {
                    return Err(invalid());
                }
            }
            _ => return Err(invalid()),
        }
        self.public_dde_payload(
            peer,
            message,
            u32::from(atoms.application) | (u32::from(atoms.topic) << 16),
        )
    }

    fn public_dde_payload(
        &mut self,
        peer: Win16HostWindow,
        message: u16,
        l_param: u32,
    ) -> Result<GuestWindowPayload, RuntimeError> {
        let alias = self.map_window_handle(peer, false)?;
        self.window_callbacks
            .last_mut()
            .ok_or_else(|| {
                RuntimeError::new(
                    Kind::InternalInvariant,
                    "typed DDE callback lost its window frame",
                )
            })?
            .public_dde_peer = Some(peer);
        Ok(GuestWindowPayload {
            message,
            w_param: alias,
            l_param,
            allocation: None,
            output: None,
            callback_dc: None,
            command_control: None,
            command_parent: None,
            common_dialog_request: None,
        })
    }
}

#[path = "win16_public_dde_advise_ack.rs"]
mod advise_ack;
pub(super) use advise_ack::ItemAcks;
#[path = "win16_public_dde_request_post.rs"]
mod request_post;
pub(super) use request_post::PostedDdeRequests;
#[path = "win16_public_dde_data_post.rs"]
mod data_post;
pub(super) use data_post::PostedDdeBlocks;
#[path = "win16_public_dde_advise_post.rs"]
mod advise_post;
pub(super) use advise_post::PostedDdeAdvises;

#[path = "win16_public_dde_terminate_receipts.rs"]
mod terminate_receipts;
pub(super) use terminate_receipts::{TerminateReceipts, Replay as TerminateReplay};
#[path = "win16_public_dde_terminate.rs"]
mod terminate;

#[cfg(test)]
#[path = "win16_public_dde_tests.rs"]
pub(in crate::win16_runtime) mod tests;
