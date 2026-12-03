//! REQUEST and UNADVISE both carry an item and a format. REQUEST replies with
//! DATA or a negative ACK. UNADVISE allows zero fields and either ACK sign.
use super::{Kind, RuntimeError, Win16HostWindow, Win16MessageCall, Win16State};
use crate::Win16ClassicDdeTransferId as Transfer;
use crate::win16_host_message_calls::{
    DdeScalarPost as Post, Win16MessageCallContinuation as Call,
};
use crate::win16_runtime::windows::WindowReturn;
use guest_core::{OwnerId, Selector};
use std::collections::{BTreeMap, btree_map::Entry};
use win16_abi::dde_abi::DdeItemFormat16;

#[derive(Clone, Copy, Eq, PartialEq)]
struct Route {
    owner: OwnerId,
    client: Win16HostWindow,
    server: Win16HostWindow,
    item: u16,
}

#[derive(Default)]
pub(in crate::win16_runtime) struct PostedDdeRequests {
    pending: BTreeMap<Transfer, (Post, Route, u16)>,
}

impl PostedDdeRequests {
    fn matching(
        &self,
        kind: Post,
        route: Route,
        format: Option<u16>,
    ) -> impl Iterator<Item = Transfer> + '_ {
        self.pending
            .iter()
            .filter_map(move |(id, (operation, stored, cf))| {
                (*operation == kind
                    && *stored == route
                    && format.is_none_or(|expected| expected == *cf))
                .then_some(*id)
            })
    }

    fn conflicts(&self, kind: Post, route: Route, format: u16) -> bool {
        self.pending.values().any(|(other, stored, cf)| {
            *stored == route
                && (kind == Post::Unadvise || *other == Post::Unadvise || *cf == format)
        })
    }

    pub(in crate::win16_runtime) fn record(
        &mut self,
        kind: Post,
        owner: OwnerId,
        client: Win16HostWindow,
        server: Win16HostWindow,
        item: u16,
        format: u16,
        id: Transfer,
    ) -> Result<(), RuntimeError> {
        let route = Route {
            owner,
            client,
            server,
            item,
        };
        if id.0 != 0
            && !self.conflicts(kind, route, format)
            && let Entry::Vacant(slot) = self.pending.entry(id)
        {
            slot.insert((kind, route, format));
            return Ok(());
        }
        Err(RuntimeError::new(
            Kind::InternalInvariant,
            "a scalar DDE post requires a distinct route and nonzero transfer identity",
        ))
    }

    pub(in crate::win16_runtime) fn retire_client(&mut self, client: Win16HostWindow) {
        self.pending
            .retain(|_, (_, route, _)| route.client != client);
    }
}

impl Win16State {
    pub(super) fn public_dde_posting_owner(&self) -> Option<OwnerId> {
        let owner = self.tasks.current()?;
        // Owned aliases belong to the worker. Scheduling a second guest task
        // does not transfer that worker or its windows to the new caller.
        let owns_worker = match self.user_task_queue {
            Some((task_owner, task, generation, _)) => {
                owner == task_owner
                    && self.task_handles.get(&owner) == Some(&task)
                    && self
                        .selectors
                        .reference(Selector(task))
                        .is_ok_and(|s| s.generation() == generation)
            }
            // Before the lazy USER queue bind, the sole task has no competing owner.
            None => self.tasks.live_count() == 1 && self.task_handles.contains_key(&owner),
        };
        owns_worker.then_some(owner)
    }

    pub(in crate::win16_runtime) fn prepare_public_dde_scalar_post(
        &self,
        kind: Post,
        recipient: u16,
        sender: u16,
        l_param: u32,
    ) -> Option<(Win16MessageCall, Call)> {
        let DdeItemFormat16 { item, format } = DdeItemFormat16::from_lparam(l_param);
        let owner = self.public_dde_posting_owner()?;
        let server = *self.window_handles.get(&recipient)?;
        let client = self.owned_dde_window(sender)?;
        let route = Route {
            owner,
            client,
            server,
            item,
        };
        if (kind == Post::Request && (item == 0 || format == 0))
            || self.posted_dde_requests.conflicts(kind, route, format)
            || self.posted_dde_advise_route_pending(client, server, item)
            || self.posted_dde_data_route_pending(client, server, item)
            || self.posted_dde_poke_route_pending(client, server, item)
            || self.window_operations.iter().any(|frame| {
                let Some(WindowReturn::MessageCall(call)) = frame.continuation() else {
                    return false;
                };
                match call {
                    Call::DdeScalarPost {
                        kind: other,
                        owner: task,
                        client: from,
                        server: to,
                        item: original,
                        format: cf,
                    } => {
                        *task == owner
                            && (*from, *to, *original) == (client, server, item)
                            && (kind == Post::Unadvise || *other == Post::Unadvise || *cf == format)
                    }
                    Call::DdeAdvisePost {
                        client: from,
                        server: to,
                        item: original,
                        ..
                    } => (*from, *to, *original) == (client, server, item),
                    Call::DdeDataPost {
                        owner: task,
                        server: from,
                        client: to,
                        item: original,
                        block,
                        ..
                    } => {
                        *task == owner
                            && (*from, *to, *original) == (client, server, item)
                            && block.is_none_or(|(_, header)| header.acknowledge_requested())
                    }
                    _ => false,
                }
            })
        {
            return None;
        }
        let call = match kind {
            Post::Request => Win16MessageCall::PostDdeRequest {
                window: server,
                sender: client,
                item,
                format,
            },
            Post::Unadvise => Win16MessageCall::PostDdeUnadvise {
                window: server,
                sender: client,
                item,
                format,
            },
        };
        Some((
            call,
            Call::DdeScalarPost {
                kind,
                owner,
                client,
                server,
                item,
                format,
            },
        ))
    }

