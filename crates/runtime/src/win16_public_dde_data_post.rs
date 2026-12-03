//! Original guest allocations for public DATA and POKE posts. Recipients see an
//! independent copy. A rejected transfer or a borrowed block stays with the sender.
use super::{Kind, RuntimeError, Win16HostWindow, Win16MessageCall, Win16State};
use crate::win16_host_message_calls::Win16MessageCallContinuation;
use crate::win16_runtime::windows::{WindowOperationCompletionPhase, WindowReturn};
use crate::{
    Win16ClassicDdeGuestGlobal, Win16ClassicDdeTransferId as Transfer, Win16MessageCallResult,
    Win16WindowResult,
};
use guest_core::{OwnerId, memory::Memory};
use std::collections::BTreeMap;
use win16_abi::{Win16ReturnKind, dde_abi::DdeData16};

#[path = "win16_public_dde_poke_post.rs"]
mod poke;

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum BlockMessage {
    Data,
    Poke,
}

#[derive(Clone, Copy)]
struct Pending {
    owner: OwnerId,
    sender: Win16HostWindow,
    recipient: Win16HostWindow,
    item: u16,
    global: Option<Win16ClassicDdeGuestGlobal>,
    release: bool,
}

#[derive(Default)]
pub(in crate::win16_runtime) struct PostedDdeBlocks {
    // Each native message family allocates transfer IDs independently.
    pending: BTreeMap<(BlockMessage, Transfer), Pending>,
}

impl PostedDdeBlocks {
    // Several readers may borrow one original; a transfer that can retire it
    // on positive acknowledgment needs exclusive ownership of that generation.
    pub(super) fn conflicts(&self, global: Win16ClassicDdeGuestGlobal, release: bool) -> bool {
        self.pending
            .values()
            .any(|p| p.global == Some(global) && (p.release || release))
    }

    pub(in crate::win16_runtime) fn retire_sender(&mut self, sender: Win16HostWindow) {
        self.pending.retain(|_, p| p.sender != sender);
    }
}

impl Win16State {
    pub(in crate::win16_runtime) fn prepare_public_dde_data_post(
        &mut self,
        recipient: u16,
        sender: u16,
        l_param: u32,
        memory: &Memory,
    ) -> Result<Option<(Win16MessageCall, Win16MessageCallContinuation)>, RuntimeError> {
        let item = (l_param >> 16) as u16;
        let handle = l_param as u16;
        let Some(owner) = self.tasks.current() else {
            return Ok(None);
        };
        let (Some(server), Some(&client)) = (
            self.owned_dde_window(sender),
            self.window_handles.get(&recipient),
        ) else {
            return Ok(None);
        };
        if item == 0 {
            return Ok(None);
        }
        let (call, block, request) = if handle == 0 {
            (
                Win16MessageCall::PostDdeData {
                    window: client,
                    sender: server,
                    item,
                    bytes: None,
                },
                None,
                None,
            )
        } else {
            let Some((global, bytes)) =
                self.copy_public_dde_block(handle, DdeData16::SIZE, memory)?
            else {
                return Ok(None);
            };
            let Some(header) = DdeData16::decode_inline(&bytes) else {
                return Ok(None);
            };
            if self.posted_dde_advises.holds(global)
                || (header.acknowledge_requested()
                    && (self.posted_dde_advise_route_pending(server, client, item)
                        || self.posted_dde_poke_route_pending(server, client, item)
                        || self.posted_dde_request_route_pending(server, client, item)
                        || self.posted_dde_unadvise_route_pending(server, client, item)))
                || self.in_flight_poke_global_conflicts(global, header.release_after_receive())
                || self
                    .posted_dde_blocks
                    .conflicts(global, header.release_after_receive())
            {
                return Ok(None);
            }
            let request = if header.response() {
                self.received_dde_request_for_response(server, client, item, header.format)
            } else {
                None
            };
            let call = match request {
                Some(request) => Win16MessageCall::PostDdeRequestResponse {
                    window: client,
                    sender: server,
                    item,
                    bytes,
                    request,
                },
                None => Win16MessageCall::PostDdeData {
                    window: client,
                    sender: server,
                    item,
                    bytes: Some(bytes),
                },
            };
            (call, Some((global, header)), request)
        };
        Ok(Some((
            call,
            Win16MessageCallContinuation::DdeDataPost {
                request,
                owner,
                server,
                client,
                item,
                block,
            },
        )))
    }

    pub(in crate::win16_runtime) fn posted_dde_data_route_pending(
        &self,
        server: Win16HostWindow,
        client: Win16HostWindow,
        item: u16,
    ) -> bool {
        self.posted_dde_blocks
            .pending
            .iter()
            .any(|((family, _), p)| {
                *family == BlockMessage::Data
                    && p.sender == server
                    && p.recipient == client
                    && p.item == item
                    && Some(p.owner) == self.tasks.current()
            })
    }

    pub(in crate::win16_runtime) fn posted_dde_data_matches(
        &self,
        server: Win16HostWindow,
        client: Win16HostWindow,
        item: u16,
        transfer: Transfer,
    ) -> bool {
        self.posted_block_matches(BlockMessage::Data, server, client, item, transfer)
    }

    fn posted_block_matches(
        &self,
        family: BlockMessage,
        sender: Win16HostWindow,
        recipient: Win16HostWindow,
        item: u16,
        transfer: Transfer,
    ) -> bool {
        self.posted_dde_blocks
            .pending
            .get(&(family, transfer))
            .is_some_and(|p| {
                (p.sender, p.recipient, p.item) == (sender, recipient, item)
                    && Some(p.owner) == self.tasks.current()
            })
    }

