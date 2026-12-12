//! Queue ownership of a WM_DDE_ADVISE options block in the receiving Win16 task.

use guest_core::{GuestMemory, memory::Memory};
use win16_abi::{
    GlobalHandle, Msg16, Point16, Win16ReturnKind,
    dde_abi::DdeAdvise16,
    global::{GMEM_DDESHARE, GMEM_MOVEABLE},
};

use super::windows::{DdeDispatchKind, WindowOperationCompletionPhase, WindowReturn};
use super::{Win16State, guest_ranges};
use crate::{
    DiagnosticKind as Kind, RuntimeError, RuntimeHost, Win16ClassicDdeTransferId,
    Win16HostQueuedDdeAdvise, Win16HostQueuedMessage, Win16HostWindow, Win16MessageParam,
    Win16MessageSource, Win16WindowResult,
};

pub(super) struct ReceivedAdvise {
    source: Win16HostQueuedMessage,
    queue: crate::Win16GuestNotificationTarget,
    options: Vec<u8>,
    guest: Msg16,
    allocation: GlobalHandle,
    published: bool,
    removed: bool,
    answered: bool,
    free_requested: bool,
}

fn invalid(message: &'static str) -> RuntimeError {
    RuntimeError::new(Kind::InternalInvariant, message)
}

impl Win16State {
    pub(super) fn project_received_dde_advise(
        &mut self,
        frame_id: u64,
        memory: &mut Memory,
        host: &mut impl RuntimeHost,
    ) -> Result<Option<(u32, Win16ReturnKind)>, RuntimeError> {
        let Some(completion) = self
            .window_operations
            .last()
            .filter(|frame| frame.id == frame_id)
            .and_then(|frame| frame.completion.as_ref())
        else {
            return Ok(None);
        };
        let Win16WindowResult::QueuedMessage(delivery) = &completion.result else {
            return Ok(None);
        };
        let Some(payload) = &delivery.dde_advise else {
            return Ok(None);
        };
        let (output, remove, expected_queue) = match &completion.continuation {
            WindowReturn::GetMessage { output, queue } => (output, true, *queue),
            WindowReturn::PeekMessage {
                output,
                remove,
                queue,
            } => (output, *remove, *queue),
            _ => return Err(invalid("WM_DDE_ADVISE did not complete a queue read")),
        };
        if !completion.journal.owns_return(&completion.continuation)
            || completion.journal.phase != WindowOperationCompletionPhase::Received
            || delivery.drop_files.is_some()
            || delivery.dde_data.is_some()
            || delivery.dde_poke.is_some()
            || remove != payload.native_removed
        {
            return Err(invalid(
                "WM_DDE_ADVISE options do not belong to this queue read",
            ));
        }
        let queue = self.received_dde_task_queue(expected_queue)?;
        let source = delivery
            .message
            .ok_or_else(|| invalid("WM_DDE_ADVISE options have no MSG"))?;
        output.is_live(self, memory)?;
        let output = output.try_clone()?;
        let payload = payload.clone();
        let (guest, receiver, peer, item) =
            self.receive_dde_advise(source, &payload, queue, memory, host)?;
        guest_ranges::commit_guest_output(self, memory, &output, &guest.encode())?;
        let entry = self
            .received_dde_advise
            .get_mut(&payload.receipt)
            .ok_or_else(|| {
                invalid("WM_DDE_ADVISE options receipt disappeared during projection")
            })?;
        entry.published = true;
        entry.removed |= remove;
        let answered = entry.answered;
        let free = entry.free_requested && remove;
        let allocation = entry.allocation;
        let handle = entry.guest.l_param as u16;
        if guest.message == crate::WM_DDE_ADVISE && !answered {
            self.observe_public_dde_advise_for_ack(receiver, peer, item, payload.receipt);
        }
        if free {
            if let Err(error) = self.release_or_defer_dde_global(handle, allocation) {
                self.received_dde_advise
                    .get_mut(&payload.receipt)
                    .unwrap()
                    .removed = false;
                return Err(error);
            }
        }
        if answered && remove {
            self.received_dde_advise.remove(&payload.receipt);
        }
        let completion = self
            .window_operations
            .last_mut()
            .filter(|frame| frame.id == frame_id)
            .and_then(|frame| frame.completion.as_mut())
            .ok_or_else(|| invalid("WM_DDE_ADVISE queue read disappeared after projection"))?;
        let return_kind = Win16ReturnKind::Word;
        completion.journal.phase = WindowOperationCompletionPhase::GuestProjected {
            value: 1,
            return_kind,
        };
        Ok(Some((1, return_kind)))
    }