    fn posted_scalar_route_pending(
        &self,
        kind: Post,
        client: Win16HostWindow,
        server: Win16HostWindow,
        item: u16,
    ) -> bool {
        let Some(owner) = self.tasks.current() else {
            return false;
        };
        let route = Route {
            owner,
            client,
            server,
            item,
        };
        self.posted_dde_requests.matching(kind, route, None).next().is_some()
            || self.window_operations.iter().any(|frame| matches!(
                frame.continuation(),
                Some(WindowReturn::MessageCall(Call::DdeScalarPost {kind: other, owner: task, client: from, server: to, item: pending, ..}))
                if (*other, *task, *from, *to, *pending) == (kind, owner, client, server, item)
            ))
    }

    pub(in crate::win16_runtime) fn posted_dde_request_route_pending(
        &self,
        client: Win16HostWindow,
        server: Win16HostWindow,
        item: u16,
    ) -> bool {
        self.posted_scalar_route_pending(Post::Request, client, server, item)
    }

    pub(in crate::win16_runtime) fn posted_dde_unadvise_route_pending(
        &self,
        client: Win16HostWindow,
        server: Win16HostWindow,
        item: u16,
    ) -> bool {
        self.posted_scalar_route_pending(Post::Unadvise, client, server, item)
    }

    fn posted_scalar_matches(
        &self,
        kind: Post,
        client: Win16HostWindow,
        server: Win16HostWindow,
        item: u16,
        format: Option<u16>,
        id: Transfer,
    ) -> bool {
        let Some(owner) = self.tasks.current() else {
            return false;
        };
        let route = Route {
            owner,
            client,
            server,
            item,
        };
        let mut matches = self.posted_dde_requests.matching(kind, route, format);
        matches.next() == Some(id) && matches.next().is_none()
    }

    pub(in crate::win16_runtime) fn posted_dde_request_matches(
        &self,
        client: Win16HostWindow,
        server: Win16HostWindow,
        item: u16,
        id: Transfer,
    ) -> bool {
        self.posted_scalar_matches(Post::Request, client, server, item, None, id)
    }

    pub(in crate::win16_runtime) fn posted_dde_unadvise_matches(
        &self,
        client: Win16HostWindow,
        server: Win16HostWindow,
        item: u16,
        id: Transfer,
    ) -> bool {
        self.posted_scalar_matches(Post::Unadvise, client, server, item, None, id)
    }

    pub(in crate::win16_runtime) fn posted_dde_request_data_matches(
        &self,
        client: Win16HostWindow,
        server: Win16HostWindow,
        item: u16,
        format: u16,
        id: Transfer,
    ) -> bool {
        self.posted_scalar_matches(Post::Request, client, server, item, Some(format), id)
    }

    pub(in crate::win16_runtime) fn reject_posted_dde_request(
        &mut self,
        client: Win16HostWindow,
        server: Win16HostWindow,
        item: u16,
        id: Transfer,
    ) -> bool {
        self.posted_dde_request_matches(client, server, item, id)
            && self.posted_dde_requests.pending.remove(&id).is_some()
    }

    pub(in crate::win16_runtime) fn settle_posted_dde_unadvise(
        &mut self,
        client: Win16HostWindow,
        server: Win16HostWindow,
        item: u16,
        id: Transfer,
    ) -> bool {
        self.posted_dde_unadvise_matches(client, server, item, id)
            && self.posted_dde_requests.pending.remove(&id).is_some()
    }

    pub(in crate::win16_runtime) fn settle_posted_dde_request_data(
        &mut self,
        client: Win16HostWindow,
        server: Win16HostWindow,
        item: u16,
        format: u16,
        id: Transfer,
    ) -> bool {
        self.posted_dde_request_data_matches(client, server, item, format, id)
            && self.posted_dde_requests.pending.remove(&id).is_some()
    }
}
