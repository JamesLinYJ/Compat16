//! Sender HWND16 values in termination messages can outlive their peer's HWND.
use crate::{Win16HostQueuedMessage, Win16HostWindow, Win16MessageParam};
use std::collections::{BTreeMap, BTreeSet};
use win16_abi::Msg16;

#[derive(Default)]
struct Receipt {
    observed: BTreeSet<[u8; Msg16::SIZE]>,
    retired: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::win16_runtime) enum Replay {
    Live,
    Observed,
    Retired,
    Refused,
}

/// The key identifies the receiving window's incarnation, the peer's
/// incarnation, and the original guest alias. The map reserves no HWND16s.
#[derive(Default)]
pub(in crate::win16_runtime) struct TerminateReceipts(
    BTreeMap<(Win16HostWindow, Win16HostWindow, u16), Receipt>,
);

impl TerminateReceipts {
    pub(in crate::win16_runtime) fn posted(
        &mut self,
        receiver: Win16HostWindow,
        peer: Win16HostWindow,
        alias: u16,
    ) {
        self.0.entry((receiver, peer, alias)).or_default();
    }

    pub(in crate::win16_runtime) fn retire_receiver(&mut self, window: Win16HostWindow) {
        self.0.retain(|&(receiver, peer, _), receipt| {
            receipt.retired |= peer == window;
            receiver != window
        });
    }

    pub(in crate::win16_runtime) fn peer_retired(
        &self,
        receiver: Win16HostWindow,
        peer: Win16HostWindow,
        alias: u16,
    ) -> bool {
        self.0
            .get(&(receiver, peer, alias))
            .is_some_and(|receipt| receipt.retired)
    }

    pub(in crate::win16_runtime) fn alias(
        &self,
        receiver: Option<Win16HostWindow>,
        peer: Win16HostWindow,
    ) -> Option<u16> {
        let receiver = receiver?;
        let mut matches = self
            .0
            .range((receiver, peer, 0)..=(receiver, peer, u16::MAX));
        let (&(_, _, alias), _) = matches.next()?;
        matches.next().is_none().then_some(alias)
    }

    pub(in crate::win16_runtime) fn observed(
        &mut self,
        msg: &Win16HostQueuedMessage,
        guest: Msg16,
    ) {
        let Some(receiver) = msg.window else { return };
        let (peer, retired) = match msg.l_param {
            Win16MessageParam::DdeTerminate { peer } => (peer, false),
            Win16MessageParam::DdeTerminateRetired { peer } => (peer, true),
            _ => return,
        };
        let receipt = self.0.entry((receiver, peer, guest.w_param)).or_default();
        receipt.retired |= retired;
        // PM_NOREMOVE repeats the same value; a copied earlier MSG may also be
        // dispatched after a second, distinguishable MSG from this peer.
        receipt.observed.insert(guest.encode());
    }

    pub(in crate::win16_runtime) fn replay(
        &self,
        receiver: Win16HostWindow,
        msg: &Msg16,
        binding: Option<Win16HostWindow>,
    ) -> Replay {
        let bytes = msg.encode();
        let mut exact = None;
        let mut historical = false;
        for (&(_, peer, alias), receipt) in self.0.range(
            (receiver, Win16HostWindow(0), 0)..=(receiver, Win16HostWindow(u64::MAX), u16::MAX),
        ) {
            if alias != msg.w_param {
                continue;
            }
            let retired = receipt.retired || binding != Some(peer);
            historical |= retired;
            if receipt.observed.contains(&bytes) {
                if exact.is_some() || binding.is_some_and(|live| live != peer) {
                    return Replay::Refused;
                }
                exact = Some(if retired {
                    Replay::Retired
                } else {
                    Replay::Observed
                });
            }
        }
        exact.unwrap_or(if historical {
            Replay::Refused
        } else {
            Replay::Live
        })
    }
}
