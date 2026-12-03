//! Receive public WM_DDE_REQUEST and WM_DDE_UNADVISE in a guest USER queue. The only
//! message data are two WORDs; neither an atom nor a receipt owns an HGLOBAL.
use super::{
    CallbackFrameId, Win16State, guest_ranges,
    public_dde_data_receive::CompletedQueueReceipts,
    windows::{DdeDispatchKind, WindowOperationCompletionPhase, WindowReturn},
};
use crate::{
    DiagnosticKind as Kind, RuntimeError, Win16ClassicDdeTransferId as Id, Win16DdeRequestMatch,
    Win16GuestNotificationTarget, Win16HostQueuedMessage, Win16HostTaskQueue, Win16HostWindow,
    Win16MessageParam, Win16MessageSource, Win16WindowResult,
};
use guest_core::{Registers, memory::Memory};
use std::collections::BTreeMap;
use win16_abi::{Msg16, Point16, Win16ReturnKind, dde_abi::DdeItemFormat16};

#[derive(Default)]
pub(super) struct ReceivedScalarDde {
    requests: ScalarQueue,
    unadvises: ScalarQueue,
}

#[derive(Default)]
struct ScalarQueue {
    active: BTreeMap<Id, Receipt>,
    completed: CompletedQueueReceipts,
}

struct Receipt {
    source: Win16HostQueuedMessage,
    task: Win16GuestNotificationTarget,
    queue: Win16HostTaskQueue,
    server: Win16HostWindow,
    client: Win16HostWindow,
    request: DdeItemFormat16,
    guest: Msg16,
    removed: bool,
    answered: bool,
    dispatched: bool,
    callback: Option<CallbackFrameId>,
}