    pub(super) fn received_dde_task_queue(
        &self,
        expected: crate::Win16HostTaskQueue,
    ) -> Result<crate::Win16GuestNotificationTarget, RuntimeError> {
        let Some((owner, guest_htask, task_selector_generation, queue)) = self.user_task_queue
        else {
            return Err(invalid("DDE has no receiving task queue"));
        };
        if queue != expected {
            return Err(invalid(
                "DDE queue completion belongs to a different native task queue",
            ));
        }
        let queue = crate::Win16GuestNotificationTarget::Task {
            owner,
            guest_htask,
            task_selector_generation,
            queue,
        };
        if !self.validate_guest_notification_target(queue) {
            return Err(invalid("DDE task or queue generation has retired"));
        }
        Ok(queue)
    }

    fn receive_dde_advise(
        &mut self,
        source: Win16HostQueuedMessage,
        payload: &Win16HostQueuedDdeAdvise,
        queue: crate::Win16GuestNotificationTarget,
        memory: &mut Memory,
        host: &mut impl RuntimeHost,
    ) -> Result<(Msg16, Win16HostWindow, Win16HostWindow, u16), RuntimeError> {
        let (
            Some(receiver),
            Win16MessageParam::DdeAdvise {
                peer,
                item,
                receipt,
            },
        ) = (source.window, source.l_param)
        else {
            return Err(invalid(
                "queued WM_DDE_ADVISE has no typed sender or receiver",
            ));
        };
        if source.source != Win16MessageSource::NativeQueue
            || source.message != crate::WM_DDE_ADVISE
            || source.w_param != 0
            || receiver.0 == 0
            || peer.0 == 0
            || receipt.0 == 0
            || receipt != payload.receipt
            || item == 0
            || DdeAdvise16::decode_prefix(&payload.options).is_none()
        {
            return Err(invalid(
                "invalid WM_DDE_ADVISE options, item, endpoints or receipt",
            ));
        }
        if let Some(entry) = self.received_dde_advise.get(&receipt) {
            if entry.source != source
                || entry.options != payload.options
                || entry.removed
                || entry.queue != queue
            {
                return Err(invalid("WM_DDE_ADVISE queue receipt was reused or changed"));
            }
            let mut guest = entry.guest;
            if self.global_handles.get(&(guest.l_param as u16)) != Some(&entry.allocation)
                || self.window_handles.get(&guest.w_param) != Some(&peer)
            {
                // An independent ownership change cannot make this cached WORD
                // identify a different allocation or sender.
                guest.message = 0;
                guest.w_param = 0;
                guest.l_param = 0;
            }
            return Ok((guest, receiver, peer, item));
        }
        if self.public_dde_item_acks.has_received_transfer(receipt) {
            return Err(invalid(
                "WM_DDE_ADVISE queue receipt already belonged to an earlier delivery",
            ));
        }
        let hwnd = self
            .owned_window_handles
            .iter()
            .copied()
            .find(|h| self.window_handles.get(h) == Some(&receiver))
            .ok_or_else(|| {
                invalid("WM_DDE_ADVISE target is not owned by the receiving Win16 task")
            })?;
        let w_param = self.map_window_handle(peer, false)?;
        let (handle, allocation) = self.copy_received_dde_global(&payload.options, memory, host)?;
        let guest = Msg16 {
            hwnd,
            message: crate::WM_DDE_ADVISE,
            w_param,
            l_param: u32::from(item) << 16 | u32::from(handle),
            time: source.time,
            pt: Point16 {
                x: source.point.x as i16,
                y: source.point.y as i16,
            },
        };
        self.received_dde_advise.insert(
            receipt,
            ReceivedAdvise {
                source,
                queue,
                options: payload.options.clone(),
                guest,
                allocation,
                published: false,
                removed: false,
                answered: false,
                free_requested: false,
            },
        );
        Ok((guest, receiver, peer, item))
    }

