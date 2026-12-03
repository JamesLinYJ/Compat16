//! Outgoing public WM_DDE_REQUEST carries two WORDs and no transferable HGLOBAL.
//! A reply is either a negative ACK or DATA marked fResponse in the requested
//! format. The receipt carries the original item independently of reply wParam/lParam.
use super::{Kind, RuntimeError, Win16HostWindow, Win16MessageCall, Win16State};
use crate::Win16ClassicDdeTransferId as Transfer;
use crate::win16_host_message_calls::Win16MessageCallContinuation;
use guest_core::OwnerId;
use std::collections::{BTreeMap, btree_map::Entry};
use win16_abi::dde_abi::DdeRequest16;

#[derive(Clone, Copy, Eq, PartialEq)]
struct Route {
    owner: OwnerId,
    client: Win16HostWindow,
    server: Win16HostWindow,
    item: u16,
}

#[derive(Default)]
pub(in crate::win16_runtime) struct PostedDdeRequests {
    pending: BTreeMap<Transfer, (Route, u16)>,
}

impl PostedDdeRequests {
    fn matching(&self, route: Route, format: Option<u16>) -> impl Iterator<Item = Transfer> + '_ {
        self.pending.iter().filter_map(move |(id, (stored, cf))| {
            (*stored == route && format.is_none_or(|expected| expected == *cf)).then_some(*id)
        })
    }

    fn uniquely_matches(&self, route: Route, format: Option<u16>, id: Transfer) -> bool {
        let mut matches = self.matching(route, format);
        matches.next() == Some(id) && matches.next().is_none()
    }

    pub(in crate::win16_runtime) fn record(
        &mut self,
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
            && self.matching(route, Some(format)).next().is_none()
            && let Entry::Vacant(slot) = self.pending.entry(id)
        {
            slot.insert((route, format));
            return Ok(());
        }
        Err(RuntimeError::new(
            Kind::InternalInvariant,
            "WM_DDE_REQUEST returned a zero or outstanding transfer identity",
        ))
    }

    pub(in crate::win16_runtime) fn retire_client(&mut self, client: Win16HostWindow) {
        self.pending.retain(|_, (route, _)| route.client != client);
    }
}

impl Win16State {
    pub(in crate::win16_runtime) fn prepare_public_dde_request_post(
        &self,
        recipient: u16,
        sender: u16,
        l_param: u32,
    ) -> Option<(Win16MessageCall, Win16MessageCallContinuation)> {
        let DdeRequest16 { item, format } = DdeRequest16::from_lparam(l_param);
        let owner = self.tasks.current()?;
        let server = *self.window_handles.get(&recipient)?;
        let client = self.owned_dde_window(sender)?;
        if item == 0
            || format == 0
            || self
                .posted_dde_requests
                .matching(
                    Route {
                        owner,
                        client,
                        server,
                        item,
                    },
                    Some(format),
                )
                .next()
                .is_some()
            || self.posted_dde_advise_route_pending(client, server, item)
            || self.posted_dde_data_route_pending(client, server, item)
        {
            return None;
        }
        Some((
            Win16MessageCall::PostDdeRequest {
                window: server,
                sender: client,
                item,
                format,
            },
            Win16MessageCallContinuation::DdeRequestPost {
                owner,
                client,
                server,
                item,
                format,
            },
        ))
    }

    pub(in crate::win16_runtime) fn posted_dde_request_route_pending(
        &self,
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
        self.posted_dde_requests
            .matching(route, None)
            .next()
            .is_some()
    }

    pub(in crate::win16_runtime) fn posted_dde_request_matches(
        &self,
        client: Win16HostWindow,
        server: Win16HostWindow,
        item: u16,
        id: Transfer,
    ) -> bool {
        let Some(owner) = self.tasks.current() else {
            return false;
        };
        self.posted_dde_requests.uniquely_matches(
            Route {
                owner,
                client,
                server,
                item,
            },
            None,
            id,
        )
    }

    pub(in crate::win16_runtime) fn reject_posted_dde_request(
        &mut self,
        client: Win16HostWindow,
        server: Win16HostWindow,
        item: u16,
        id: Transfer,
    ) -> bool {
        if !self.posted_dde_request_matches(client, server, item, id) {
            return false;
        }
        self.posted_dde_requests.pending.remove(&id);
        true
    }

    pub(in crate::win16_runtime) fn posted_dde_request_data_matches(
        &self,
        client: Win16HostWindow,
        server: Win16HostWindow,
        item: u16,
        format: u16,
        id: Transfer,
    ) -> bool {
        let Some(owner) = self.tasks.current() else {
            return false;
        };
        self.posted_dde_requests.uniquely_matches(
            Route {
                owner,
                client,
                server,
                item,
            },
            Some(format),
            id,
        )
    }

    pub(in crate::win16_runtime) fn settle_posted_dde_request_data(
        &mut self,
        client: Win16HostWindow,
        server: Win16HostWindow,
        item: u16,
        format: u16,
        id: Transfer,
    ) -> bool {
        if !self.posted_dde_request_data_matches(client, server, item, format, id) {
            return false;
        }
        self.posted_dde_requests.pending.remove(&id);
        true
    }
}
