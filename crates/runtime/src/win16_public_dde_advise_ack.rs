//! Posted item ACKs use a transfer registered by WM_DDE_ADVISE. The same
//! message number is also used for synchronous initiation and for HGLOBAL
//! acknowledgments of WM_DDE_EXECUTE.
use super::{Kind, RuntimeError, Win16HostWindow, Win16MessageCall, Win16State};
use crate::win16_host_message_calls::Win16MessageCallContinuation;
use crate::win16_runtime::windows::{WindowOperationCompletionPhase, WindowReturn};
use crate::{
    WM_DDE_ACK, Win16ClassicDdeTransferId as Transfer, Win16HostQueuedMessage,
    Win16MessageCallResult, Win16MessageParam, Win16WindowResult,
};
use guest_core::memory::Memory;
use std::collections::{BTreeMap, BTreeSet};
use win16_abi::{Msg16, Point16, Win16ReturnKind};

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
struct Route {
    owner: guest_core::OwnerId,
    client: Win16HostWindow,
    server: Win16HostWindow,
    item: u16,
}

#[derive(Default)]
pub(in crate::win16_runtime) struct AdviseAcks {
    // Identical repeated peeks must not restore a server's already answered request.
    requests: BTreeMap<Transfer, Route>,
    unanswered: BTreeMap<Route, BTreeSet<Transfer>>,
    observed: BTreeMap<(Route, Transfer), Msg16>,
}

impl AdviseAcks {
    fn pending(&self, route: Route) -> Option<Transfer> {
        let entries = self.unanswered.get(&route)?;
        let first = entries.first()?;
        (entries.len() == 1).then_some(*first)
    }

    pub(in crate::win16_runtime) fn has_received_transfer(&self, transfer: Transfer) -> bool {
        self.requests.contains_key(&transfer)
    }

    fn answer(&mut self, route: Route, id: Transfer) -> bool {
        let Some(entries) = self.unanswered.get_mut(&route) else {
            return false;
        };
        let removed = entries.remove(&id);
        if entries.is_empty() {
            self.unanswered.remove(&route);
        }
        removed
    }

    pub(in crate::win16_runtime) fn retire_window(&mut self, window: Win16HostWindow) {
        self.requests
            .retain(|_, route| route.client != window && route.server != window);
        self.unanswered
            .retain(|route, _| route.client != window && route.server != window);
        // A copied ACK remains historical message data for its live recipient.
        self.observed.retain(|(route, _), _| route.client != window);
    }
}

impl Win16State {
    pub(in crate::win16_runtime) fn observe_public_dde_advise_for_ack(
        &mut self,
        server: Win16HostWindow,
        client: Win16HostWindow,
        item: u16,
        transfer: Transfer,
    ) {
        let Some(owner) = self.tasks.current() else {
            return;
        };
        let route = Route {
            owner,
            client,
            server,
            item,
        };
        if let std::collections::btree_map::Entry::Vacant(entry) =
            self.public_advise_acks.requests.entry(transfer)
        {
            entry.insert(route);
            self.public_advise_acks
                .unanswered
                .entry(route)
                .or_default()
                .insert(transfer);
        }
    }

    pub(in crate::win16_runtime) fn public_dde_advise_ack_post(
        &self,
        recipient: u16,
        sender: u16,
        l_param: u32,
    ) -> Option<Win16MessageCall> {
        let server = self.owned_dde_window(sender)?;
        let client = *self.window_handles.get(&recipient)?;
        let item = (l_param >> 16) as u16;
        let status = l_param as u16;
        let transfer = self.public_advise_acks.pending(Route {
            owner: self.tasks.current()?,
            client,
            server,
            item,
        })?;
        Some(Win16MessageCall::PostMessage {
            window: client,
            message: WM_DDE_ACK,
            w_param: 0,
            l_param: Win16MessageParam::DdeAdviseAck {
                peer: server,
                item,
                status,
                transfer,
            },
            guest_class: self
                .window_procedures
                .get(&recipient)
                .map(|procedure| procedure.class),
        })
    }

    pub(in crate::win16_runtime) fn public_advise_ack_for_dispatch(
        &self,
        msg: &Msg16,
    ) -> Option<Win16MessageParam> {
        let owner = self.tasks.current()?;
        let client = self.owned_dde_window(msg.hwnd)?;
        let binding = self.window_handles.get(&msg.w_param).copied();
        let mut matches =
            self.public_advise_acks
                .observed
                .iter()
                .filter(|((route, _), observed)| {
                    route.owner == owner && route.client == client && **observed == *msg
                });
        let (&(route, transfer), _) = matches.next()?;
        if matches.next().is_some() || binding.is_some_and(|window| window != route.server) {
            return None;
        }
        Some(Win16MessageParam::DdeAdviseAck {
            peer: route.server,
            item: route.item,
            status: msg.l_param as u16,
            transfer,
        })
    }

