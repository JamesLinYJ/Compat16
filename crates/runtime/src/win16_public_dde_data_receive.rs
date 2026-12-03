//! Ordinary USER queue projection of WM_DDE_DATA. Native and guest HGLOBALs
//! have separate lifetimes. In particular the client may still read its copy
//! after posting an ACK inside the window procedure which received the data.
use guest_core::{Registers, memory::Memory};
use std::collections::BTreeMap;
use win16_abi::{GlobalHandle, Msg16, Point16, Win16ReturnKind, dde_abi::DdeData16};

use super::{
    CallbackFrameId, Win16State, guest_ranges,
    windows::{DdeDispatchKind, WindowOperationCompletionPhase, WindowReturn},
};
use crate::{
    DiagnosticKind as Kind, RuntimeError, RuntimeHost, Win16ClassicDdeTransferId as Id,
    Win16GuestNotificationTarget, Win16HostQueuedDdeData, Win16HostQueuedMessage,
    Win16HostTaskQueue, Win16HostWindow, Win16MessageParam, Win16MessageSource, Win16WindowResult,
};

#[derive(Default)]
pub(super) struct ReceivedData {
    active: BTreeMap<Id, DataReceipt>,
    // Worker-local delivery IDs are unique. Merge adjacent completed IDs so a
    // long stream of notifications need not retain historical MSGs and bytes.
    completed: CompletedQueueReceipts,
}

struct DataReceipt {
    source: Win16HostQueuedMessage,
    task: Win16GuestNotificationTarget,
    queue: Win16HostTaskQueue,
    bytes: Option<Vec<u8>>,
    header: Option<DdeData16>,
    acknowledge: bool,
    request: Option<crate::Win16DdeRequestMatch>,
    guest: Msg16,
    allocation: Option<GlobalHandle>,
    visible: bool,
    removed: bool,
    callback: Option<CallbackFrameId>,
    processed: bool,
    native_accepted: bool,
    guest_only: bool,
    reply: Option<bool>,
    free_requested: bool,
    retired: bool,
}

#[derive(Default)]
pub(super) struct CompletedQueueReceipts(BTreeMap<Win16HostTaskQueue, BTreeMap<u64, u64>>);

impl CompletedQueueReceipts {
    pub(super) fn contains(&self, queue: Win16HostTaskQueue, id: Id) -> bool {
        self.0
            .get(&queue)
            .and_then(|ranges| ranges.range(..=id.0).next_back())
            .is_some_and(|(_, &last)| id.0 <= last)
    }

    pub(super) fn insert(&mut self, queue: Win16HostTaskQueue, id: Id) {
        let ranges = self.0.entry(queue).or_default();
        let mut start = id.0;
        let mut end = id.0;
        if let Some((&before, &last)) = ranges.range(..id.0).next_back() {
            if last.checked_add(1) == Some(id.0) {
                start = before;
                ranges.remove(&before);
            }
        }
        if let Some(after) = id.0.checked_add(1) {
            if let Some(last) = ranges.remove(&after) {
                end = last;
            }
        }
        ranges.insert(start, end);
    }
}

fn invalid(reason: &'static str) -> RuntimeError {
    RuntimeError::new(Kind::InternalInvariant, reason)
}

