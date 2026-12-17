//! Sender's guest HGLOBAL stays with the application on post failure or a
//! negative acknowledgment. Across a positive ACK, retire only its original
//! allocation generation, independently of the receiver's transfer copy.
use super::Win16State;
use crate::win16_host_message_calls::Win16MessageCallContinuation;
use crate::{
    DiagnosticKind, RuntimeError, Win16ClassicDdeGuestGlobal, Win16ClassicDdeTransferId,
    Win16HostWindow, Win16MessageCall,
};
use guest_core::memory::Memory;
use std::collections::BTreeMap;
use win16_abi::{dde_abi::DdeAdvise16, global::GMEM_DDESHARE};

#[derive(Clone, Copy)]
struct Posted {
    client: Win16HostWindow,
    server: Win16HostWindow,
    item: u16,
    options: Win16ClassicDdeGuestGlobal,
}

#[derive(Default)]
pub(in crate::win16_runtime) struct PostedDdeAdvises {
    pending: BTreeMap<Win16ClassicDdeTransferId, Posted>,
    deferred_free: BTreeMap<u16, Win16ClassicDdeGuestGlobal>,
}

impl PostedDdeAdvises {
    pub(in crate::win16_runtime) fn record(
        &mut self,
        client: Win16HostWindow,
        server: Win16HostWindow,
        item: u16,
        options: Win16ClassicDdeGuestGlobal,
        id: Win16ClassicDdeTransferId,
    ) -> Result<(), RuntimeError> {
        use std::collections::btree_map::Entry;
        if id.0 != 0 {
            if let Entry::Vacant(slot) = self.pending.entry(id) {
                slot.insert(Posted {
                    client,
                    server,
                    item,
                    options,
                });
                return Ok(());
            }
        }
        Err(RuntimeError::new(
            DiagnosticKind::InternalInvariant,
            "successful WM_DDE_ADVISE post requires a unique nonzero transaction identity",
        ))
    }

    /// An ACK queued to a destroyed client cannot reach the original application
    /// window. A server can post its ACK and then disappear before the client
    /// dequeues it, so server retirement alone does not cancel the transfer.
    pub(in crate::win16_runtime) fn retire_client(&mut self, client: Win16HostWindow) {
        self.pending.retain(|_, posted| posted.client != client);
    }

    pub(super) fn holds(&self, options: Win16ClassicDdeGuestGlobal) -> bool {
        self.pending.values().any(|p| p.options == options)
            || self.deferred_free.get(&options.handle) == Some(&options)
    }
}

impl Win16State {
    pub(in crate::win16_runtime) fn prepare_public_dde_advise_post(
        &mut self,
        recipient: u16,
        sender: u16,
        l_param: u32,
        memory: &Memory,
    ) -> Result<Option<(Win16MessageCall, Win16MessageCallContinuation)>, RuntimeError> {
        let item = (l_param >> 16) as u16;
        let handle = l_param as u16;
        let (Some(client), Some(&server)) = (
            self.owned_dde_window(sender),
            self.window_handles.get(&recipient),
        ) else {
            return Ok(None);
        };
        if item == 0
            || self.posted_dde_data_route_pending(client, server, item)
            || self.posted_dde_poke_route_pending(client, server, item)
            || self.posted_dde_request_route_pending(client, server, item)
            || self.posted_dde_unadvise_route_pending(client, server, item)
        {
            return Ok(None);
        }
        let Some((options, bytes)) =
            self.copy_public_dde_block(handle, DdeAdvise16::SIZE, memory)?
        else {
            return Ok(None);
        };
        if self.posted_dde_advises.holds(options)
            || self.posted_dde_blocks.conflicts(options, true)
            || self.in_flight_poke_global_conflicts(options, true)
        {
            return Ok(None);
        }
        Ok(Some((
            Win16MessageCall::PostDdeAdvise {
                window: server,
                sender: client,
                item,
                options: bytes,
            },
            Win16MessageCallContinuation::DdeAdvisePost {
                client,
                server,
                item,
                options,
            },
        )))
    }

