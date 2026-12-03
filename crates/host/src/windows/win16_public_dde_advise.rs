//! Shared ownership and queue routing for public USER ADVISE, DATA and POKE transfers.

use std::{cell::RefCell, rc::Rc};

use super::super::win16_classic_dde_wire as wire;
use super::win16_public_dde::{capture_peer, live_window, owned_window, public_receiver};
use super::win16_public_dde_links::{Item, Proposal, Subscriptions};
use super::win16_window_worker::WorkerState;
use runtime::{
    DiagnosticKind, RuntimeError, WM_DDE_ADVISE, Win16ClassicDdeTransferId as Id, Win16HostPoint,
    Win16HostQueuedDdeAdvise, Win16HostQueuedDdeData, Win16HostQueuedDelivery,
    Win16HostQueuedMessage, Win16HostWindow as Window, Win16MessageParam, Win16MessageSource,
};
use runtime::{WM_DDE_DATA, WM_DDE_POKE, Win16HostQueuedDdePoke};
use win16_abi::dde_abi::{DdeAdvise16, DdeData16, DdePoke16};
use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL, HWND, LPARAM};
use windows_sys::Win32::System::DataExchange::FreeDDElParam;
use windows_sys::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PostMessageW};

type Worker = Rc<RefCell<WorkerState>>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Family {
    Advise,
    Data,
    Poke,
}

#[derive(Clone, Copy)]
struct Ownership {
    acknowledge: bool,
    release: bool,
}

impl Family {
    fn message(self) -> u16 {
        match self {
            Self::Advise => WM_DDE_ADVISE,
            Self::Data => WM_DDE_DATA,
            Self::Poke => WM_DDE_POKE,
        }
    }

    fn ledger(self, worker: &mut WorkerState) -> &mut AdviseState {
        match self {
            Self::Advise => &mut worker.public_dde_advise,
            Self::Data => &mut worker.public_dde_data,
            Self::Poke => &mut worker.public_dde_poke,
        }
    }

    // POKE permits a same-name replacement atom in its ACK. The other two
    // payload families retain their existing exact-WORD matching contract.
    fn capture_item(self, item: u16) -> Option<Option<Item>> {
        if self == Self::Poke {
            Item::capture(item).map(Some)
        } else {
            valid_item(item).then_some(None)
        }
    }

