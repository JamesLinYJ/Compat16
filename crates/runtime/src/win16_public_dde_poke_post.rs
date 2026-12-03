//! Public WM_DDE_POKE always expects a reply. Only a positive ACK of a
//! release-marked block transfers ownership of the original guest allocation.
use super::{
    BlockMessage, RuntimeError, Transfer, Win16ClassicDdeGuestGlobal, Win16HostWindow,
    Win16MessageCall, Win16MessageCallContinuation as Call, Win16State, WindowReturn,
};
use guest_core::memory::Memory;
use win16_abi::dde_abi::DdePoke16;

impl Win16State {
    pub(in crate::win16_runtime) fn prepare_public_dde_poke_post(
        &mut self,
        recipient: u16,
        sender: u16,
        l_param: u32,
        memory: &Memory,
    ) -> Result<Option<(Win16MessageCall, Call)>, RuntimeError> {
        let item = (l_param >> 16) as u16;
        let (Some(_), Some(sender), Some(&recipient)) = (
            self.public_dde_posting_owner(),
            self.owned_dde_window(sender),
            self.window_handles.get(&recipient),
        ) else {
            return Ok(None);
        };
        if item == 0
            || self.posted_dde_poke_route_pending(sender, recipient, item)
            || self.posted_dde_data_route_pending(sender, recipient, item)
            || self.posted_dde_advise_route_pending(sender, recipient, item)
            || self.posted_dde_request_route_pending(sender, recipient, item)
            || self.posted_dde_unadvise_route_pending(sender, recipient, item)
        {
            return Ok(None);
        }
        let Some((global, bytes)) =
            self.copy_public_dde_block(l_param as u16, DdePoke16::SIZE, memory)?
        else {
            return Ok(None);
        };
        let Some(header) = DdePoke16::decode_inline(&bytes) else {
            return Ok(None);
        };
        let release = header.release();
        if self.posted_dde_advises.holds(global)
            || self.posted_dde_blocks.conflicts(global, release)
            || self.in_flight_poke_global_conflicts(global, release)
            || self
                .window_operations
                .iter()
                .any(|frame| match frame.continuation() {
                    Some(WindowReturn::MessageCall(Call::DdeAdvisePost {
                        client,
                        server,
                        item: other,
                        options,
                    })) => {
                        (*client, *server, *other) == (sender, recipient, item)
                            || *options == global
                    }
                    Some(WindowReturn::MessageCall(Call::DdeDataPost {
                        server,
                        client,
                        item: other,
                        block,
                        ..
                    })) => {
                        ((*server, *client, *other) == (sender, recipient, item)
                            && block.is_none_or(|(_, h)| h.acknowledge_requested()))
                            || block.is_some_and(|(g, h)| {
                                g == global && (release || h.release_after_receive())
                            })
                    }
                    _ => false,
                })
        {
            return Ok(None);
        }
        Ok(Some((
            Win16MessageCall::PostDdePoke {
                window: recipient,
                sender,
                item,
                bytes,
            },
            Call::DdePokePost {
                sender,
                recipient,
                item,
                global,
                release,
            },
        )))
    }

    pub(in crate::win16_runtime::public_dde) fn in_flight_poke_global_conflicts(
        &self,
        global: Win16ClassicDdeGuestGlobal,
        release: bool,
    ) -> bool {
        self.window_operations.iter().any(|frame| matches!(
            frame.continuation(),
            Some(WindowReturn::MessageCall(Call::DdePokePost {global: other, release: owns, ..}))
                if *other == global && (release || *owns)
        ))
    }

    pub(in crate::win16_runtime) fn posted_dde_poke_route_pending(
        &self,
        sender: Win16HostWindow,
        recipient: Win16HostWindow,
        item: u16,
    ) -> bool {
        let owner = self.tasks.current();
        let route = (sender, recipient, item);
        self.posted_dde_blocks
            .pending
            .iter()
            .any(|((family, _), pending)| {
                *family == BlockMessage::Poke
                    && Some(pending.owner) == owner
                    && (pending.sender, pending.recipient, pending.item) == route
            })
            || self.window_operations.iter().any(|frame| {
                let Some(WindowReturn::MessageCall(Call::DdePokePost {
                    sender,
                    recipient,
                    item,
                    global,
                    ..
                })) = frame.continuation()
                else {
                    return false;
                };
                Some(global.owner) == owner && (*sender, *recipient, *item) == route
            })
    }

    pub(in crate::win16_runtime) fn posted_dde_poke_matches(
        &self,
        sender: Win16HostWindow,
        recipient: Win16HostWindow,
        item: u16,
        transfer: Transfer,
    ) -> bool {
        self.posted_block_matches(BlockMessage::Poke, sender, recipient, item, transfer)
    }

    pub(in crate::win16_runtime) fn acknowledge_posted_dde_poke(
        &mut self,
        sender: Win16HostWindow,
        recipient: Win16HostWindow,
        item: u16,
        transfer: Transfer,
        positive: bool,
    ) -> Result<bool, RuntimeError> {
        self.acknowledge_posted_block(
            BlockMessage::Poke,
            sender,
            recipient,
            item,
            transfer,
            positive,
        )
    }
}