    pub(super) fn copy_received_dde_global(
        &mut self,
        bytes: &[u8],
        memory: &mut Memory,
        host: &mut impl RuntimeHost,
    ) -> Result<(u16, GlobalHandle), RuntimeError> {
        let size = u32::try_from(bytes.len())
            .map_err(|_| invalid("DDE block exceeds GlobalAlloc size"))?;
        let caller = self
            .modules
            .by_name(b"KERNEL")
            .map(super::global_memory::GlobalMemoryCaller::BuiltinModule);
        let handle = self.global_alloc_with_context(
            GMEM_MOVEABLE | GMEM_DDESHARE,
            size,
            caller,
            memory,
            host,
        )?;
        if handle == 0 {
            return Err(RuntimeError::new(
                Kind::ResourceExhausted,
                "no guest HGLOBAL available for incoming DDE",
            ));
        }
        let allocation = *self
            .global_handles
            .get(&handle)
            .ok_or_else(|| invalid("GlobalAlloc returned a DDE handle without an allocation"))?;
        let write = self
            .heap
            .info(allocation)
            .map_err(crate::runtime_error)
            .and_then(|info| memory.write(info.base, bytes).map_err(crate::runtime_error));
        if let Err(error) = write {
            self.global_free(handle)?;
            return Err(error);
        }
        Ok((handle, allocation))
    }

    fn received_dde_advise_for_dispatch(
        &self,
        message: &Msg16,
    ) -> Option<Win16ClassicDdeTransferId> {
        let handle = message.l_param as u16;
        let mut candidates = self.received_dde_advise.iter().filter_map(|(&id, entry)| {
            let Win16MessageParam::DdeAdvise { peer, .. } = entry.source.l_param else {
                return None;
            };
            (entry.published
                && !entry.answered
                && !entry.free_requested
                && self.validate_guest_notification_target(entry.queue)
                && entry.guest == *message
                && self.window_handles.get(&message.hwnd).copied() == entry.source.window
                && self.owned_window_handles.contains(&message.hwnd)
                && self.window_handles.get(&message.w_param) == Some(&peer)
                && self.global_handles.get(&handle) == Some(&entry.allocation)
                && !self.dde_native_dispatch_pending(DdeDispatchKind::Advise, id))
            .then_some(id)
        });
        let first = candidates.next()?;
        candidates.next().is_none().then_some(first)
    }

    #[cfg(test)]
    pub(super) fn can_dispatch_received_dde_advise(&self, msg: &Msg16) -> bool {
        self.received_dde_advise_for_dispatch(msg).is_some()
    }