    pub(in crate::win16_runtime) fn project_public_advise_ack(
        &mut self,
        frame_id: u64,
        memory: &mut Memory,
    ) -> Result<Option<(u32, Win16ReturnKind)>, RuntimeError> {
        let Some(completion) = self
            .window_operations
            .last()
            .filter(|f| f.id == frame_id)
            .and_then(|f| f.completion.as_ref())
        else {
            return Ok(None);
        };
        let value = match (&completion.continuation, &completion.result) {
            (
                WindowReturn::MessageCall(Win16MessageCallContinuation::DdeAdviseAckPost {
                    owner,
                    server,
                    client,
                    item,
                    status,
                    transfer,
                }),
                Win16WindowResult::MessageCall(Win16MessageCallResult::Boolean(posted)),
            ) => {
                let (route, transfer, positive, posted) = (
                    Route {
                        owner: *owner,
                        client: *client,
                        server: *server,
                        item: *item,
                    },
                    *transfer,
                    status & 0x8000 != 0,
                    *posted,
                );
                if posted && self.public_advise_acks.answer(route, transfer) {
                    self.retire_received_dde_advise(transfer, positive)?;
                }
                u32::from(posted)
            }
            (
                WindowReturn::GetMessage { output, queue }
                | WindowReturn::PeekMessage { output, queue, .. },
                Win16WindowResult::QueuedMessage(delivery),
            ) if delivery.message.is_some_and(|m| {
                m.message == WM_DDE_ACK
                    || matches!(m.l_param, Win16MessageParam::DdeAdviseAck { .. })
            }) =>
            {
                if delivery.drop_files.is_some() || delivery.dde_advise.is_some() {
                    return Err(invalid_ack());
                }
                self.received_dde_task_queue(*queue)?;
                let output = output.try_clone()?;
                let message = delivery.message.ok_or_else(invalid_ack)?;
                self.project_queued_advise_ack(message, &output, memory)?;
                1
            }
            _ => return Ok(None),
        };
        let completion = self
            .window_operations
            .last_mut()
            .filter(|f| f.id == frame_id)
            .and_then(|f| f.completion.as_mut())
            .ok_or_else(invalid_ack)?;
        completion.journal.phase = WindowOperationCompletionPhase::GuestProjected {
            value,
            return_kind: Win16ReturnKind::Word,
        };
        Ok(Some((value, Win16ReturnKind::Word)))
    }

    fn project_queued_advise_ack(
        &mut self,
        message: Win16HostQueuedMessage,
        output: &crate::win16_runtime::guest_ranges::GuestOutputRange,
        memory: &mut Memory,
    ) -> Result<(), RuntimeError> {
        let Win16MessageParam::DdeAdviseAck {
            peer,
            item,
            status,
            transfer,
        } = message.l_param
        else {
            return Err(invalid_ack());
        };
        message.checked_queue_target(&self.registered_window_messages)?;
        let client = message.window.ok_or_else(invalid_ack)?;
        let hwnd =
            message.dde_terminate_receiver(&self.window_handles, &self.owned_window_handles)?;
        let route = Route {
            owner: self.tasks.current().ok_or_else(invalid_ack)?,
            client,
            server: peer,
            item,
        };
        let existing = self
            .public_advise_acks
            .observed
            .get(&(route, transfer))
            .copied();
        if existing.is_none() && !self.posted_dde_advise_matches(client, peer, item, transfer) {
            return Err(invalid_ack());
        }
        let w_param = match existing {
            Some(old) => old.w_param,
            None => self.map_window_handle(peer, false)?,
        };
        let guest = Msg16 {
            hwnd,
            message: WM_DDE_ACK,
            w_param,
            l_param: u32::from(status) | (u32::from(item) << 16),
            time: message.time,
            pt: Point16 {
                x: message.point.x as i16,
                y: message.point.y as i16,
            },
        };
        if existing.is_some_and(|old| old != guest) {
            return Err(invalid_ack());
        }
        crate::win16_runtime::guest_ranges::commit_guest_output(
            self,
            memory,
            output,
            &guest.encode(),
        )?;
        if existing.is_none() {
            if !self.acknowledge_posted_dde_advise(
                client,
                peer,
                item,
                transfer,
                status & 0x8000 != 0,
            )? {
                return Err(invalid_ack());
            }
            self.public_advise_acks
                .observed
                .insert((route, transfer), guest);
        }
        Ok(())
    }
}

fn invalid_ack() -> RuntimeError {
    RuntimeError::new(
        Kind::InvalidInput,
        "posted WM_DDE_ACK does not match its advisory transfer and receiver",
    )
}
