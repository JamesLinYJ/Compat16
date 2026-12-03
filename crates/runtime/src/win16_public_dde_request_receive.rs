//! Receive public WM_DDE_REQUEST in an ordinary guest USER queue. The only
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
use win16_abi::{Msg16, Point16, Win16ReturnKind, dde_abi::DdeRequest16};

#[derive(Default)]
pub(super) struct ReceivedRequests {
    active: BTreeMap<Id, Receipt>,
    completed: CompletedQueueReceipts,
}

struct Receipt {
    source: Win16HostQueuedMessage,
    task: Win16GuestNotificationTarget,
    queue: Win16HostTaskQueue,
    server: Win16HostWindow,
    client: Win16HostWindow,
    request: DdeRequest16,
    guest: Msg16,
    removed: bool,
    answered: bool,
    dispatched: bool,
    callback: Option<CallbackFrameId>,
}

fn invalid(reason: &'static str) -> RuntimeError {
    RuntimeError::new(Kind::InternalInvariant, reason)
}

impl ReceivedRequests {
    fn complete(&mut self, id: Id) {
        if let Some(r) = self.active.remove(&id) {
            self.completed.insert(r.queue, id);
        }
    }
}

impl Win16State {
    pub(super) fn project_received_dde_request(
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
        if message.message != crate::WM_DDE_REQUEST
            && !matches!(message.l_param, Win16MessageParam::DdeRequest { .. })
        {
            return Ok(None);
        }
        let (output, remove, queue) = match &completion.continuation {
            WindowReturn::GetMessage { output, queue } => (output, true, *queue),
            WindowReturn::PeekMessage {
                output,
                queue,
                remove,
            } => (output, *remove, *queue),
            _ => return Err(invalid("WM_DDE_REQUEST did not complete a USER queue read")),
        };
        let (
            Some(server),
            Win16MessageParam::DdeRequest {
                peer: client,
                format,
                item,
                receipt,
                native_removed,
            },
        ) = (message.window, message.l_param)
        else {
            return Err(invalid(
                "queued WM_DDE_REQUEST has no typed receiver, sender or item",
            ));
        };
        if message.message != crate::WM_DDE_REQUEST
            || message.source != Win16MessageSource::NativeQueue
            || message.w_param != 0
            || server.0 == 0
            || client.0 == 0
            || item == 0
            || format == 0
            || receipt.0 == 0
            || native_removed != remove
            || delivery.drop_files.is_some()
            || delivery.dde_data.is_some()
            || delivery.dde_advise.is_some()
            || completion.journal.phase != WindowOperationCompletionPhase::Received
            || !completion.journal.owns_return(&completion.continuation)
        {
            return Err(invalid(
                "WM_DDE_REQUEST fields do not belong to this queue read",
            ));
        }
        // Every other field, including time and point, is immutable for a receipt.
        message.l_param = Win16MessageParam::DdeRequest {
            peer: client,
            format,
            item,
            receipt,
            native_removed: false,
        };
        let task = self.received_dde_task_queue(queue)?;
        output.is_live(self, memory)?;
        let output = output.try_clone()?;
        let request = DdeRequest16 { format, item };
        let guest = if let Some(r) = self.received_dde_requests.active.get(&receipt) {
            if r.source != message
                || r.task != task
                || r.removed
                || self.window_handles.get(&r.guest.hwnd) != Some(&server)
                || self.window_handles.get(&r.guest.w_param) != Some(&client)
            {
                return Err(invalid(
                    "WM_DDE_REQUEST receipt has changed or already left the queue",
                ));
            }
            r.guest
        } else {
            if self
                .received_dde_requests
                .completed
                .contains(queue, receipt)
                || self
                    .public_dde_item_acks
                    .has_received_request_transfer(receipt)
            {
                return Err(invalid(
                    "WM_DDE_REQUEST receipt already belongs to an earlier transaction",
                ));
            }
            let hwnd = self
                .owned_window_handles
                .iter()
                .copied()
                .find(|h| self.window_handles.get(h) == Some(&server))
                .ok_or_else(|| invalid("WM_DDE_REQUEST target is not an owned server window"))?;
            let w_param = self.map_window_handle(client, false)?;
            Msg16 {
                hwnd,
                message: crate::WM_DDE_REQUEST,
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
            .received_dde_requests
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
            self.observe_public_dde_request_for_ack(server, client, item, receipt);
        } else if remove {
            self.received_dde_requests.complete(receipt);
        }
        let completion = self
            .window_operations
            .last_mut()
            .filter(|f| f.id == id)
            .and_then(|f| f.completion.as_mut())
            .ok_or_else(|| invalid("WM_DDE_REQUEST queue frame disappeared after projection"))?;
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

    pub(super) fn dispatch_received_dde_request(
        &mut self,
        registers: &mut Registers,
        memory: &mut Memory,
        host: &mut impl crate::RuntimeHost,
        msg: Msg16,
        return_to: (u16, u16, u32),
    ) -> Result<Option<u8>, RuntimeError> {
        let mut matches = self
            .received_dde_requests
            .active
            .iter()
            .filter_map(|(&id, r)| {
                (!r.dispatched
                    && r.guest == msg
                    && self.live_received_request(r)
                    && !self.dde_native_dispatch_pending(DdeDispatchKind::Request, id))
                .then_some(id)
            });
        let id = matches.next().filter(|_| matches.next().is_none());
        let guest_procedure = self.window_procedures.contains_key(&msg.hwnd)
            || self.dialog_procedures.contains_key(&msg.hwnd)
            || self.native_subclass_procedure(msg.hwnd).is_some();
        let Some(id) =
            id.filter(|id| guest_procedure || self.received_dde_requests.active[id].removed)
        else {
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
            let r = &self.received_dde_requests.active[&id];
            let queued = Win16HostQueuedMessage {
                source: Win16MessageSource::GuestMessage,
                l_param: Win16MessageParam::DdeRequest {
                    peer: r.client,
                    item: r.request.item,
                    format: r.request.format,
                    receipt: id,
                    native_removed: true,
                },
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
                    kind: DdeDispatchKind::Request,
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
            .received_dde_requests
            .active
            .get_mut(&id)
            .ok_or_else(|| invalid("WM_DDE_REQUEST dispatch lost its receipt"))?;
        r.dispatched = true;
        r.callback = callback;
        Ok(value)
    }

    fn received_dde_request_candidate(
        &self,
        server: Win16HostWindow,
        client: Win16HostWindow,
        item: u16,
        format: Option<u16>,
    ) -> Option<Win16DdeRequestMatch> {
        if item == 0 {
            return None;
        }
        let candidates = || {
            self.received_dde_requests
                .active
                .iter()
                .filter(move |(id, r)| {
                    !self.dde_native_dispatch_pending(DdeDispatchKind::Request, **id)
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
        self.received_dde_request_candidate(server, client, item, Some(format))
    }

    pub(super) fn received_dde_request_for_ack(
        &self,
        server: Win16HostWindow,
        client: Win16HostWindow,
        item: u16,
    ) -> Option<Win16DdeRequestMatch> {
        self.received_dde_request_candidate(server, client, item, None)
    }

    pub(super) fn retire_received_dde_request(&mut self, id: Id) -> Result<(), RuntimeError> {
        let Some(r) = self.received_dde_requests.active.get_mut(&id) else {
            return Ok(());
        };
        r.answered = true;
        if r.removed {
            self.received_dde_requests.complete(id);
        }
        Ok(())
    }

    pub(super) fn finish_native_dde_request_dispatch(
        &mut self,
        id: Id,
        accepted: bool,
    ) -> Result<(), RuntimeError> {
        if accepted && let Some(r) = self.received_dde_requests.active.get(&id) {
            let kind = crate::Win16DdeItemAckKind::Request {
                original_item: r.request.item,
            };
            self.retire_native_dde_item_ack(kind, id);
            self.retire_received_dde_request(id)?;
        }
        Ok(())
    }

    pub(super) fn retire_window_dde_requests(&mut self, window: Win16HostWindow) {
        let ids: Vec<_> = self
            .received_dde_requests
            .active
            .iter()
            .filter_map(|(&id, r)| (r.server == window || r.client == window).then_some(id))
            .collect();
        for id in ids {
            self.received_dde_requests.complete(id);
        }
    }
}
