//! Posted item ACKs settle one matching POKE, DATA, ADVISE, UNADVISE, or rejected REQUEST. The same
//! message number is also used for synchronous initiation and for HGLOBAL
//! acknowledgments of WM_DDE_EXECUTE.
use super::{Kind, RuntimeError, Win16HostWindow, Win16MessageCall, Win16State};
use crate::win16_host_message_calls::Win16MessageCallContinuation;
use crate::win16_runtime::windows::{
    DdeDispatchKind, WindowOperationCompletionPhase, WindowReturn,
};
use crate::{
    WM_DDE_ACK, Win16ClassicDdeTransferId as Transfer, Win16DdeItemAck,
    Win16DdeItemAckKind as ItemKind, Win16HostQueuedMessage, Win16MessageCallResult,
    Win16MessageParam, Win16WindowResult,
};
use guest_core::memory::Memory;
use std::collections::{BTreeMap, BTreeSet};
use win16_abi::{Msg16, Point16, Win16ReturnKind};

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
struct Route {
    owner: guest_core::OwnerId,
    ack_recipient: Win16HostWindow,
    ack_sender: Win16HostWindow,
    item: u16,
}

type ItemTransfer = (ItemKind, Transfer);

#[derive(Default)]
pub(in crate::win16_runtime) struct ItemAcks {
    // Identical repeated peeks must not restore a server's already answered request.
    requests: BTreeMap<ItemTransfer, Route>,
    unanswered: BTreeMap<Route, BTreeSet<ItemTransfer>>,
    observed: BTreeMap<(Route, ItemTransfer), Msg16>,
}

impl ItemAcks {
    fn pending(&self, route: Route) -> Option<ItemTransfer> {
        let entries = self.unanswered.get(&route)?;
        let first = entries.first()?;
        (entries.len() == 1).then_some(*first)
    }

    pub(in crate::win16_runtime) fn has_received_transfer(&self, transfer: Transfer) -> bool {
        self.requests.contains_key(&(ItemKind::Advise, transfer))
    }

    pub(in crate::win16_runtime) fn has_received_data_transfer(&self, transfer: Transfer) -> bool {
        self.requests.contains_key(&(ItemKind::Data, transfer))
    }

    pub(in crate::win16_runtime) fn has_received_poke_transfer(&self, transfer: Transfer) -> bool {
        self.requests
            .keys()
            .any(|(kind, id)| matches!(kind, ItemKind::Poke { .. }) && *id == transfer)
    }

    pub(in crate::win16_runtime) fn has_received_request_transfer(
        &self,
        transfer: Transfer,
    ) -> bool {
        self.requests
            .keys()
            .any(|(kind, id)| matches!(kind, ItemKind::Request { .. }) && *id == transfer)
    }

    pub(in crate::win16_runtime) fn has_received_unadvise_transfer(
        &self,
        transfer: Transfer,
    ) -> bool {
        self.requests
            .keys()
            .any(|(kind, id)| matches!(kind, ItemKind::Unadvise { .. }) && *id == transfer)
    }

    fn answer(&mut self, route: Route, id: ItemTransfer) -> bool {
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
            .retain(|_, route| route.ack_recipient != window && route.ack_sender != window);
        self.unanswered
            .retain(|route, _| route.ack_recipient != window && route.ack_sender != window);
        // A copied ACK remains historical message data for its live recipient.
        self.observed
            .retain(|(route, _), _| route.ack_recipient != window);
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
        self.observe_public_dde_item_for_ack(server, client, item, (ItemKind::Advise, transfer));
    }

    pub(in crate::win16_runtime) fn observe_public_dde_data_for_ack(
        &mut self,
        receiver: Win16HostWindow,
        sender: Win16HostWindow,
        item: u16,
        transfer: Transfer,
    ) {
        self.observe_public_dde_item_for_ack(receiver, sender, item, (ItemKind::Data, transfer));
    }

    pub(in crate::win16_runtime) fn observe_public_dde_poke_for_ack(
        &mut self,
        receiver: Win16HostWindow,
        sender: Win16HostWindow,
        item: u16,
        transfer: Transfer,
    ) {
        if !self
            .public_dde_item_acks
            .has_received_poke_transfer(transfer)
        {
            self.observe_public_dde_item_for_ack(
                receiver,
                sender,
                item,
                (
                    ItemKind::Poke {
                        original_item: item,
                    },
                    transfer,
                ),
            );
        }
    }