    pub(in crate::win16_runtime) fn acknowledge_posted_dde_data(
        &mut self,
        server: Win16HostWindow,
        client: Win16HostWindow,
        item: u16,
        transfer: Transfer,
        positive: bool,
    ) -> Result<bool, RuntimeError> {
        self.acknowledge_posted_block(BlockMessage::Data, server, client, item, transfer, positive)
    }

    fn acknowledge_posted_block(
        &mut self,
        family: BlockMessage,
        sender: Win16HostWindow,
        recipient: Win16HostWindow,
        item: u16,
        transfer: Transfer,
        positive: bool,
    ) -> Result<bool, RuntimeError> {
        if !self.posted_block_matches(family, sender, recipient, item, transfer) {
            return Ok(false);
        }
        let key = (family, transfer);
        let p = self.posted_dde_blocks.pending[&key];
        if let Some(global) = p.global.filter(|_| positive && p.release) {
            self.retire_sent_dde_data(global)?;
        }
        self.posted_dde_blocks.pending.remove(&key);
        Ok(true)
    }

    fn retire_sent_dde_data(
        &mut self,
        global: Win16ClassicDdeGuestGlobal,
    ) -> Result<(), RuntimeError> {
        let Some(&id) = self.global_handles.get(&global.handle) else {
            return Ok(());
        };
        if id.generation() == global.generation {
            self.release_or_defer_dde_global(global.handle, id)?;
        }
        Ok(())
    }

    pub(in crate::win16_runtime) fn project_dde_block_post(
        &mut self,
        frame_id: u64,
    ) -> Result<Option<(u32, Win16ReturnKind)>, RuntimeError> {
        let Some(completion) = self
            .window_operations
            .last()
            .filter(|frame| frame.id == frame_id)
            .and_then(|frame| frame.completion.as_ref())
        else {
            return Ok(None);
        };
        let WindowReturn::MessageCall(call) = &completion.continuation else {
            return Ok(None);
        };
        let (family, pending, ack, transfer, request) = match call {
            Win16MessageCallContinuation::DdeDataPost {
                request,
                owner,
                server,
                client,
                item,
                block,
            } => {
                let (transfer, warm_ack) = match &completion.result {
                    Win16WindowResult::MessageCall(Win16MessageCallResult::DdeDataPosted(id)) => {
                        (*id, false)
                    }
                    Win16WindowResult::MessageCall(
                        Win16MessageCallResult::DdeWarmDataAckRequested(id),
                    ) if block.is_none() => (Some(*id), true),
                    _ => return Err(invalid_block_post()),
                };
                // Only the host knows the warm subscription's acknowledgment policy.
                // It must reject an ambiguous ACK-bearing post before native publication.
                if warm_ack && self.posted_dde_poke_route_pending(*server, *client, *item) {
                    return Err(invalid_block_post());
                }
                let pending = Pending {
                    owner: *owner,
                    sender: *server,
                    recipient: *client,
                    item: *item,
                    global: block.map(|(global, _)| global),
                    release: block.is_some_and(|(_, header)| header.release_after_receive()),
                };
                (
                    BlockMessage::Data,
                    pending,
                    warm_ack || block.is_some_and(|(_, header)| header.acknowledge_requested()),
                    transfer,
                    *request,
                )
            }
            Win16MessageCallContinuation::DdePokePost {
                sender,
                recipient,
                item,
                global,
                release,
            } => {
                let Win16WindowResult::MessageCall(Win16MessageCallResult::DdePokePosted(transfer)) =
                    completion.result
                else {
                    return Err(invalid_block_post());
                };
                let pending = Pending {
                    owner: global.owner,
                    sender: *sender,
                    recipient: *recipient,
                    item: *item,
                    global: Some(*global),
                    release: *release,
                };
                (BlockMessage::Poke, pending, true, transfer, None)
            }
            _ => return Ok(None),
        };
        if let Some(id) = transfer {
            let key = (family, id);
            if id.0 == 0 || self.posted_dde_blocks.pending.contains_key(&key) {
                return Err(invalid_block_post());
            }
            if let Some(request) = request {
                self.retire_received_dde_request(request.transfer)?;
                self.answer_public_dde_request_with_data(
                    pending.sender,
                    pending.recipient,
                    request.original_item,
                    request.transfer,
                );
            }
            if ack {
                // A POKE sender may be destroyed by a nested callback before USER returns.
                if family != BlockMessage::Poke
                    || self
                        .owned_window_handles
                        .iter()
                        .any(|h| self.window_handles.get(h) == Some(&pending.sender))
                {
                    self.posted_dde_blocks.pending.insert(key, pending);
                }
            } else if let Some(global) = pending.global.filter(|_| pending.release) {
                self.retire_sent_dde_data(global)?;
            }
        }
        let value = u32::from(transfer.is_some());
        let return_kind = Win16ReturnKind::Word;
        let completion = self
            .window_operations
            .last_mut()
            .filter(|frame| frame.id == frame_id)
            .and_then(|frame| frame.completion.as_mut())
            .ok_or_else(invalid_block_post)?;
        completion.journal.phase =
            WindowOperationCompletionPhase::GuestProjected { value, return_kind };
        Ok(Some((value, return_kind)))
    }
}

fn invalid_block_post() -> RuntimeError {
    RuntimeError::new(
        Kind::InternalInvariant,
        "invalid DDE data-block post completion or transfer identity",
    )
}