impl Win16State {
    pub(super) fn project_received_dde_data(
        &mut self,
        id: u64,
        memory: &mut Memory,
        host: &mut impl RuntimeHost,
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
        let Some(payload) = &delivery.dde_data else {
            return Ok(None);
        };
        let (output, remove, queue) = match &completion.continuation {
            WindowReturn::GetMessage { output, queue } => (output, true, *queue),
            WindowReturn::PeekMessage {
                output,
                queue,
                remove,
            } => (output, *remove, *queue),
            _ => return Err(invalid("WM_DDE_DATA did not complete a queue operation")),
        };
        if completion.journal.phase != WindowOperationCompletionPhase::Received
            || !completion.journal.owns_return(&completion.continuation)
            || payload.native_removed != remove
            || delivery.drop_files.is_some()
            || delivery.dde_advise.is_some()
        {
            return Err(invalid(
                "WM_DDE_DATA options do not belong to this queue read",
            ));
        }
        output.is_live(self, memory)?;
        let task = self.received_dde_task_queue(queue)?;
        let output = output.try_clone()?;
        let msg = delivery
            .message
            .ok_or_else(|| invalid("WM_DDE_DATA snapshot has no message"))?;
        let payload = payload.clone();
        let receipt = payload.receipt;
        let request = payload.request;
        let (guest, client, server, item, acknowledge) =
            self.materialize_received_dde_data(msg, payload, queue, task, memory, host)?;
        guest_ranges::commit_guest_output(self, memory, &output, &guest.encode())?;
        let record = self
            .received_dde_data
            .active
            .get_mut(&receipt)
            .ok_or_else(|| invalid("WM_DDE_DATA receipt disappeared during projection"))?;
        let first = !record.visible;
        record.visible = true;
        if remove {
            record.removed = true;
            // A native-only destination still needs the original bytes to
            // validate the guest's editable shadow at DispatchMessage.
            if record.processed
                || record.callback.is_some()
                || record.reply.is_some()
                || record.free_requested
            {
                record.bytes = None;
            }
        }
        if acknowledge && record.reply.is_none() && guest.message == crate::WM_DDE_DATA {
            self.observe_public_dde_data_for_ack(client, server, item, receipt);
        }
        if let Some(request) = request.filter(|_| first) {
            let format = self.received_dde_data.active[&receipt]
                .header
                .ok_or_else(|| invalid("request response DATA lost its header"))?
                .format;
            if !self.settle_posted_dde_request_data(
                client,
                server,
                request.original_item,
                format,
                request.transfer,
            ) {
                return Err(invalid(
                    "request response DATA lost its checked transaction",
                ));
            }
        }
        self.settle_received_dde_data(receipt)?;
        let completion = self
            .window_operations
            .last_mut()
            .filter(|f| f.id == id)
            .and_then(|f| f.completion.as_mut())
            .ok_or_else(|| invalid("WM_DDE_DATA queue result disappeared"))?;
        let return_kind = Win16ReturnKind::Word;
        completion.journal.phase = WindowOperationCompletionPhase::GuestProjected {
            value: 1,
            return_kind,
        };
        Ok(Some((1, return_kind)))
    }