    pub(in crate::win16_runtime) fn observe_public_dde_request_for_ack(
        &mut self,
        server: Win16HostWindow,
        client: Win16HostWindow,
        item: u16,
        transfer: Transfer,
    ) {
        if !self
            .public_dde_item_acks
            .has_received_request_transfer(transfer)
        {
            self.observe_public_dde_item_for_ack(
                server,
                client,
                item,
                (
                    ItemKind::Request {
                        original_item: item,
                    },
                    transfer,
                ),
            );
        }
    }

    pub(in crate::win16_runtime) fn observe_public_dde_unadvise_for_ack(
        &mut self,
        server: Win16HostWindow,
        client: Win16HostWindow,
        item: u16,
        transfer: Transfer,
    ) {
        if !self
            .public_dde_item_acks
            .has_received_unadvise_transfer(transfer)
        {
            self.observe_public_dde_item_for_ack(
                server,
                client,
                item,
                (
                    ItemKind::Unadvise {
                        original_item: item,
                    },
                    transfer,
                ),
            );
        }
    }

    pub(in crate::win16_runtime) fn retire_native_dde_item_ack(
        &mut self,
        kind: ItemKind,
        receipt: Transfer,
    ) {
        if let Some(&route) = self.public_dde_item_acks.requests.get(&(kind, receipt)) {
            self.public_dde_item_acks.answer(route, (kind, receipt));
        }
    }

    pub(in crate::win16_runtime) fn answer_public_dde_request_with_data(
        &mut self,
        server: Win16HostWindow,
        client: Win16HostWindow,
        item: u16,
        transfer: Transfer,
    ) -> bool {
        let Some(owner) = self.tasks.current() else {
            return false;
        };
        let route = Route {
            owner,
            ack_recipient: client,
            ack_sender: server,
            item,
        };
        self.public_dde_item_acks.answer(
            route,
            (
                ItemKind::Request {
                    original_item: item,
                },
                transfer,
            ),
        )
    }

    fn observe_public_dde_item_for_ack(
        &mut self,
        ack_sender: Win16HostWindow,
        ack_recipient: Win16HostWindow,
        item: u16,
        transfer: ItemTransfer,
    ) {
        let Some(owner) = self.tasks.current() else {
            return;
        };
        let route = Route {
            owner,
            ack_recipient,
            ack_sender,
            item,
        };
        if let std::collections::btree_map::Entry::Vacant(entry) =
            self.public_dde_item_acks.requests.entry(transfer)
        {
            entry.insert(route);
            self.public_dde_item_acks
                .unanswered
                .entry(route)
                .or_default()
                .insert(transfer);
        }
    }

    pub(in crate::win16_runtime) fn public_dde_item_ack_post(
        &self,
        recipient: u16,
        sender: u16,
        l_param: u32,
    ) -> Option<Win16MessageCall> {
        let ack_sender = self.owned_dde_window(sender)?;
        let ack_recipient = *self.window_handles.get(&recipient)?;
        let item = (l_param >> 16) as u16;
        let status = l_param as u16;
        let route = Route {
            owner: self.tasks.current()?,
            ack_recipient,
            ack_sender,
            item,
        };
        let (kind, transfer) = if self.public_dde_item_acks.unanswered.contains_key(&route) {
            self.public_dde_item_acks.pending(route)?
        } else {
            // A replacement string atom may have a different number. Name identity is
            // verified by the host before posting. Never choose between two candidates.
            let request = self
                .received_dde_request_for_ack(ack_sender, ack_recipient, item)
                .map(|r| {
                    (
                        ItemKind::Request {
                            original_item: r.original_item,
                        },
                        r.transfer,
                    )
                });
            let unadvise = self
                .received_dde_unadvise_for_ack(ack_sender, ack_recipient, item)
                .map(|r| {
                    (
                        ItemKind::Unadvise {
                            original_item: r.original_item,
                        },
                        r.transfer,
                    )
                });
            let poke = self
                .received_dde_poke_for_ack(ack_sender, ack_recipient, item)
                .map(|r| {
                    (
                        ItemKind::Poke {
                            original_item: r.original_item,
                        },
                        r.transfer,
                    )
                });
            let mut candidates = [request, unadvise, poke].into_iter().flatten();
            let candidate = candidates.next()?;
            if candidates.next().is_some() {
                return None;
            }
            if self.public_dde_item_acks.pending(Route {
                item: candidate.0.original_item(item),
                ..route
            }) != Some(candidate)
            {
                return None;
            }
            candidate
        };
        let family = match kind {
            ItemKind::Data => DdeDispatchKind::Data,
            ItemKind::Poke { .. } => DdeDispatchKind::Poke,
            ItemKind::Advise => DdeDispatchKind::Advise,
            ItemKind::Request { .. } => DdeDispatchKind::Request,
            ItemKind::Unadvise { .. } => DdeDispatchKind::Unadvise,
        };
        if self.dde_native_dispatch_pending(family, transfer) {
            return None;
        }
        if !kind.accepts_fields(item, status) {
            return None;
        }
        let ack = Win16DdeItemAck {
            kind,
            peer: ack_sender,
            item,
            status,
            transfer,
        };
        Some(Win16MessageCall::PostMessage {
            window: ack_recipient,
            message: WM_DDE_ACK,
            w_param: 0,
            l_param: ack.parameter(),
            guest_class: self.window_procedures.get(&recipient).map(|p| p.class),
        })
    }