    pub(super) fn dispatch_received_dde_advise(
        &mut self,
        registers: &mut guest_core::Registers,
        memory: &mut Memory,
        host: &mut impl RuntimeHost,
        msg: Msg16,
        return_to: (u16, u16, u32),
    ) -> Result<Option<u8>, RuntimeError> {
        let Some(id) = self.received_dde_advise_for_dispatch(&msg) else {
            return self.complete_return(
                registers,
                return_to.0,
                return_to.1,
                return_to.2,
                0,
                Win16ReturnKind::Dword,
            );
        };
        if self.window_procedures.contains_key(&msg.hwnd)
            || self.dialog_procedures.contains_key(&msg.hwnd)
            || self.native_subclass_procedure(msg.hwnd).is_some()
        {
            return self.begin_guest_dispatch_callback(registers, memory, msg, false, return_to);
        }
        let entry = &self.received_dde_advise[&id];
        let mut native = entry.source;
        // The native procedure receives its original packed options. A guest
        // edit (including any trailing bytes) cannot be reproduced by that MSG.
        if !entry.removed
            || self
                .copy_global_bytes(msg.l_param as u16, memory)?
                .as_deref()
                != Some(self.received_dde_advise[&id].options.as_slice())
        {
            return self.complete_return(
                registers,
                return_to.0,
                return_to.1,
                return_to.2,
                0,
                Win16ReturnKind::Dword,
            );
        }
        native.source = Win16MessageSource::GuestMessage;
        native.point = crate::Win16HostPoint {
            x: msg.pt.x.into(),
            y: msg.pt.y.into(),
        };
        self.begin_window_operation(
            registers,
            memory,
            host,
            crate::Win16WindowOperation::DispatchMessage { message: native },
            WindowReturn::DdeDispatch {
                kind: DdeDispatchKind::Advise,
                receipt: id,
            },
            return_to,
        )
    }

    pub(super) fn finish_native_dde_advise_dispatch(
        &mut self,
        receipt: Win16ClassicDdeTransferId,
        accepted: bool,
    ) -> Result<(), RuntimeError> {
        if accepted {
            self.retire_native_dde_item_ack(crate::Win16DdeItemAckKind::Advise, receipt);
            // The native recipient owns its original options. The guest has
            // only the local projection, which the bridge can now reclaim.
            self.finish_received_dde_advise(receipt, true)?;
        }
        Ok(())
    }

    pub(super) fn retire_received_dde_advise(
        &mut self,
        receipt: Win16ClassicDdeTransferId,
        positive: bool,
    ) -> Result<(), RuntimeError> {
        self.finish_received_dde_advise(receipt, !positive)
    }

    fn finish_received_dde_advise(
        &mut self,
        receipt: Win16ClassicDdeTransferId,
        release_shadow: bool,
    ) -> Result<(), RuntimeError> {
        let Some(entry) = self.received_dde_advise.get_mut(&receipt) else {
            return Ok(());
        };
        entry.answered = true;
        // A positive ACK transfers the copy to the application. A negative ACK
        // leaves its independent local copy with the bridge until release.
        entry.free_requested |= release_shadow;
        if entry.removed {
            let handle = entry.guest.l_param as u16;
            let allocation = entry.allocation;
            if entry.free_requested {
                self.release_or_defer_dde_global(handle, allocation)?;
            }
            self.received_dde_advise.remove(&receipt);
        }
        Ok(())
    }

    pub(super) fn retain_peeked_advise_on_free(
        &mut self,
        handle: u16,
        allocation: GlobalHandle,
    ) -> bool {
        if let Some(entry) = self.received_dde_advise.values_mut().find(|entry| {
            !entry.removed && entry.guest.l_param as u16 == handle && entry.allocation == allocation
        }) {
            // The same MSG remains observable; defer the guest's GlobalFree
            // request until PM_REMOVE, preserving the original HGLOBAL identity.
            entry.free_requested = true;
            return true;
        }
        false
    }