    fn materialize_received_dde_data(
        &mut self,
        source: Win16HostQueuedMessage,
        payload: Win16HostQueuedDdeData,
        queue: Win16HostTaskQueue,
        task: Win16GuestNotificationTarget,
        memory: &mut Memory,
        host: &mut impl RuntimeHost,
    ) -> Result<(Msg16, Win16HostWindow, Win16HostWindow, u16, bool), RuntimeError> {
        let (
            Some(client),
            Win16MessageParam::DdeData {
                peer: server,
                item,
                receipt,
            },
        ) = (source.window, source.l_param)
        else {
            return Err(invalid("WM_DDE_DATA is missing endpoints or its item"));
        };
        if source.message != crate::WM_DDE_DATA
            || source.source != Win16MessageSource::NativeQueue
            || source.w_param != 0
            || item == 0
            || client.0 == 0
            || server.0 == 0
            || receipt.0 == 0
            || payload.receipt != receipt
            || self.received_dde_data.completed.contains(queue, receipt)
        {
            return Err(invalid(
                "WM_DDE_DATA has invalid or completed delivery provenance",
            ));
        }
        let header = payload
            .bytes
            .as_deref()
            .map(|bytes| {
                DdeData16::decode_inline(bytes)
                    .ok_or_else(|| invalid("WM_DDE_DATA does not contain a supported inline value"))
            })
            .transpose()?;
        if header.is_some() && payload.acknowledge_notification {
            return Err(invalid(
                "a non-null WM_DDE_DATA cannot carry warm-link acknowledgment metadata",
            ));
        }
        let acknowledge = header.map_or(payload.acknowledge_notification, |h| {
            h.acknowledge_requested()
        });
        if let Some(record) = self.received_dde_data.active.get(&receipt) {
            if record.request != payload.request
                || record.acknowledge != acknowledge
                || record.source != source
                || record.task != task
                || record.removed
                || record.bytes != payload.bytes
            {
                return Err(invalid("WM_DDE_DATA receipt changed between queue reads"));
            }
            let mut guest = record.guest;
            if self.window_handles.get(&guest.hwnd) != Some(&client)
                || self.window_handles.get(&guest.w_param) != Some(&server)
                || record.allocation.is_some_and(|allocation| {
                    self.global_handles.get(&(guest.l_param as u16)) != Some(&allocation)
                })
            {
                guest.message = 0;
                guest.w_param = 0;
                guest.l_param = 0;
            }
            return Ok((guest, client, server, item, acknowledge));
        }
        if let Some(request) = payload.request {
            if !header.is_some_and(|h| {
                h.response()
                    && self.posted_dde_request_data_matches(
                        client,
                        server,
                        request.original_item,
                        h.format,
                        request.transfer,
                    )
            }) {
                return Err(invalid(
                    "DATA claimed a REQUEST without a matching request, format, or fResponse",
                ));
            }
        }
        if self
            .public_dde_item_acks
            .has_received_data_transfer(receipt)
        {
            return Err(invalid(
                "WM_DDE_DATA receipt already belongs to a previous acknowledgment",
            ));
        }
        let hwnd = self
            .owned_window_handles
            .iter()
            .copied()
            .find(|h| self.window_handles.get(h) == Some(&client))
            .ok_or_else(|| invalid("WM_DDE_DATA target is not an owned receiving window"))?;
        let w_param = self.map_window_handle(server, false)?;
        let (handle, allocation) = if let Some(bytes) = payload.bytes.as_deref() {
            let (handle, allocation) = self.copy_received_dde_global(bytes, memory, host)?;
            (handle, Some(allocation))
        } else {
            (0, None)
        };
        let guest = Msg16 {
            hwnd,
            message: crate::WM_DDE_DATA,
            w_param,
            l_param: u32::from(item) << 16 | u32::from(handle),
            time: source.time,
            pt: Point16 {
                x: source.point.x as i16,
                y: source.point.y as i16,
            },
        };
        self.received_dde_data.active.insert(
            receipt,
            DataReceipt {
                source,
                queue,
                task,
                bytes: payload.bytes,
                header,
                acknowledge,
                request: payload.request,
                guest,
                allocation,
                visible: false,
                removed: false,
                callback: None,
                processed: false,
                native_accepted: false,
                guest_only: false,
                reply: None,
                free_requested: false,
                retired: false,
            },
        );
        Ok((guest, client, server, item, acknowledge))
    }

    fn received_data_for_dispatch(
        &self,
        msg: &Msg16,
        guest_procedure: bool,
    ) -> Option<(Id, Vec<Id>)> {
        let mut candidates = self.received_dde_data.active.iter().filter_map(|(&id, r)| {
            let Win16MessageParam::DdeData { peer, .. } = r.source.l_param else {
                return None;
            };
            (r.visible
                && !r.processed
                && !r.native_accepted
                && !self.dde_native_dispatch_pending(DdeDispatchKind::Data, id)
                && r.callback.is_none()
                && r.reply.is_none()
                && !r.free_requested
                && !r.retired
                && r.guest == *msg
                && self.validate_guest_notification_target(r.task)
                && self.owned_window_handles.contains(&msg.hwnd)
                && self.window_handles.get(&msg.hwnd).copied() == r.source.window
                && self.window_handles.get(&msg.w_param) == Some(&peer)
                && r.allocation
                    .is_none_or(|a| self.global_handles.get(&(msg.l_param as u16)) == Some(&a)))
            .then_some((id, r))
        });
        let (id, first) = candidates.next()?;
        // Equal removed warm notifications have the same Win16 WndProc arguments.
        // With equal ACK policy, each supplies one callback without selecting an
        // original native envelope or consuming any item's ACK authority.
        if !guest_procedure && first.guest_only {
            return None;
        }
        let warm_callback = guest_procedure && first.removed && first.allocation.is_none();
        let mut interchangeable = Vec::new();
        for (other, r) in candidates {
            if !warm_callback
                || !r.removed
                || r.allocation.is_some()
                || r.acknowledge != first.acknowledge
            {
                return None;
            }
            interchangeable.push(other);
        }
        Some((id, interchangeable))
    }