    fn ownership(self, bytes: Option<&[u8]>) -> Option<Ownership> {
        match (self, bytes) {
            (Self::Advise, Some(bytes)) => DdeAdvise16::decode_prefix(bytes).map(|_| Ownership {
                acknowledge: true,
                release: true,
            }),
            (Self::Poke, Some(bytes)) => DdePoke16::decode_inline(bytes).map(|header| Ownership {
                acknowledge: true,
                release: header.release(),
            }),
            (Self::Advise | Self::Poke, None) => None,
            (Self::Data, None) => Some(Ownership {
                acknowledge: false,
                release: false,
            }),
            (Self::Data, Some(bytes)) => DdeData16::decode_inline(bytes).map(|header| Ownership {
                acknowledge: header.acknowledge_requested(),
                release: header.release_after_receive(),
            }),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Route {
    sender: Window,
    receiver: Window,
    item: u16,
}

impl Route {
    fn matches_reply(
        &self,
        sender: Window,
        receiver: Window,
        item: u16,
        name: Option<&Item>,
    ) -> bool {
        self.sender == sender
            && self.receiver == receiver
            && name.map_or_else(|| self.item == item, |name| name.matches(item))
    }
}

struct Outgoing {
    // A POKE server may return a newly created atom with the original spelling.
    poke_item: Option<Item>,
    proposal: Option<Proposal>,
    id: Id,
    route: Route,
    options: HGLOBAL,
    receiver_releases: bool,
    observed_ack: Option<bool>,
    release_pending: bool,
}

struct Incoming {
    poke_item: Option<Item>,
    request: Option<runtime::Win16DdeRequestMatch>,
    proposal: Option<Proposal>,
    id: Id,
    route: Route,
    native: MSG,
    family: Family,
    ownership: Ownership,
    options: HGLOBAL,
    bytes: Vec<u8>,
    removed: bool,
    answered: Option<bool>,
    release_pending: bool,
}

impl Incoming {
    fn matches(&self, server: Window, native: &MSG) -> bool {
        !self.removed
            && self.route.receiver == server
            && self.native.hwnd == native.hwnd
            && self.native.wParam == native.wParam
            && self.native.lParam == native.lParam
            && self.native.time == native.time
            && self.native.pt.x == native.pt.x
            && self.native.pt.y == native.pt.y
    }

    fn release_envelope(&mut self, pending: &mut Vec<(u16, LPARAM)>) {
        if self.removed {
            // REMOVE transferred the exact envelope to this worker. Clearing the flag
            // hands its sole release responsibility to the retry list on failure.
            self.removed = false;
            release_or_defer(pending, self.family.message(), self.native.lParam);
        }
    }

    fn delivery(&self) -> Win16HostQueuedDelivery {
        let message = Win16HostQueuedMessage {
            source: Win16MessageSource::NativeQueue,
            window: Some(self.route.receiver),
            message: self.family.message(),
            w_param: 0,
            l_param: match self.family {
                Family::Advise => Win16MessageParam::DdeAdvise {
                    peer: self.route.sender,
                    item: self.route.item,
                    receipt: self.id,
                },
                Family::Poke => Win16MessageParam::DdePoke {
                    peer: self.route.sender,
                    item: self.route.item,
                    receipt: self.id,
                },
                Family::Data => Win16MessageParam::DdeData {
                    peer: self.route.sender,
                    item: self.route.item,
                    receipt: self.id,
                },
            },
            time: self.native.time,
            point: Win16HostPoint {
                x: self.native.pt.x,
                y: self.native.pt.y,
            },
        };
        if self.family == Family::Poke {
            return Win16HostQueuedDelivery::dde_poke(
                message,
                Win16HostQueuedDdePoke {
                    receipt: self.id,
                    bytes: self.bytes.clone(),
                    native_removed: self.removed,
                },
            );
        }
        if self.family == Family::Data {
            return Win16HostQueuedDelivery::dde_data(
                message,
                Win16HostQueuedDdeData {
                    request: self.request,
                    receipt: self.id,
                    bytes: (!self.options.is_null()).then(|| self.bytes.clone()),
                    native_removed: self.removed,
                    acknowledge_notification: self.options.is_null() && self.ownership.acknowledge,
                },
            );
        }
        Win16HostQueuedDelivery::dde_advise(
            message,
            Win16HostQueuedDdeAdvise {
                receipt: self.id,
                options: self.bytes.clone(),
                native_removed: self.removed,
            },
        )
    }
}

#[derive(Default)]
pub(super) struct AdviseState {
    pub(super) links: Subscriptions,
    counter: u64,
    outgoing: Vec<Outgoing>,
    incoming: Vec<Incoming>,
    discarded_options: Vec<HGLOBAL>,
    pending_parameters: Vec<(u16, LPARAM)>,
}

impl AdviseState {
    fn next_id(&mut self) -> Result<Id, RuntimeError> {
        self.counter = self.counter.checked_add(1).ok_or_else(|| {
            RuntimeError::new(
                DiagnosticKind::ResourceExhausted,
                "public DDE transfer identities exhausted",
            )
        })?;
        Ok(Id(self.counter))
    }

    pub(super) fn outgoing_id(&self, client: Window, server: Window, item: u16) -> Option<Id> {
        let mut matches = self.outgoing_for_ack(client, server, item);
        let first = matches.next()?.id;
        matches.next().is_none().then_some(first)
    }

    fn outgoing_for_ack(
        &self,
        sender: Window,
        receiver: Window,
        item: u16,
    ) -> impl Iterator<Item = &Outgoing> {
        self.outgoing.iter().filter(move |r| {
            !r.release_pending
                && r.route
                    .matches_reply(sender, receiver, item, r.poke_item.as_ref())
        })
    }

    pub(super) fn has_outgoing(&self, sender: Window, receiver: Window, item: u16) -> bool {
        self.outgoing_for_ack(sender, receiver, item)
            .next()
            .is_some()
    }

    pub(super) fn outgoing_item(&self, sender: Window, id: Id) -> Option<u16> {
        self.outgoing
            .iter()
            .find(|r| r.route.sender == sender && r.id == id && !r.release_pending)
            .map(|r| r.route.item)
    }

    pub(super) fn incoming_original_item(&self, receiver: Window, id: Id) -> Option<u16> {
        self.incoming
            .iter()
            .find(|r| {
                r.route.receiver == receiver
                    && r.id == id
                    && r.answered.is_none()
                    && !r.release_pending
            })
            .map(|r| r.route.item)
    }

    pub(super) fn observe_outgoing(
        &mut self,
        client: Window,
        server: Window,
        item: u16,
        id: Id,
        positive: bool,
    ) -> bool {
        let Some(request) = self.outgoing.iter_mut().find(|r| {
            !r.release_pending
                && r.id == id
                && r.route
                    .matches_reply(client, server, item, r.poke_item.as_ref())
        }) else {
            return false;
        };
        if request
            .observed_ack
            .is_some_and(|previous| previous != positive)
        {
            return false;
        }
        if let Some(proposal) = request.proposal.take()
            && positive
        {
            self.links.confirm(proposal);
        }
        request.observed_ack = Some(positive);
        true
    }

    fn incoming_for_ack(
        &self,
        receiver: Window,
        sender: Window,
        item: u16,
    ) -> impl Iterator<Item = &Incoming> {
        self.incoming.iter().filter(move |entry| {
            entry.ownership.acknowledge
                && entry
                    .route
                    .matches_reply(sender, receiver, item, entry.poke_item.as_ref())
                && entry.answered.is_none()
                && !entry.release_pending
        })
    }

    pub(super) fn has_incoming(&self, receiver: Window, sender: Window, item: u16) -> bool {
        self.incoming_for_ack(receiver, sender, item)
            .next()
            .is_some()
    }

    pub(super) fn incoming_id(&self, receiver: Window, sender: Window, item: u16) -> Option<Id> {
        let mut matches = self.incoming_for_ack(receiver, sender, item);
        let first = matches.next()?.id;
        matches.next().is_none().then_some(first)
    }

    pub(super) fn settle_outgoing(
        &mut self,
        client: Window,
        server: Window,
        item: u16,
        id: Id,
        positive: bool,
    ) -> Result<(), RuntimeError> {
        let route = Route {
            sender: client,
            receiver: server,
            item,
        };
        let index = self
            .outgoing
            .iter()
            .position(|r| !r.release_pending && r.id == id && r.route == route)
            .ok_or_else(missing_receipt)?;
        if self.outgoing[index]
            .observed_ack
            .is_some_and(|previous| previous != positive)
        {
            return Err(missing_receipt());
        }
        if let Some(proposal) = self.outgoing[index].proposal.take()
            && positive
        {
            self.links.confirm(proposal);
        }
        if !positive || !self.outgoing[index].receiver_releases {
            self.outgoing[index].release_pending = true;
            if release_options(self.outgoing[index].options).is_err() {
                // The ACK has already been removed; retain only its cleanup debt.
                return Ok(());
            }
        }
        self.outgoing.swap_remove(index);
        Ok(())
    }

    pub(super) fn settle_incoming(
        &mut self,
        server: Window,
        client: Window,
        item: u16,
        id: Id,
        positive: bool,
    ) -> Result<(), RuntimeError> {
        let route = Route {
            sender: client,
            receiver: server,
            item,
        };
        let index = self
            .incoming
            .iter()
            .position(|r| {
                r.ownership.acknowledge
                    && r.answered.is_none()
                    && !r.release_pending
                    && r.id == id
                    && r.route == route
            })
            .ok_or_else(missing_receipt)?;
        if let Some(proposal) = self.incoming[index].proposal.take()
            && positive
        {
            self.links.confirm(proposal);
        }
        self.incoming[index].answered = Some(positive);
        if !self.incoming[index].removed {
            // A guest may answer a PM_NOREMOVE preview. Until USER removes it, keep
            // its original envelope and stable snapshot for subsequent queue reads.
            return Ok(());
        }
        self.finish_incoming(index, positive)
    }

    fn finish_incoming(&mut self, index: usize, positive: bool) -> Result<(), RuntimeError> {
        if positive && self.incoming[index].ownership.release {
            self.incoming[index].release_pending = true;
            if release_options(self.incoming[index].options).is_err() {
                // The positive ACK is already queued. Never permit it to be posted again.
                return Ok(());
            }
        }
        self.incoming
            .swap_remove(index)
            .release_envelope(&mut self.pending_parameters);
        Ok(())
    }

    pub(super) fn reserve_packed_rollback(&mut self) -> Result<(), RuntimeError> {
        self.retry_releases();
        self.pending_parameters.try_reserve(1).map_err(|error| {
            RuntimeError::with_source(
                DiagnosticKind::ResourceExhausted,
                "reserve public DDE envelope rollback",
                error,
            )
        })
    }

    pub(super) fn rollback_packed(&mut self, message: u16, packed: &mut wire::PackedDdeLParam) {
        let value = packed.value();
        // Transfer the failed post's guard ownership to this worker. Its Drop must not
        // make another unconditional FreeDDElParam attempt after the worker takes over.
        packed.transfer_to_receiver();
        self.release_removed_parameter(message, value);
    }

    pub(super) fn release_removed_parameter(&mut self, message: u16, value: LPARAM) {
        release_or_defer(&mut self.pending_parameters, message, value);
    }

    pub(super) fn release_discarded(&mut self, options: HGLOBAL) {
        if release_options(options).is_err() {
            self.discarded_options.push(options);
        }
    }

    fn retry_releases(&mut self) {
        self.pending_parameters
            .retain(|&(message, value)| !release_parameter(message, value));
        self.discarded_options
            .retain(|block| release_options(*block).is_err());
        self.outgoing
            .retain(|r| !r.release_pending || release_options(r.options).is_err());
        self.incoming.retain_mut(|r| {
            if !r.release_pending || release_options(r.options).is_err() {
                return true;
            }
            r.release_envelope(&mut self.pending_parameters);
            false
        });
    }

    pub(super) fn discard_preview(&mut self, native: &MSG) -> bool {
        let Some(index) = self
            .incoming
            .iter()
            .position(|r| r.matches(r.route.receiver, native))
        else {
            return false;
        };
        self.incoming[index].removed = true;
        // If a peek was already answered negatively, the client owns the options.
        // Any other discarded allocation belongs to this receiving window.
        let release = self.incoming[index].answered != Some(false);
        self.incoming[index].answered = Some(release);
        let _ = self.finish_incoming(index, release);
        true
    }

    pub(super) fn retire_window(&mut self, window: Window) {
        self.links.retire_window(window);
        // A successful outbound Post has entered the DDE protocol: a server may have
        // freed the options before its reply reached this process. No unconditional
        // client-side GlobalFree is valid during teardown without a negative ACK.
        self.outgoing.retain_mut(|r| {
            if r.route.sender == window
                && (r.observed_ack == Some(false)
                    || !r.receiver_releases && r.observed_ack.is_some())
            {
                r.release_pending = true;
            }
            r.release_pending
                || (r.route.sender != window
                    && (r.route.receiver != window || r.observed_ack.is_some()))
        });
        self.incoming.retain_mut(|r| {
            if r.route.receiver != window || r.release_pending {
                return true;
            }
            if r.ownership.release
                && ((r.removed && r.answered.is_none()) || r.answered == Some(true))
            {
                // This receiver has taken the allocation and never posted a negative ACK.
                // Closing the receiver discards the transfer instead of returning it to the client.
                r.release_pending = true;
                return true;
            }
            r.release_envelope(&mut self.pending_parameters);
            false
        });
        self.retry_releases();
    }
}

impl Drop for AdviseState {
    fn drop(&mut self) {
        for request in &mut self.outgoing {
            if request.observed_ack == Some(false)
                || (!request.receiver_releases && request.observed_ack.is_some())
            {
                request.release_pending = true;
            }
        }
        for request in &mut self.incoming {
            if request.ownership.release
                && ((request.removed && request.answered.is_none())
                    || request.answered == Some(true))
            {
                request.release_pending = true;
            }
            request.release_envelope(&mut self.pending_parameters);
        }
        self.retry_releases();
    }
}

fn missing_receipt() -> RuntimeError {
    RuntimeError::new(
        DiagnosticKind::InvalidInput,
        "no matching public DDE subscription receipt",
    )
}

fn release_or_defer(pending: &mut Vec<(u16, LPARAM)>, message: u16, value: LPARAM) {
    if !release_parameter(message, value) {
        pending.push((message, value));
    }
}

fn release_parameter(message: u16, value: LPARAM) -> bool {
    #[cfg(all(test, windows))]
    if rollback_tests::fail_parameter(message, value) {
        return false;
    }
    // SAFETY: This worker owns this exact envelope after a failed post or queue removal.
    unsafe { FreeDDElParam(u32::from(message), value) != 0 }
}

fn release_options(block: HGLOBAL) -> Result<(), RuntimeError> {
    if block.is_null() {
        return Ok(());
    }
    #[cfg(all(test, windows))]
    if rollback_tests::fail_options(block) {
        return Err(RuntimeError::new(
            DiagnosticKind::HostFailure,
            "injected GlobalFree failure",
        ));
    }
    // SAFETY: The checked receipt and ACK polarity select the sole release owner.
    if unsafe { GlobalFree(block) }.is_null() {
        Ok(())
    } else {
        Err(RuntimeError::new(
            DiagnosticKind::HostFailure,
            "GlobalFree of public DDE options failed",
        ))
    }
}

pub(super) fn post(
    state: &Worker,
    server: Window,
    client: Window,
    item: u16,
    bytes: &[u8],
) -> Result<Option<Id>, RuntimeError> {
    post_payload(state, server, client, item, Some(bytes), Family::Advise)
        .map(|r| r.map(|(id, _)| id))
}

pub(super) fn post_payload(
    state: &Worker,
    receiver: Window,
    sender: Window,
    item: u16,
    bytes: Option<&[u8]>,
    family: Family,
) -> Result<Option<(Id, bool)>, RuntimeError> {
    let Some(to) = live_window(state, receiver) else {
        return Ok(None);
    };
    let Some(from) = owned_window(state, sender) else {
        return Ok(None);
    };
    let Some(mut ownership) = family.ownership(bytes) else {
        return Ok(None);
    };
    if state
        .borrow()
        .classic_dde_endpoints_by_native
        .contains_key(&(to as usize))
    {
        return Ok(None);
    }
    // With no acknowledgement and fRelease clear, the native sender still owns
    // a shadow HGLOBAL but has no notification that the receiver finished reading it.
    if bytes.is_some() && !ownership.acknowledge && !ownership.release {
        return Ok(None);
    }
    let route = Route {
        sender,
        receiver,
        item,
    };
    let Some(poke_item) = family.capture_item(item) else {
        return Ok(None);
    };
    let (id, proposal) = {
        let mut worker = state.borrow_mut();
        if family == Family::Data && bytes.is_none() {
            // A NULL hData carries no flags. Only an established warm subscription
            // with a definite acknowledgement policy authorizes a positive/negative reply.
            ownership.acknowledge = worker
                .public_dde_advise
                .links
                .warm_ack(sender, receiver, item)
                == Some(true);
        }
        if ownership.acknowledge
            && (worker.public_dde_poke.has_outgoing(sender, receiver, item)
                || worker
                    .public_dde_unadvises
                    .has_outgoing(sender, receiver, item)
                || worker
                    .public_dde_requests
                    .has_outgoing(sender, receiver, item)
                || worker
                    .public_dde_advise
                    .outgoing_id(sender, receiver, item)
                    .is_some()
                || worker
                    .public_dde_data
                    .outgoing_id(sender, receiver, item)
                    .is_some())
        {
            return Ok(None);
        }
        let ledger = family.ledger(&mut worker);
        ledger.reserve_packed_rollback()?;
        if ownership.acknowledge {
            ledger.outgoing.try_reserve(1).map_err(|e| {
                RuntimeError::with_source(
                    DiagnosticKind::ResourceExhausted,
                    "reserve outgoing public DDE transfer",
                    e,
                )
            })?;
        }
        if bytes.is_some() {
            ledger.discarded_options.try_reserve(1).map_err(|e| {
                RuntimeError::with_source(
                    DiagnosticKind::ResourceExhausted,
                    "reserve public DDE global rollback",
                    e,
                )
            })?;
        }
        let proposal = if family == Family::Advise {
            bytes.and_then(|b| ledger.links.capture(sender, receiver, item, b))
        } else {
            None
        };
        (ledger.next_id()?, proposal)
    };
    let mut block = bytes
        .map(wire::NativeGlobalBlockLease::copy_from)
        .transpose()?;
    let raw = block.as_ref().map_or(0, |block| block.handle() as usize);
    let message = family.message();
    let mut packed = match wire::PackedDdeLParam::new(message, raw, usize::from(item)) {
        Ok(packed) => packed,
        Err(error) => {
            if let Some(block) = &mut block {
                family
                    .ledger(&mut state.borrow_mut())
                    .release_discarded(block.transfer_to_ledger());
            }
            return Err(error);
        }
    };
    // SAFETY: The two HWNDs and native protocol envelope are live for this post.
    if unsafe { PostMessageW(to, u32::from(message), from as usize, packed.value()) } == 0 {
        let mut worker = state.borrow_mut();
        let ledger = family.ledger(&mut worker);
        ledger.rollback_packed(message, &mut packed);
        if let Some(block) = &mut block {
            ledger.release_discarded(block.transfer_to_ledger());
        }
        return Ok(None);
    }
    packed.transfer_to_receiver();
    if ownership.acknowledge {
        let handle = block
            .as_mut()
            .map_or(std::ptr::null_mut(), |b| b.transfer_to_ledger());
        family
            .ledger(&mut state.borrow_mut())
            .outgoing
            .push(Outgoing {
                poke_item,
                id,
                route,
                proposal,
                options: handle,
                receiver_releases: ownership.release,
                observed_ack: None,
                release_pending: false,
            });
    } else if let Some(mut block) = block {
        block.transfer_to_receiver();
    }
    Ok(Some((
        id,
        family == Family::Data && bytes.is_none() && ownership.acknowledge,
    )))
}

pub(super) fn inline_poke_header(block: HGLOBAL) -> Option<DdePoke16> {
    DdePoke16::decode_prefix(&wire::snapshot_global_prefix(block, DdePoke16::SIZE).ok()?)
        .filter(|header| DdePoke16::supports_inline_format(header.format))
}

fn valid_item(item: u16) -> bool {
    if item == 0 {
        return false;
    }
    if item < 0xc000 {
        return true;
    }
    let mut name = [0u16; 256];
    // SAFETY: GlobalGetAtomNameW only reads the transferred string atom and fills this buffer.
    unsafe {
        windows_sys::Win32::System::DataExchange::GlobalGetAtomNameW(
            item,
            name.as_mut_ptr(),
            name.len() as i32,
        ) != 0
    }
}

pub(super) fn queued(
    state: &Worker,
    native: &MSG,
    removed: bool,
) -> Result<Option<Win16HostQueuedDelivery>, RuntimeError> {
    let family = match native.message {
        value if value == u32::from(WM_DDE_ADVISE) => Family::Advise,
        value if value == u32::from(WM_DDE_DATA) => Family::Data,
        value if value == u32::from(WM_DDE_POKE) => Family::Poke,
        _ => return Ok(None),
    };
    if native.wParam == 0 || native.lParam == 0 {
        return Ok(None);
    }
    let Some(receiver) = public_receiver(state, native) else {
        return Ok(None);
    };
    let guest_dispatch = family == Family::Data
        && super::win16_public_dde_data::has_guest_receiver(state, receiver, native.hwnd);
    {
        let mut worker = state.borrow_mut();
        let ledger = family.ledger(&mut worker);
        ledger.retry_releases();
        if let Some(index) = ledger
            .incoming
            .iter()
            .position(|r| r.matches(receiver, native))
        {
            return Ok(Some(ledger.read_incoming(
                index,
                removed,
                guest_dispatch,
            )?));
        }
    }
    let Some(sender) = capture_peer(state, native.wParam as HWND)? else {
        return Ok(None);
    };
    let Ok((raw, atom)) = wire::unpack_without_free(family.message(), native.lParam) else {
        return Ok(None);
    };
    let Ok(item) = u16::try_from(atom) else {
        return Ok(None);
    };
    let Some(poke_item) = family.capture_item(item) else {
        return Ok(None);
    };
    let options = raw as HGLOBAL;
    let bytes = if options.is_null() {
        None
    } else {
        if family == Family::Data && !super::win16_public_dde_data::has_inline_header(options) {
            return Ok(None);
        }
        if family == Family::Poke && inline_poke_header(options).is_none() {
            return Ok(None);
        }
        match wire::snapshot_global_block(options) {
            Ok(bytes) => Some(bytes),
            Err(_) => return Ok(None),
        }
    };
    let Some(mut ownership) = family.ownership(bytes.as_deref()) else {
        return Ok(None);
    };
    let mut worker = state.borrow_mut();
    if family == Family::Data && bytes.is_none() {
        ownership.acknowledge = worker
            .public_dde_advise
            .links
            .warm_ack(sender, receiver, item)
            == Some(true);
    }
    let ledger = family.ledger(&mut worker);
    let proposal = if family == Family::Advise {
        bytes
            .as_deref()
            .and_then(|b| ledger.links.capture(sender, receiver, item, b))
    } else {
        None
    };
    ledger.incoming.try_reserve(1).map_err(|e| {
        RuntimeError::with_source(
            DiagnosticKind::ResourceExhausted,
            "reserve incoming public DDE transfer",
            e,
        )
    })?;
    let id = ledger.next_id()?;
    let request = if family == Family::Data {
        bytes
            .as_deref()
            .and_then(DdeData16::decode_inline)
            .and_then(|header| {
                worker
                    .public_dde_requests
                    .receive_response(receiver, sender, item, header)
            })
    } else {
        None
    };
    let ledger = family.ledger(&mut worker);
    let index = ledger.incoming.len();
    ledger.incoming.push(Incoming {
        poke_item,
        request,
        id,
        proposal,
        route: Route {
            sender,
            receiver,
            item,
        },
        native: *native,
        family,
        ownership,
        options,
        bytes: bytes.unwrap_or_default(),
        removed: false,
        answered: None,
        release_pending: false,
    });
    Ok(Some(ledger.read_incoming(
        index,
        removed,
        guest_dispatch,
    )?))
}

impl AdviseState {
    fn read_incoming(
        &mut self,
        index: usize,
        removed: bool,
        guest_dispatch: bool,
    ) -> Result<Win16HostQueuedDelivery, RuntimeError> {
        let request = &mut self.incoming[index];
        request.removed = removed;
        let delivery = request.delivery();
        if removed {
            let finished = request
                .answered
                .or_else(|| (!request.ownership.acknowledge && guest_dispatch).then_some(true));
            if let Some(accepted) = finished {
                self.finish_incoming(index, accepted)?;
            }
        }
        Ok(delivery)
    }
}

pub(super) fn dispatch_original(state: &Worker, message: Win16HostQueuedMessage) -> Option<i32> {
    let server = message.window?;
    let (family, client, item, receipt) = match message.l_param {
        Win16MessageParam::DdePoke {
            peer,
            item,
            receipt,
        } => (Family::Poke, peer, item, receipt),
        Win16MessageParam::DdeAdvise {
            peer,
            item,
            receipt,
        } => (Family::Advise, peer, item, receipt),
        Win16MessageParam::DdeData {
            peer,
            item,
            receipt,
        } => (Family::Data, peer, item, receipt),
        _ => return None,
    };
    let to = owned_window(state, server)?;
    if super::win16_public_dde_data::has_guest_receiver(state, server, to) {
        return None;
    }
    let from = live_window(state, client)?;
    if message.message != family.message()
        || message.w_param != 0
        || message.source != Win16MessageSource::GuestMessage
    {
        return None;
    }
    let route = Route {
        sender: client,
        receiver: server,
        item,
    };
    let native = {
        let mut worker = state.borrow_mut();
        let incoming = &mut family.ledger(&mut worker).incoming;
        let Some(index) = incoming.iter().position(|r| {
            r.removed
                && r.answered.is_none()
                && !r.release_pending
                && r.id == receipt
                && r.route == route
                && r.native.hwnd == to
                && r.native.wParam == from as usize
                && r.native.time == message.time
                && i32::from(r.native.pt.x as i16) == message.point.x
                && i32::from(r.native.pt.y as i16) == message.point.y
        }) else {
            return None;
        };
        // The recipient inherits the original packed LPARAM when dispatched.
        incoming.swap_remove(index).native
    };
    // SAFETY: This is the exact removed native MSG. The registered receiver now owns its envelope.
    Some(unsafe { DispatchMessageW(&native) } as i32)
}

#[cfg(test)]
pub(super) fn dispatch(state: &Worker, message: Win16HostQueuedMessage) -> isize {
    dispatch_original(state, message).unwrap_or(0) as isize
}

#[cfg(all(test, windows))]
#[path = "win16_public_dde_advise_rollback_tests.rs"]
mod rollback_tests;