    pub(super) fn retire_window_dde_advise(
        &mut self,
        window: Win16HostWindow,
    ) -> Result<(), RuntimeError> {
        let receipts: Vec<_> = self
            .received_dde_advise
            .iter()
            .filter_map(|(&id, entry)| (entry.source.window == Some(window)).then_some(id))
            .collect();
        for id in receipts {
            let entry = self.received_dde_advise.get_mut(&id).unwrap();
            entry.removed = true;
            let positive = entry.answered && !entry.free_requested;
            self.retire_received_dde_advise(id, positive)?;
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
    fn public_dde_advise_receive_malformed_receipt_or_changed_peek_is_transactional() {
        let mut runtime = Runtime::load(&tiny_ne_executable(), &[], b"ADVISE.EXE").unwrap();
        let state = runtime.win16.as_mut().unwrap();
        let receiver = Win16HostWindow(123);
        let peer = Win16HostWindow(456);
        let receipt = Win16ClassicDdeTransferId(789);
        let source = Win16HostQueuedMessage {
            window: Some(receiver),
            source: Win16MessageSource::NativeQueue,
            message: crate::WM_DDE_ADVISE,
            w_param: 0,
            time: 11,
            l_param: Win16MessageParam::DdeAdvise {
                peer,
                item: 1,
                receipt,
            },
            point: Win16HostPoint { x: 0, y: 0 },
        };
        let payload = Win16HostQueuedDdeAdvise {
            receipt,
            options: vec![0, 0x80, 1, 0, 9],
            native_removed: false,
        };
        let owner = state.tasks.current().unwrap();
        let task = state.task_handles[&owner];
        let generation = state
            .selectors
            .reference(guest_core::Selector(task))
            .unwrap()
            .generation();
        state.user_task_queue = Some((owner, task, generation, crate::Win16HostTaskQueue(12)));
        let queue = state
            .received_dde_task_queue(crate::Win16HostTaskQueue(12))
            .unwrap();
        assert!(
            state
                .received_dde_task_queue(crate::Win16HostTaskQueue(13))
                .is_err()
        );
        let initial = state.global_handles.len();
        // A foreign receiving HWND cannot acquire a local options allocation.
        assert!(
            state
                .receive_dde_advise(source, &payload, queue, &mut runtime.memory, &mut NoHost)
                .is_err()
        );
        assert_eq!(state.global_handles.len(), initial);
        state.map_window_handle(receiver, true).unwrap();
        for (s, p) in [
            (
                Win16HostQueuedMessage {
                    source: Win16MessageSource::GuestMessage,
                    ..source
                },
                payload.clone(),
            ),
            (
                Win16HostQueuedMessage {
                    l_param: Win16MessageParam::Scalar(17),
                    ..source
                },
                payload.clone(),
            ),
            (
                Win16HostQueuedMessage {
                    w_param: 1,
                    ..source
                },
                payload.clone(),
            ),
            (
                Win16HostQueuedMessage {
                    l_param: Win16MessageParam::DdeAdvise {
                        peer,
                        item: 0,
                        receipt,
                    },
                    ..source
                },
                payload.clone(),
            ),
            (
                source,
                Win16HostQueuedDdeAdvise {
                    options: vec![0, 0x80, 1],
                    ..payload.clone()
                },
            ),
            (
                source,
                Win16HostQueuedDdeAdvise {
                    receipt: Win16ClassicDdeTransferId(7),
                    ..payload.clone()
                },
            ),
        ] {
            assert!(
                state
                    .receive_dde_advise(s, &p, queue, &mut runtime.memory, &mut NoHost)
                    .is_err()
            );
            assert_eq!(state.global_handles.len(), initial);
        }
        let (first, _, _, _) = state
            .receive_dde_advise(source, &payload, queue, &mut runtime.memory, &mut NoHost)
            .unwrap();
        assert!(!state.can_dispatch_received_dde_advise(&first));
        let mut edited = payload.clone();
        edited.options[4] = 10;
        assert!(
            state
                .receive_dde_advise(source, &edited, queue, &mut runtime.memory, &mut NoHost)
                .is_err()
        );
        let changed_time = Win16HostQueuedMessage { time: 12, ..source };
        assert!(
            state
                .receive_dde_advise(
                    changed_time,
                    &payload,
                    queue,
                    &mut runtime.memory,
                    &mut NoHost
                )
                .is_err()
        );
        assert_eq!(state.global_handles.len(), initial + 1);
        state.retire_window_handle(first.hwnd).unwrap();
        assert_eq!(state.global_handles.len(), initial);
        assert!(!state.can_dispatch_received_dde_advise(&first));
    }
}