    pub(super) fn copy_public_dde_block(
        &mut self,
        handle: u16,
        minimum_size: usize,
        memory: &Memory,
    ) -> Result<Option<(Win16ClassicDdeGuestGlobal, Vec<u8>)>, RuntimeError> {
        let Some(&identity) = self.global_handles.get(&handle) else {
            return Ok(None);
        };
        let info = match self.heap.info(identity) {
            Ok(info) => info,
            Err(win16_abi::Win16Error::InvalidHandle | win16_abi::Win16Error::StaleHandle) => {
                return Ok(None);
            }
            Err(error) => return Err(crate::runtime_error(error)),
        };
        if Some(info.owner) != self.tasks.current()
            || info.allocation_flags & GMEM_DDESHARE == 0
            || info.discarded
            || info.size < minimum_size as u32
        {
            return Ok(None);
        }
        let options = Win16ClassicDdeGuestGlobal {
            owner: info.owner,
            handle,
            generation: identity.generation(),
        };
        let bytes = match self.copy_global_bytes(handle, memory) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => return Ok(None),
            Err(error) if error.kind() == DiagnosticKind::ResourceExhausted => return Ok(None),
            Err(error) => return Err(error),
        };
        Ok(Some((options, bytes)))
    }

    pub(in crate::win16_runtime) fn posted_dde_advise_route_pending(
        &self,
        client: Win16HostWindow,
        server: Win16HostWindow,
        item: u16,
    ) -> bool {
        self.posted_dde_advises.pending.values().any(|p| {
            p.client == client
                && p.server == server
                && p.item == item
                && Some(p.options.owner) == self.tasks.current()
        })
    }

    pub(in crate::win16_runtime) fn posted_dde_advise_matches(
        &self,
        client: Win16HostWindow,
        server: Win16HostWindow,
        item: u16,
        transfer: Win16ClassicDdeTransferId,
    ) -> bool {
        self.posted_dde_advises
            .pending
            .get(&transfer)
            .is_some_and(|p| {
                p.client == client
                    && p.server == server
                    && p.item == item
                    && Some(p.options.owner) == self.tasks.current()
            })
    }

    pub(in crate::win16_runtime) fn acknowledge_posted_dde_advise(
        &mut self,
        client: Win16HostWindow,
        server: Win16HostWindow,
        item: u16,
        transfer: Win16ClassicDdeTransferId,
        positive: bool,
    ) -> Result<bool, RuntimeError> {
        if !self.posted_dde_advise_matches(client, server, item, transfer) {
            return Ok(false);
        }
        let options = self.posted_dde_advises.pending[&transfer].options;
        if positive {
            if let Some(allocation) = self
                .global_handles
                .get(&options.handle)
                .copied()
                .filter(|allocation| allocation.generation() == options.generation)
            {
                self.release_or_defer_dde_global(options.handle, allocation)?;
            }
        }
        self.posted_dde_advises.pending.remove(&transfer);
        Ok(true)
    }

    /// Release either the sender's original or the recipient's transfer copy.
    /// The caller supplies the allocation identity it acquired for that role.
    pub(in crate::win16_runtime) fn release_or_defer_dde_global(
        &mut self,
        handle: u16,
        allocation: win16_abi::GlobalHandle,
    ) -> Result<(), RuntimeError> {
        if self.global_handles.get(&handle) != Some(&allocation) {
            return Ok(());
        }
        let owner = self
            .heap
            .info(allocation)
            .map_err(crate::runtime_error)?
            .owner;
        if self.global_free(handle)? != 0 {
            self.posted_dde_advises.deferred_free.insert(
                handle,
                Win16ClassicDdeGuestGlobal {
                    owner,
                    handle,
                    generation: allocation.generation(),
                },
            );
        }
        Ok(())
    }

    pub(in crate::win16_runtime) fn retry_page_unlocked_dde_advise(
        &mut self,
        identity: win16_abi::GlobalHandle,
    ) -> Result<(), RuntimeError> {
        let handle = self
            .posted_dde_advises
            .deferred_free
            .values()
            .find_map(|g| {
                (self.global_handles.get(&g.handle) == Some(&identity)).then_some(g.handle)
            });
        if let Some(handle) = handle {
            self.retry_dde_advise_free(handle)?;
        }
        Ok(())
    }

    pub(in crate::win16_runtime) fn retry_dde_advise_free(
        &mut self,
        handle: u16,
    ) -> Result<(), RuntimeError> {
        let Some(options) = self.posted_dde_advises.deferred_free.get(&handle).copied() else {
            return Ok(());
        };
        if self
            .global_handles
            .get(&handle)
            .is_none_or(|id| id.generation() != options.generation)
            || self.global_free(handle)? == 0
        {
            self.posted_dde_advises.deferred_free.remove(&handle);
        }
        Ok(())
    }
}