    pub(super) fn dispatch_received_dde_data(
        &mut self,
        registers: &mut Registers,
        memory: &mut Memory,
        host: &mut impl RuntimeHost,
        msg: Msg16,
        return_to: (u16, u16, u32),
    ) -> Result<Option<u8>, RuntimeError> {
        let guest_procedure = self.window_procedures.contains_key(&msg.hwnd)
            || self.dialog_procedures.contains_key(&msg.hwnd)
            || self.native_subclass_procedure(msg.hwnd).is_some();
        let Some((id, interchangeable)) = self.received_data_for_dispatch(&msg, guest_procedure)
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
            let entry = &self.received_dde_data.active[&id];
            if !entry.removed {
                return self.complete_return(
                    registers,
                    return_to.0,
                    return_to.1,
                    return_to.2,
                    0,
                    Win16ReturnKind::Dword,
                );
            }
            let mut native = entry.source;
            if entry.allocation.is_some() {
                // The native procedure receives the original Windows block. A
                // changed guest-only copy cannot be represented by that envelope.
                let current = self.copy_global_bytes(msg.l_param as u16, memory)?;
                if !current.as_ref().is_some_and(|bytes| {
                    self.received_dde_data.active[&id].bytes.as_ref() == Some(bytes)
                }) {
                    return self.complete_return(
                        registers,
                        return_to.0,
                        return_to.1,
                        return_to.2,
                        0,
                        Win16ReturnKind::Dword,
                    );
                }
            }
            native.source = Win16MessageSource::GuestMessage;
            native.point = crate::Win16HostPoint {
                x: msg.pt.x.into(),
                y: msg.pt.y.into(),
            };
            return self.begin_window_operation(
                registers,
                memory,
                host,
                crate::Win16WindowOperation::DispatchMessage { message: native },
                WindowReturn::DdeDispatch {
                    kind: DdeDispatchKind::Data,
                    receipt: id,
                },
                return_to,
            );
        }
        let old = self.window_callbacks.last().map(|f| f.callback_id);
        let value = self.begin_guest_dispatch_callback(registers, memory, msg, false, return_to)?;
        // A counted callback proves only that one of these guest-identical
        // deliveries ran. Removing a subclass later must not turn the surviving
        // receipt into proof of which native envelope remains.
        if !interchangeable.is_empty() {
            for receipt in std::iter::once(id).chain(interchangeable) {
                if let Some(record) = self.received_dde_data.active.get_mut(&receipt) {
                    record.guest_only = true;
                }
            }
        }
        let callback = self
            .window_callbacks
            .last()
            .map(|f| f.callback_id)
            .filter(|id| Some(*id) != old);
        let r = self
            .received_dde_data
            .active
            .get_mut(&id)
            .ok_or_else(|| invalid("WM_DDE_DATA dispatch lost its receipt"))?;
        r.callback = callback;
        if r.removed {
            r.bytes = None;
        }
        if callback.is_none() {
            r.processed = true;
            self.settle_received_dde_data(id)?;
        }
        Ok(value)
    }

    pub(super) fn finish_native_dde_data_dispatch(
        &mut self,
        id: Id,
        accepted: bool,
    ) -> Result<(), RuntimeError> {
        if !accepted {
            return self.settle_received_dde_data(id);
        }
        self.retire_native_dde_item_ack(crate::Win16DdeItemAckKind::Data, id);
        if let Some(r) = self.received_dde_data.active.get_mut(&id) {
            r.native_accepted = true;
            if let Some(allocation) = r.allocation {
                let handle = r.guest.l_param as u16;
                self.release_or_defer_dde_global(handle, allocation)?;
            }
            self.complete_received_dde_data(id);
        }
        Ok(())
    }

    pub(super) fn finish_received_dde_data_callback(
        &mut self,
        callback: CallbackFrameId,
    ) -> Result<(), RuntimeError> {
        let Some((&id, r)) = self
            .received_dde_data
            .active
            .iter_mut()
            .find(|(_, r)| r.callback == Some(callback))
        else {
            return Ok(());
        };
        r.callback = None;
        r.processed = true;
        self.settle_received_dde_data(id)
    }

    pub(super) fn retire_received_dde_data(
        &mut self,
        id: Id,
        positive: bool,
    ) -> Result<(), RuntimeError> {
        if let Some(r) = self.received_dde_data.active.get_mut(&id) {
            if !r.acknowledge || r.reply.is_some_and(|old| old != positive) {
                return Err(invalid(
                    "WM_DDE_DATA answer contradicts its transfer receipt",
                ));
            }
            r.reply = Some(positive);
            if r.removed {
                r.bytes = None;
            }
            self.settle_received_dde_data(id)?;
        }
        Ok(())
    }

    fn settle_received_dde_data(&mut self, id: Id) -> Result<(), RuntimeError> {
        let Some(r) = self.received_dde_data.active.get(&id) else {
            return Ok(());
        };
        // A queue preview can be answered immediately; the actual removal still
        // returns the same MSG and cannot expose an unrelated allocation.
        if !r.removed || r.callback.is_some() {
            return Ok(());
        }
        let complete = !r.acknowledge || r.reply.is_some();
        let client_owns = r.header.is_some_and(|h| h.release_after_receive())
            && r.reply != Some(false)
            && complete;
        let finished = r.retired
            || (complete
                && (r.processed
                    || r.free_requested
                    || ((client_owns || r.allocation.is_none()) && r.reply.is_some())));
        if r.free_requested || (finished && !client_owns) {
            if let Some(allocation) = r.allocation {
                self.release_or_defer_dde_global(r.guest.l_param as u16, allocation)?;
            }
        }
        if finished {
            self.complete_received_dde_data(id);
        }
        Ok(())
    }

    fn complete_received_dde_data(&mut self, id: Id) {
        if let Some(record) = self.received_dde_data.active.remove(&id) {
            self.received_dde_data.completed.insert(record.queue, id);
        }
    }

    pub(super) fn note_dde_data_global_freed(&mut self, handle: u16, allocation: GlobalHandle) {
        let Some((&id, record)) = self
            .received_dde_data
            .active
            .iter_mut()
            .find(|(_, record)| {
                record.guest.l_param as u16 == handle && record.allocation == Some(allocation)
            })
        else {
            return;
        };
        record.free_requested = true;
        if record.removed
            && record.callback.is_none()
            && (!record.acknowledge || record.reply.is_some() || record.retired)
        {
            self.complete_received_dde_data(id);
        }
    }

    pub(super) fn retain_peeked_data_on_free(
        &mut self,
        handle: u16,
        allocation: GlobalHandle,
    ) -> bool {
        if self.received_dde_data.active.iter().any(|(&id, r)| {
            !r.native_accepted
                && r.guest.l_param as u16 == handle
                && r.allocation == Some(allocation)
                && self.dde_native_dispatch_pending(DdeDispatchKind::Data, id)
        }) {
            return true;
        }
        let Some(r) = self.received_dde_data.active.values_mut().find(|r| {
            !r.removed && r.guest.l_param as u16 == handle && r.allocation == Some(allocation)
        }) else {
            return false;
        };
        r.free_requested = true;
        true
    }

    pub(super) fn retire_window_dde_data(
        &mut self,
        window: Win16HostWindow,
    ) -> Result<(), RuntimeError> {
        let ids: Vec<_> = self
            .received_dde_data
            .active
            .iter()
            .filter_map(|(&id, r)| (r.source.window == Some(window)).then_some(id))
            .collect();
        for id in ids {
            let r = self.received_dde_data.active.get_mut(&id).unwrap();
            r.retired = true;
            r.removed = true;
            if !self.dde_native_dispatch_pending(DdeDispatchKind::Data, id) {
                self.settle_received_dde_data(id)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win16_runtime::test_support::{NoHost, tiny_ne_executable};
    use crate::{Runtime, Win16HostPoint};

    #[test]
    fn public_dde_data_receive_rejects_changed_envelope_hidden_warm_ack_and_reused_delivery() {
        let mut runtime = Runtime::load(&tiny_ne_executable(), &[], b"DATA.EXE").unwrap();
        let state = runtime.win16.as_mut().unwrap();
        let owner = state.tasks.current().unwrap();
        let htask = state.task_handles[&owner];
        let generation = state
            .selectors
            .reference(guest_core::Selector(htask))
            .unwrap()
            .generation();
        let queue = Win16HostTaskQueue(11);
        state.user_task_queue = Some((owner, htask, generation, queue));
        let task = state.received_dde_task_queue(queue).unwrap();
        let client = Win16HostWindow(21);
        let peer = Win16HostWindow(31);
        let receipt = Id(41);
        let src = Win16HostQueuedMessage {
            source: Win16MessageSource::NativeQueue,
            window: Some(client),
            message: crate::WM_DDE_DATA,
            w_param: 0,
            l_param: Win16MessageParam::DdeData {
                peer,
                item: 42,
                receipt,
            },
            time: 100,
            point: Win16HostPoint { x: 0, y: 0 },
        };
        let payload = Win16HostQueuedDdeData {
            request: None,
            bytes: Some(vec![0, 0x80, 1, 0, b'5', 0]),
            acknowledge_notification: false,
            receipt,
            native_removed: false,
        };
        let mut take =
            |state: &mut Win16State, msg: Win16HostQueuedMessage, data: Win16HostQueuedDdeData| {
                state.materialize_received_dde_data(
                    msg,
                    data,
                    queue,
                    task,
                    &mut runtime.memory,
                    &mut NoHost,
                )
            };
        let count = state.global_handles.len();
        assert!(take(state, src, payload.clone()).is_err());
        let hwnd = state.map_window_handle(client, true).unwrap();
        for changed in [
            Win16HostQueuedDdeData {
                bytes: Some(vec![]),
                ..payload.clone()
            },
            Win16HostQueuedDdeData {
                bytes: Some(vec![0, 0x80, 2, 0, 5, 0]),
                ..payload.clone()
            },
            Win16HostQueuedDdeData {
                bytes: Some(vec![0, 0x80, 1, 0, 5]),
                ..payload.clone()
            },
            Win16HostQueuedDdeData {
                acknowledge_notification: true,
                ..payload.clone()
            },
            Win16HostQueuedDdeData {
                receipt: Id(43),
                ..payload.clone()
            },
        ] {
            assert!(take(state, src, changed).is_err());
        }
        assert_eq!(state.global_handles.len(), count);
        let (msg, ..) = take(state, src, payload.clone()).unwrap();
        assert!(state.received_data_for_dispatch(&msg, false).is_none());
        assert!(state.received_data_for_dispatch(&msg, true).is_none()); // The output has not been committed.
        assert!(
            take(
                state,
                Win16HostQueuedMessage { time: 101, ..src },
                payload.clone()
            )
            .is_err()
        );
        assert!(
            take(
                state,
                src,
                Win16HostQueuedDdeData {
                    bytes: Some(vec![0, 0x80, 1, 0, b'6', 0]),
                    ..payload.clone()
                }
            )
            .is_err()
        );
        assert!(
            take(
                state,
                src,
                Win16HostQueuedDdeData {
                    bytes: None,
                    ..payload.clone()
                }
            )
            .is_err()
        );
        assert_eq!(state.global_handles.len(), count + 1);
        state.retire_window_handle(hwnd).unwrap();
        assert_eq!(state.global_handles.len(), count);
        state.map_window_handle(client, true).unwrap();
        assert!(take(state, src, payload).is_err());
        assert_eq!(state.global_handles.len(), count);
    }

    #[test]
    fn public_dde_data_receive_compacts_completed_deliveries_without_suppressing_gaps() {
        let mut state = CompletedQueueReceipts::default();
        let queue = Win16HostTaskQueue(10);
        for id in [4, 1, 3, 6, 5, 8] {
            state.insert(queue, Id(id));
        }
        for (id, seen) in [
            (1, true),
            (2, false),
            (3, true),
            (5, true),
            (7, false),
            (8, true),
        ] {
            assert_eq!(state.contains(queue, Id(id)), seen);
            assert!(!state.contains(Win16HostTaskQueue(11), Id(id)));
        }
        state.insert(queue, Id(2));
        state.insert(queue, Id(7));
        assert_eq!(state.0[&queue], BTreeMap::from([(1, 8)]));
    }
}