fn invalid(reason: &'static str) -> RuntimeError {
    RuntimeError::new(Kind::InternalInvariant, reason)
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Family {
    Request,
    Unadvise,
}

impl Family {
    fn dispatch_kind(self) -> DdeDispatchKind {
        match self {
            Self::Request => DdeDispatchKind::Request,
            Self::Unadvise => DdeDispatchKind::Unadvise,
        }
    }
    fn from_message(message: u16) -> Option<Self> {
        match message {
            crate::WM_DDE_REQUEST => Some(Self::Request),
            crate::WM_DDE_UNADVISE => Some(Self::Unadvise),
            _ => None,
        }
    }
}

impl ReceivedScalarDde {
    fn queue(&self, family: Family) -> &ScalarQueue {
        match family {
            Family::Request => &self.requests,
            Family::Unadvise => &self.unadvises,
        }
    }
    fn queue_mut(&mut self, family: Family) -> &mut ScalarQueue {
        match family {
            Family::Request => &mut self.requests,
            Family::Unadvise => &mut self.unadvises,
        }
    }
}

impl ScalarQueue {
    fn complete(&mut self, id: Id) {
        if let Some(r) = self.active.remove(&id) {
            self.completed.insert(r.queue, id);
        }
    }
}

impl Win16State {
    pub(super) fn project_received_scalar_dde(
        &mut self,
        id: u64,
        memory: &mut Memory,
    ) -> Result<Option<(u32, Win16ReturnKind)>, RuntimeError> {
        let Some(completion) = self
            .window_operations
            .last()
            .filter(|f| f.id == id)
            .and_then(|f| f.completion.as_ref())
        else {
            return Ok(None);
        };
        let Win16WindowResult::QueuedMessage(delivery) = &completion.result else {
            return Ok(None);
        };
        let Some(mut message) = delivery.message else {
            return Ok(None);
        };
        let Some(family) = Family::from_message(message.message) else {
            if matches!(
                message.l_param,
                Win16MessageParam::DdeRequest { .. } | Win16MessageParam::DdeUnadvise { .. }
            ) {
                return Err(invalid(
                    "typed DDE scalar parameter has a different message ID",
                ));
            }
            return Ok(None);
        };
        let (output, remove, queue) = match &completion.continuation {
            WindowReturn::GetMessage { output, queue } => (output, true, *queue),
            WindowReturn::PeekMessage {
                output,
                queue,
                remove,
            } => (output, *remove, *queue),
            _ => return Err(invalid("DDE scalar did not complete a USER queue read")),
        };
        let Some(server) = message.window else {
            return Err(invalid("DDE scalar has no receiving window"));
        };
        let (client, format, item, receipt, native_removed) = match (family, &mut message.l_param) {
            (
                Family::Request,
                Win16MessageParam::DdeRequest {
                    peer,
                    format,
                    item,
                    receipt,
                    native_removed,
                },
            )
            | (
                Family::Unadvise,
                Win16MessageParam::DdeUnadvise {
                    peer,
                    format,
                    item,
                    receipt,
                    native_removed,
                },
            ) => {
                // Removal is the only mutable property of the queue envelope.
                (
                    *peer,
                    *format,
                    *item,
                    *receipt,
                    std::mem::replace(native_removed, false),
                )
            }
            _ => {
                return Err(invalid(
                    "DDE scalar message lost its matching typed parameter",
                ));
            }
        };
        if message.source != Win16MessageSource::NativeQueue
            || message.w_param != 0
            || server.0 == 0
            || client.0 == 0
            || (family == Family::Request && (item == 0 || format == 0))
            || receipt.0 == 0
            || native_removed != remove
            || delivery.drop_files.is_some()
            || delivery.dde_data.is_some()
            || delivery.dde_poke.is_some()
            || delivery.dde_advise.is_some()
            || completion.journal.phase != WindowOperationCompletionPhase::Received
            || !completion.journal.owns_return(&completion.continuation)
        {
            return Err(invalid(
                "DDE scalar fields do not belong to this queue read",
            ));
        }
        let task = self.received_dde_task_queue(queue)?;
        output.is_live(self, memory)?;
        let output = output.try_clone()?;
        let request = DdeItemFormat16 { format, item };
        let guest = if let Some(r) = self.received_scalar_dde.queue(family).active.get(&receipt) {
            if r.source != message
                || r.task != task
                || r.removed
                || self.window_handles.get(&r.guest.hwnd) != Some(&server)
                || self.window_handles.get(&r.guest.w_param) != Some(&client)
            {
                return Err(invalid(
                    "DDE scalar receipt has changed or already left the queue",
                ));
            }
            r.guest
        } else {
            if self
                .received_scalar_dde
                .queue(family)
                .completed
                .contains(queue, receipt)
                || match family {
                    Family::Request => self
                        .public_dde_item_acks
                        .has_received_request_transfer(receipt),
                    Family::Unadvise => self
                        .public_dde_item_acks
                        .has_received_unadvise_transfer(receipt),
                }
            {
                return Err(invalid(
                    "DDE scalar receipt already belongs to an earlier transaction",
                ));
            }
            let hwnd = self
                .owned_window_handles
                .iter()
                .copied()
                .find(|h| self.window_handles.get(h) == Some(&server))
                .ok_or_else(|| invalid("DDE scalar target is not an owned server window"))?;
            let w_param = self.map_window_handle(client, false)?;
            Msg16 {
                hwnd,
                message: message.message,
                w_param,
                l_param: request.to_lparam(),
                time: message.time,
                pt: Point16 {
                    x: message.point.x as i16,
                    y: message.point.y as i16,
                },
            }
        };
        guest_ranges::commit_guest_output(self, memory, &output, &guest.encode())?;
        let r = self
            .received_scalar_dde
            .queue_mut(family)
            .active
            .entry(receipt)
            .or_insert(Receipt {
                source: message,
                task,
                queue,
                server,
                client,
                request,
                guest,
                removed: false,
                answered: false,
                dispatched: false,
                callback: None,
            });
        r.removed |= remove;
        if !r.answered {
            match family {
                Family::Request => {
                    self.observe_public_dde_request_for_ack(server, client, item, receipt)
                }
                Family::Unadvise => {
                    self.observe_public_dde_unadvise_for_ack(server, client, item, receipt)
                }
            }
        } else if remove {
            self.received_scalar_dde.queue_mut(family).complete(receipt);
        }
        let completion = self
            .window_operations
            .last_mut()
            .filter(|f| f.id == id)
            .and_then(|f| f.completion.as_mut())
            .ok_or_else(|| invalid("DDE scalar queue frame disappeared after projection"))?;
        let return_kind = Win16ReturnKind::Word;
        completion.journal.phase = WindowOperationCompletionPhase::GuestProjected {
            value: 1,
            return_kind,
        };
        Ok(Some((1, return_kind)))
    }

    fn live_received_request(&self, r: &Receipt) -> bool {
        !r.answered
            && self.validate_guest_notification_target(r.task)
            && self.owned_window_handles.contains(&r.guest.hwnd)
            && self.window_handles.get(&r.guest.hwnd) == Some(&r.server)
            && self.window_handles.get(&r.guest.w_param) == Some(&r.client)
    }

    pub(super) fn dispatch_received_scalar_dde(
        &mut self,
        registers: &mut Registers,
        memory: &mut Memory,
        host: &mut impl crate::RuntimeHost,
        msg: Msg16,
        return_to: (u16, u16, u32),
    ) -> Result<Option<u8>, RuntimeError> {
        let family = Family::from_message(msg.message)
            .ok_or_else(|| invalid("expected a queued scalar DDE message"))?;
        let guest_procedure = self.window_procedures.contains_key(&msg.hwnd)
            || self.dialog_procedures.contains_key(&msg.hwnd)
            || self.native_subclass_procedure(msg.hwnd).is_some();
        let mut matches = self
            .received_scalar_dde
            .queue(family)
            .active
            .iter()
            .filter_map(|(&id, r)| {
                ((!guest_procedure || !r.dispatched)
                    && r.guest == msg
                    && self.live_received_request(r)
                    && !self.dde_native_dispatch_pending(family.dispatch_kind(), id))
                .then_some(id)
            });
        // Identical guest MSGs call the same live Win16 procedure with the same
        // arguments. Each observed delivery supplies one dispatch; the opaque
        // native envelope and any item ACK still require their own identity.
        let id = matches
            .next()
            .filter(|_| guest_procedure || matches.next().is_none());
        let Some(id) = id.filter(|id| {
            let receipt = &self.received_scalar_dde.queue(family).active[id];
            // Guest credits do not prove which native envelope remains. Include
            // all open matches when deciding whether native replay is unique.
            guest_procedure || (receipt.removed && !receipt.dispatched)
        }) else {
            return self.complete_return(
                registers,
                return_to.0,
                return_to.1,
                return_to.2,
                0,
                Win16ReturnKind::Dword,
            );
        };
        if !guest_procedure {
            let r = &self.received_scalar_dde.queue(family).active[&id];
            let mut parameter = r.source.l_param;
            match &mut parameter {
                Win16MessageParam::DdeRequest { native_removed, .. }
                | Win16MessageParam::DdeUnadvise { native_removed, .. } => *native_removed = true,
                _ => return Err(invalid("scalar DDE dispatch lost its original parameter")),
            }
            let queued = Win16HostQueuedMessage {
                source: Win16MessageSource::GuestMessage,
                l_param: parameter,
                point: crate::Win16HostPoint {
                    x: msg.pt.x.into(),
                    y: msg.pt.y.into(),
                },
                ..r.source
            };
            return self.begin_window_operation(
                registers,
                memory,
                host,
                crate::Win16WindowOperation::DispatchMessage { message: queued },
                WindowReturn::DdeDispatch {
                    kind: family.dispatch_kind(),
                    receipt: id,
                },
                return_to,
            );
        }
        let old = self.window_callbacks.last().map(|f| f.callback_id);
        let value = self.begin_guest_dispatch_callback(registers, memory, msg, false, return_to)?;
        let callback = self
            .window_callbacks
            .last()
            .map(|f| f.callback_id)
            .filter(|new| Some(*new) != old);
        let r = self
            .received_scalar_dde
            .queue_mut(family)
            .active
            .get_mut(&id)
            .ok_or_else(|| invalid("DDE scalar dispatch lost its receipt"))?;
        r.dispatched = true;
        r.callback = callback;
        Ok(value)
    }

    fn received_scalar_dde_candidate(
        &self,
        family: Family,
        server: Win16HostWindow,
        client: Win16HostWindow,
        item: u16,
        format: Option<u16>,
    ) -> Option<Win16DdeRequestMatch> {
        if item == 0 && family == Family::Request {
            return None;
        }
        let candidates = || {
            self.received_scalar_dde
                .queue(family)
                .active
                .iter()
                .filter(move |(id, r)| {
                    !self.dde_native_dispatch_pending(family.dispatch_kind(), **id)
                        && r.server == server
                        && r.client == client
                        && format.is_none_or(|fmt| fmt == r.request.format)
                        && self.live_received_request(r)
                })
        };
        let mut exact = candidates().filter(|(_, r)| r.request.item == item);
        let (id, r) = if let Some(first) = exact.next() {
            if exact.next().is_some() {
                return None;
            }
            first
        } else if item >= 0xc000 {
            // Windows permits deleting and adding the same string atom under
            // a different WORD. Pick a candidate only; the host must verify
            // its saved original spelling against the atom actually sent.
            let mut strings = candidates().filter(|(_, r)| r.request.item >= 0xc000);
            let first = strings.next()?;
            if strings.next().is_none() {
                first
            } else {
                let frame = self.window_callbacks.last()?.callback_id;
                let entry = candidates()
                    .find(|(_, r)| r.callback == Some(frame) && r.request.item >= 0xc000)?;
                if candidates()
                    .filter(|(_, r)| r.request.item == entry.1.request.item)
                    .count()
                    != 1
                {
                    return None;
                }
                entry
            }
        } else {
            return None;
        };
        Some(Win16DdeRequestMatch {
            transfer: *id,
            original_item: r.request.item,
        })
    }

    pub(super) fn received_dde_request_for_response(
        &self,
        server: Win16HostWindow,
        client: Win16HostWindow,
        item: u16,
        format: u16,
    ) -> Option<Win16DdeRequestMatch> {
        self.received_scalar_dde_candidate(Family::Request, server, client, item, Some(format))
    }

    pub(super) fn received_dde_request_for_ack(
        &self,
        server: Win16HostWindow,
        client: Win16HostWindow,
        item: u16,
    ) -> Option<Win16DdeRequestMatch> {
        self.received_scalar_dde_candidate(Family::Request, server, client, item, None)
    }

    pub(super) fn received_dde_unadvise_for_ack(
        &self,
        server: Win16HostWindow,
        client: Win16HostWindow,
        item: u16,
    ) -> Option<Win16DdeRequestMatch> {
        self.received_scalar_dde_candidate(Family::Unadvise, server, client, item, None)
    }

    fn answer_received_scalar_dde(&mut self, family: Family, id: Id) {
        let queue = self.received_scalar_dde.queue_mut(family);
        if let Some(r) = queue.active.get_mut(&id) {
            r.answered = true;
            if r.removed {
                queue.complete(id);
            }
        }
    }

    pub(super) fn retire_received_dde_request(&mut self, id: Id) -> Result<(), RuntimeError> {
        self.answer_received_scalar_dde(Family::Request, id);
        Ok(())
    }

    pub(super) fn retire_received_dde_unadvise(&mut self, id: Id) -> Result<(), RuntimeError> {
        self.answer_received_scalar_dde(Family::Unadvise, id);
        Ok(())
    }

    pub(super) fn finish_native_scalar_dde_dispatch(
        &mut self,
        kind: DdeDispatchKind,
        id: Id,
        accepted: bool,
    ) -> Result<(), RuntimeError> {
        let family = match kind {
            DdeDispatchKind::Request => Family::Request,
            DdeDispatchKind::Unadvise => Family::Unadvise,
            _ => return Err(invalid("expected scalar DDE dispatch completion")),
        };
        if accepted && let Some(r) = self.received_scalar_dde.queue(family).active.get(&id) {
            let original_item = r.request.item;
            let ack_kind = match family {
                Family::Request => crate::Win16DdeItemAckKind::Request { original_item },
                Family::Unadvise => crate::Win16DdeItemAckKind::Unadvise { original_item },
            };
            self.retire_native_dde_item_ack(ack_kind, id);
            self.answer_received_scalar_dde(family, id);
        }
        Ok(())
    }

    pub(super) fn retire_window_scalar_dde(&mut self, window: Win16HostWindow) {
        for family in [Family::Request, Family::Unadvise] {
            let queue = self.received_scalar_dde.queue_mut(family);
            let ids: Vec<_> = queue
                .active
                .iter()
                .filter_map(|(&id, r)| (r.server == window || r.client == window).then_some(id))
                .collect();
            for id in ids {
                queue.complete(id);
            }
        }
    }
}