    fn observed_dde_item_acks<'a>(
        &'a self,
        msg: &'a Msg16,
    ) -> impl Iterator<Item = &'a (Route, ItemTransfer)> {
        let owner = self.tasks.current();
        let client = self.owned_dde_window(msg.hwnd);
        self.public_dde_item_acks
            .observed
            .iter()
            .filter_map(move |(key, observed)| {
                (Some(key.0.owner) == owner
                    && Some(key.0.ack_recipient) == client
                    && observed == msg)
                    .then_some(key)
            })
    }

    pub(in crate::win16_runtime) fn can_dispatch_dde_item_ack_to_guest(&self, msg: &Msg16) -> bool {
        let peer = self.window_handles.get(&msg.w_param).copied();
        // A local WndProc consumes only these guest-visible words. Distinct
        // transactions can produce identical MSG16 values, including time/pt.
        self.observed_dde_item_acks(msg)
            .any(|(route, _)| peer.is_none_or(|current| current == route.ack_sender))
    }

    pub(in crate::win16_runtime) fn public_dde_item_ack_for_dispatch(
        &self,
        msg: &Msg16,
    ) -> Option<Win16MessageParam> {
        let binding = self.window_handles.get(&msg.w_param).copied();
        let mut matches = self.observed_dde_item_acks(msg);
        let &(route, (kind, transfer)) = matches.next()?;
        if matches.next().is_some() || binding.is_some_and(|window| window != route.ack_sender) {
            return None;
        }
        Some(
            Win16DdeItemAck {
                kind,
                peer: route.ack_sender,
                item: route.item,
                status: msg.l_param as u16,
                transfer,
            }
            .parameter(),
        )
    }

    pub(in crate::win16_runtime) fn project_public_dde_item_ack(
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
                WindowReturn::MessageCall(Win16MessageCallContinuation::DdeItemAckPost {
                    owner,
                    recipient,
                    ack,
                }),
                Win16WindowResult::MessageCall(Win16MessageCallResult::Boolean(posted)),
            ) => {
                let ack = *ack;
                let posted = *posted;
                let route = Route {
                    owner: *owner,
                    ack_recipient: *recipient,
                    ack_sender: ack.peer,
                    item: ack.kind.original_item(ack.item),
                };
                if posted
                    && self
                        .public_dde_item_acks
                        .answer(route, (ack.kind, ack.transfer))
                {
                    let positive = ack.status & 0x8000 != 0;
                    match ack.kind {
                        ItemKind::Advise => {
                            self.retire_received_dde_advise(ack.transfer, positive)?
                        }
                        ItemKind::Data => self.retire_received_dde_data(ack.transfer, positive)?,
                        ItemKind::Poke { .. } => {
                            self.retire_received_dde_poke(ack.transfer, positive)?
                        }
                        ItemKind::Request { .. } => {
                            self.retire_received_dde_request(ack.transfer)?
                        }
                        ItemKind::Unadvise { .. } => {
                            self.retire_received_dde_unadvise(ack.transfer)?
                        }
                    }
                }
                u32::from(posted)
            }
            (
                WindowReturn::GetMessage { output, queue }
                | WindowReturn::PeekMessage { output, queue, .. },
                Win16WindowResult::QueuedMessage(delivery),
            ) if delivery
                .message
                .is_some_and(|m| m.message == WM_DDE_ACK || m.l_param.dde_item_ack().is_some()) =>
            {
                if delivery.drop_files.is_some()
                    || delivery.dde_advise.is_some()
                    || delivery.dde_data.is_some()
                    || delivery.dde_poke.is_some()
                {
                    return Err(invalid_ack());
                }
                self.received_dde_task_queue(*queue)?;
                let output = output.try_clone()?;
                let message = delivery.message.ok_or_else(invalid_ack)?;
                self.project_queued_dde_item_ack(message, &output, memory)?;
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

    fn project_queued_dde_item_ack(
        &mut self,
        message: Win16HostQueuedMessage,
        output: &crate::win16_runtime::guest_ranges::GuestOutputRange,
        memory: &mut Memory,
    ) -> Result<(), RuntimeError> {
        let Win16DdeItemAck {
            kind,
            peer,
            item,
            status,
            transfer,
        } = message.l_param.dde_item_ack().ok_or_else(invalid_ack)?;
        if !kind.accepts_fields(item, status) {
            return Err(invalid_ack());
        }
        message.checked_queue_target(&self.registered_window_messages)?;
        let recipient = message.window.ok_or_else(invalid_ack)?;
        let hwnd =
            message.dde_terminate_receiver(&self.window_handles, &self.owned_window_handles)?;
        let route = Route {
            owner: self.tasks.current().ok_or_else(invalid_ack)?,
            ack_recipient: recipient,
            ack_sender: peer,
            item,
        };
        let key = (route, (kind, transfer));
        let existing = self.public_dde_item_acks.observed.get(&key).copied();
        if existing.is_none() {
            let original = kind.original_item(item);
            let exact = match kind {
                ItemKind::Advise => {
                    self.posted_dde_advise_matches(recipient, peer, original, transfer)
                }
                ItemKind::Data => self.posted_dde_data_matches(recipient, peer, original, transfer),
                ItemKind::Poke { .. } => {
                    self.posted_dde_poke_matches(recipient, peer, original, transfer)
                }
                ItemKind::Request { .. } => {
                    self.posted_dde_request_matches(recipient, peer, original, transfer)
                }
                ItemKind::Unadvise { .. } => {
                    self.posted_dde_unadvise_matches(recipient, peer, original, transfer)
                }
            };
            let unique = exact
                && [item, original].into_iter().all(|word| {
                    (kind == ItemKind::Advise
                        || !self.posted_dde_advise_route_pending(recipient, peer, word))
                        && (kind == ItemKind::Data
                            || !self.posted_dde_data_route_pending(recipient, peer, word))
                        && (matches!(kind, ItemKind::Poke { .. })
                            || !self.posted_dde_poke_route_pending(recipient, peer, word))
                        && (matches!(kind, ItemKind::Request { .. })
                            || !self.posted_dde_request_route_pending(recipient, peer, word))
                        && (matches!(kind, ItemKind::Unadvise { .. })
                            || !self.posted_dde_unadvise_route_pending(recipient, peer, word))
                });
            if !unique {
                return Err(invalid_ack());
            }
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
            let positive = status & 0x8000 != 0;
            let settled = match kind {
                ItemKind::Advise => {
                    self.acknowledge_posted_dde_advise(recipient, peer, item, transfer, positive)?
                }
                ItemKind::Data => {
                    self.acknowledge_posted_dde_data(recipient, peer, item, transfer, positive)?
                }
                ItemKind::Poke { original_item } => self.acknowledge_posted_dde_poke(
                    recipient,
                    peer,
                    original_item,
                    transfer,
                    positive,
                )?,
                ItemKind::Request { original_item } => {
                    self.reject_posted_dde_request(recipient, peer, original_item, transfer)
                }
                ItemKind::Unadvise { original_item } => {
                    self.settle_posted_dde_unadvise(recipient, peer, original_item, transfer)
                }
            };
            if !settled {
                return Err(invalid_ack());
            }
            self.public_dde_item_acks.observed.insert(key, guest);
        }
        Ok(())
    }
}

fn invalid_ack() -> RuntimeError {
    RuntimeError::new(
        Kind::InvalidInput,
        "posted WM_DDE_ACK does not match its item transfer and receiver",
    )
}
