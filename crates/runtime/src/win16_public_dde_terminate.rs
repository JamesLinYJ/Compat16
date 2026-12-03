//! WM_DDE_TERMINATE has no payload allocation or item atom. Posting the
//! message and receiving the peer's terminating reply are separate events.

use super::{
    GuestWindowPayload, Kind, RuntimeError, Win16HostWindow, Win16MessageCall, Win16State,
};
use crate::{WM_DDE_TERMINATE, Win16MessageParam};
use std::collections::{BTreeMap, BTreeSet};
use win16_abi::Msg16;

impl crate::Win16HostQueuedMessage {
    pub(in crate::win16_runtime) fn dde_terminate_receiver(
        &self,
        handles: &BTreeMap<u16, Win16HostWindow>,
        owned: &BTreeSet<u16>,
    ) -> Result<u16, RuntimeError> {
        handles
            .iter()
            .find_map(|(&guest, &native)| {
                (Some(native) == self.window && owned.contains(&guest)).then_some(guest)
            })
            .ok_or_else(|| {
                RuntimeError::new(
                    Kind::InvalidInput,
                    "queued WM_DDE_TERMINATE has no owned receiving window",
                )
            })
    }
}

impl Win16State {
    pub(in crate::win16_runtime) fn public_dde_terminate_post(
        &self,
        recipient: u16,
        sender: u16,
        l_param: u32,
    ) -> Option<Win16MessageCall> {
        if l_param != 0 {
            return None;
        }
        let window = *self.window_handles.get(&recipient)?;
        let peer = self.owned_dde_window(sender)?;
        if self
            .terminate_receipts
            .peer_retired(peer, window, recipient)
        {
            return None;
        }
        Some(Win16MessageCall::PostMessage {
            window,
            message: WM_DDE_TERMINATE,
            w_param: 0,
            l_param: Win16MessageParam::DdeTerminate { peer },
            guest_class: self
                .window_procedures
                .get(&recipient)
                .map(|procedure| procedure.class),
        })
    }

    pub(in crate::win16_runtime) fn dde_terminate_replay(
        &self,
        msg: &Msg16,
    ) -> super::TerminateReplay {
        let Some(receiver) = self.owned_dde_window(msg.hwnd) else {
            return super::TerminateReplay::Refused;
        };
        self.terminate_receipts.replay(
            receiver,
            msg,
            self.window_handles.get(&msg.w_param).copied(),
        )
    }

    pub(in crate::win16_runtime) fn public_dde_terminate_dispatch(
        &self,
        message: &Msg16,
    ) -> Option<Win16MessageParam> {
        if message.message != WM_DDE_TERMINATE || message.l_param != 0 {
            return None;
        }
        if matches!(
            self.dde_terminate_replay(message),
            super::TerminateReplay::Refused | super::TerminateReplay::Retired
        ) {
            return None;
        }
        let peer = *self.window_handles.get(&message.w_param)?;
        Some(Win16MessageParam::DdeTerminate { peer })
    }

    pub(in crate::win16_runtime) fn public_dde_terminate_callback(
        &mut self,
        receiver: Option<u16>,
        peer: Win16HostWindow,
    ) -> Result<GuestWindowPayload, RuntimeError> {
        if peer.0 == 0
            || self.preparing_dde_receiver().map(|(window, _)| window) != receiver
            || receiver.is_none()
        {
            return Err(RuntimeError::new(
                Kind::InvalidInput,
                "WM_DDE_TERMINATE requires its owned receiving window and live peer",
            ));
        }
        self.public_dde_payload(peer, WM_DDE_TERMINATE, 0)
    }
}
