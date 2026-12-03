//! REQUEST and UNADVISE share the USER queue representation: two WORDs,
//! an optional transferred item atom, and no separately allocated LPARAM.
use super::super::win16_classic_dde_wire as wire;
use super::win16_public_dde::{capture_peer, live_window, owned_window, public_receiver};
use super::win16_public_dde_links::{Cancellation, Item};
use super::win16_window_worker::WorkerState;
use runtime::{
    DiagnosticKind, RuntimeError, WM_DDE_REQUEST, WM_DDE_UNADVISE, Win16ClassicDdeTransferId as Id,
    Win16DdeRequestMatch, Win16HostPoint, Win16HostQueuedMessage, Win16HostWindow as Window,
    Win16MessageParam, Win16MessageSource,
};
use std::{cell::RefCell, rc::Rc};
use win16_abi::dde_abi::{DdeData16, DdeItemFormat16};
use windows_sys::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PostMessageW};

type Worker = Rc<RefCell<WorkerState>>;

#[derive(Clone, Copy, PartialEq)]
enum Family {
    Request,
    Unadvise,
}
impl Family {
    fn number(self) -> u16 {
        match self {
            Self::Request => WM_DDE_REQUEST,
            Self::Unadvise => WM_DDE_UNADVISE,
        }
    }
    fn from_message(value: u32) -> Option<Self> {
        match value {
            v if v == u32::from(WM_DDE_REQUEST) => Some(Self::Request),
            v if v == u32::from(WM_DDE_UNADVISE) => Some(Self::Unadvise),
            _ => None,
        }
    }
    fn capture_item(self, format: u16, item: u16) -> Option<Option<Item>> {
        if self == Self::Unadvise && item == 0 {
            return Some(None);
        }
        if self == Self::Request && format == 0 {
            return None;
        }
        Item::capture(item).map(Some)
    }
    fn ledger(self, worker: &mut WorkerState) -> &mut RequestState {
        match self {
            Self::Request => &mut worker.public_dde_requests,
            Self::Unadvise => &mut worker.public_dde_unadvises,
        }
    }
}

struct Request {
    family: Family,
    cancellation: Option<Cancellation>,
    client: Window,
    server: Window,
    format: u16,
    original_item: u16,
    item: Option<Item>,
    id: Id,
}

impl Request {
    fn matches(&self, client: Window, server: Window, item: u16) -> bool {
        self.client == client
            && self.server == server
            && self
                .item
                .as_ref()
                .map_or(item == 0, |name| name.matches(item))
    }
    fn reply(&self) -> Win16DdeRequestMatch {
        Win16DdeRequestMatch {
            transfer: self.id,
            original_item: self.original_item,
        }
    }
}

struct Outgoing {
    request: Request,
    observed_ack: Option<bool>,
}
struct Incoming {
    request: Request,
    native: MSG,
    removed: bool,
    answered: bool,
}

impl Incoming {
    fn is_preview(&self, native: &MSG) -> bool {
        !self.removed
            && self.native.hwnd == native.hwnd
            && self.native.wParam == native.wParam
            && self.native.lParam == native.lParam
            && self.native.time == native.time
            && self.native.pt.x == native.pt.x
            && self.native.pt.y == native.pt.y
    }

    fn message(&self) -> Win16HostQueuedMessage {
        Win16HostQueuedMessage {
            source: Win16MessageSource::NativeQueue,
            window: Some(self.request.server),
            message: self.request.family.number(),
            w_param: 0,
            l_param: match self.request.family {
                Family::Request => Win16MessageParam::DdeRequest {
                    peer: self.request.client,
                    item: self.request.original_item,
                    format: self.request.format,
                    receipt: self.request.id,
                    native_removed: self.removed,
                },
                Family::Unadvise => Win16MessageParam::DdeUnadvise {
                    peer: self.request.client,
                    item: self.request.original_item,
                    format: self.request.format,
                    receipt: self.request.id,
                    native_removed: self.removed,
                },
            },
            time: self.native.time,
            point: Win16HostPoint {
                x: self.native.pt.x,
                y: self.native.pt.y,
            },
        }
    }
}

#[derive(Default)]
pub(super) struct RequestState {
    counter: u64,
    outgoing: Vec<Outgoing>,
    incoming: Vec<Incoming>,
}

fn unique<T>(mut found: impl Iterator<Item = T>) -> Option<T> {
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

fn invalid_receipt() -> RuntimeError {
    RuntimeError::new(
        DiagnosticKind::InvalidInput,
        "no matching public DDE request",
    )
}

fn reserve_error(error: std::collections::TryReserveError) -> RuntimeError {
    RuntimeError::with_source(
        DiagnosticKind::ResourceExhausted,
        "reserve public DDE request",
        error,
    )
}

impl RequestState {
    fn identity(&mut self) -> Result<Id, RuntimeError> {
        self.counter = self.counter.checked_add(1).ok_or_else(|| {
            RuntimeError::new(
                DiagnosticKind::ResourceExhausted,
                "public DDE request identities exhausted",
            )
        })?;
        Ok(Id(self.counter))
    }

    pub(super) fn has_outgoing(&self, client: Window, server: Window, item: u16) -> bool {
        self.outgoing
            .iter()
            .any(|r| r.request.matches(client, server, item))
    }
    pub(super) fn outgoing_id(&self, client: Window, server: Window, item: u16) -> Option<Id> {
        unique(
            self.outgoing
                .iter()
                .filter(|r| r.request.matches(client, server, item))
                .map(|r| r.request.id),
        )
    }
    pub(super) fn outgoing_item(&self, client: Window, id: Id) -> Option<u16> {
        self.outgoing
            .iter()
            .find(|r| r.request.client == client && r.request.id == id)
            .map(|r| r.request.original_item)
    }
    pub(super) fn has_incoming(&self, server: Window, client: Window, item: u16) -> bool {
        self.incoming
            .iter()
            .any(|r| !r.answered && r.request.matches(client, server, item))
    }
    pub(super) fn incoming_id(&self, server: Window, client: Window, item: u16) -> Option<Id> {
        unique(
            self.incoming
                .iter()
                .filter(|r| !r.answered && r.request.matches(client, server, item))
                .map(|r| r.request.id),
        )
    }
    pub(super) fn incoming_original_item(&self, server: Window, id: Id) -> Option<u16> {
        self.incoming
            .iter()
            .find(|r| !r.answered && r.request.server == server && r.request.id == id)
            .map(|r| r.request.original_item)
    }
    pub(super) fn observe_outgoing(
        &mut self,
        client: Window,
        server: Window,
        item: u16,
        id: Id,
        positive: bool,
    ) -> bool {
        if self.outgoing_id(client, server, item) != Some(id) {
            return false;
        }
        if let Some(r) = self.outgoing.iter_mut().find(|r| {
            r.request.id == id
                && r.observed_ack.is_none()
                && (!positive || r.request.family == Family::Unadvise)
        }) {
            r.observed_ack = Some(positive);
            return true;
        }
        false
    }
    pub(super) fn settle_outgoing(
        &mut self,
        client: Window,
        server: Window,
        item: u16,
        id: Id,
        positive: bool,
    ) -> Result<(), RuntimeError> {
        self.finish_outgoing(client, server, item, id, positive)
            .map(|_| ())
    }
    fn finish_outgoing(
        &mut self,
        client: Window,
        server: Window,
        item: u16,
        id: Id,
        positive: bool,
    ) -> Result<Option<Cancellation>, RuntimeError> {
        // The initial observation pins the native ACK even if its atom or peer
        // retires before the later REMOVE.
        let index = self
            .outgoing
            .iter()
            .position(|r| {
                r.request.client == client
                    && r.request.server == server
                    && r.request.id == id
                    && (!positive || r.request.family == Family::Unadvise)
                    && match r.observed_ack {
                        Some(old) => old == positive,
                        None => self.outgoing_id(client, server, item) == Some(id),
                    }
            })
            .ok_or_else(invalid_receipt)?;
        Ok(self.outgoing.swap_remove(index).request.cancellation)
    }
    fn answered(&mut self, index: usize) {
        if self.incoming[index].removed {
            self.incoming.swap_remove(index);
        } else {
            self.incoming[index].answered = true;
        }
    }
    pub(super) fn settle_incoming(
        &mut self,
        server: Window,
        client: Window,
        _item: u16,
        id: Id,
        positive: bool,
    ) -> Result<(), RuntimeError> {
        self.finish_incoming(server, client, id, positive)
            .map(|_| ())
    }
    fn finish_incoming(
        &mut self,
        server: Window,
        client: Window,
        id: Id,
        positive: bool,
    ) -> Result<Option<Cancellation>, RuntimeError> {
        // A successful native post can already have delivered the returned atom.
        // Only use the prevalidated receipt and both endpoints here.
        let index = self
            .incoming
            .iter()
            .position(|r| {
                !r.answered
                    && r.request.id == id
                    && r.request.client == client
                    && r.request.server == server
                    && (!positive || r.request.family == Family::Unadvise)
            })
            .ok_or_else(invalid_receipt)?;
        let cancellation = self.incoming[index].request.cancellation.take();
        self.answered(index);
        Ok(cancellation)
    }
    fn incoming_response(
        &self,
        client: Window,
        server: Window,
        item: u16,
        format: u16,
    ) -> Option<usize> {
        unique(
            self.incoming
                .iter()
                .enumerate()
                .filter(|(_, r)| {
                    !r.answered
                        && r.request.format == format
                        && r.request.matches(client, server, item)
                })
                .map(|(i, _)| i),
        )
    }
    pub(super) fn receive_response(
        &mut self,
        client: Window,
        server: Window,
        item: u16,
        header: DdeData16,
    ) -> Option<Win16DdeRequestMatch> {
        if !header.response() {
            return None;
        }
        let index = unique(
            self.outgoing
                .iter()
                .enumerate()
                .filter(|(_, r)| {
                    r.observed_ack.is_none()
                        && r.request.format == header.format
                        && r.request.matches(client, server, item)
                })
                .map(|(i, _)| i),
        )?;
        Some(self.outgoing.swap_remove(index).request.reply())
    }
    pub(super) fn retire_window(&mut self, window: Window) {
        self.outgoing.retain(|r| {
            r.request.client != window && (r.request.server != window || r.observed_ack.is_some())
        });
        self.incoming.retain_mut(|r| {
            if r.request.server == window {
                return false;
            }
            if r.request.client == window {
                r.answered = true;
                return !r.removed;
            }
            true
        });
    }
    pub(super) fn retire_pair(&mut self, first: Window, second: Window) {
        let pair = |r: &Request| {
            (r.client == first && r.server == second) || (r.client == second && r.server == first)
        };
        self.outgoing
            .retain(|r| !pair(&r.request) || r.observed_ack.is_some());
        self.incoming.retain_mut(|r| {
            if !pair(&r.request) {
                return true;
            }
            r.answered = true;
            !r.removed
        });
    }
    /// A preview may already have transferred its atom into a reply, or the app
    /// may have deleted that reference. Never delete a numeric atom twice.
    pub(super) fn discard_preview(&mut self, native: &MSG) -> bool {
        if let Some(i) = self.incoming.iter().position(|r| r.is_preview(native)) {
            self.incoming.swap_remove(i);
            return true;
        }
        false
    }
}

pub(super) fn observe_unadvise(
    worker: &mut WorkerState,
    client: Window,
    server: Window,
    item: u16,
    id: Id,
    positive: bool,
) -> bool {
    let ledger = &mut worker.public_dde_unadvises;
    if !ledger.observe_outgoing(client, server, item, id, positive) {
        return false;
    }
    if let Some(c) = ledger
        .outgoing
        .iter_mut()
        .find(|r| r.request.id == id)
        .and_then(|r| r.request.cancellation.take())
        && positive
    {
        worker.public_dde_advise.links.cancel(c);
    }
    true
}
pub(super) fn settle_unadvise_outgoing(
    worker: &mut WorkerState,
    client: Window,
    server: Window,
    item: u16,
    id: Id,
    positive: bool,
) -> Result<(), RuntimeError> {
    let c = worker
        .public_dde_unadvises
        .finish_outgoing(client, server, item, id, positive)?;
    if positive && let Some(c) = c {
        worker.public_dde_advise.links.cancel(c);
    }
    Ok(())
}
pub(super) fn settle_unadvise_incoming(
    worker: &mut WorkerState,
    server: Window,
    client: Window,
    _item: u16,
    id: Id,
    positive: bool,
) -> Result<(), RuntimeError> {
    let c = worker
        .public_dde_unadvises
        .finish_incoming(server, client, id, positive)?;
    if positive && let Some(c) = c {
        worker.public_dde_advise.links.cancel(c);
    }
    Ok(())
}

pub(super) fn post(
    state: &Worker,
    server: Window,
    client: Window,
    item: u16,
    format: u16,
) -> Result<Option<Id>, RuntimeError> {
    post_words(state, server, client, item, format, Family::Request)
}
pub(super) fn post_unadvise(
    state: &Worker,
    server: Window,
    client: Window,
    item: u16,
    format: u16,
) -> Result<Option<Id>, RuntimeError> {
    post_words(state, server, client, item, format, Family::Unadvise)
}
fn post_words(
    state: &Worker,
    server: Window,
    client: Window,
    item: u16,
    format: u16,
    family: Family,
) -> Result<Option<Id>, RuntimeError> {
    let Some(to) = live_window(state, server) else {
        return Ok(None);
    };
    let Some(from) = owned_window(state, client) else {
        return Ok(None);
    };
    let Some(name) = family.capture_item(format, item) else {
        return Ok(None);
    };
    let request = {
        let mut worker = state.borrow_mut();
        if worker
            .classic_dde_endpoints_by_native
            .contains_key(&(to as usize))
            || worker.public_dde_poke.has_outgoing(client, server, item)
            || worker
                .public_dde_advise
                .outgoing_id(client, server, item)
                .is_some()
            || worker
                .public_dde_data
                .outgoing_id(client, server, item)
                .is_some()
        {
            return Ok(None);
        }
        if worker
            .public_dde_unadvises
            .has_outgoing(client, server, item)
            || family == Family::Unadvise
                && worker
                    .public_dde_requests
                    .has_outgoing(client, server, item)
        {
            return Ok(None);
        }
        let cancellation = if family == Family::Unadvise {
            Some(
                worker
                    .public_dde_advise
                    .links
                    .capture_cancellation(
                        client,
                        server,
                        DdeItemFormat16 { item, format },
                        name.as_ref(),
                    )
                    .map_err(reserve_error)?,
            )
        } else {
            None
        };
        let ledger = family.ledger(&mut worker);
        if ledger
            .outgoing
            .iter()
            .any(|r| r.request.format == format && r.request.matches(client, server, item))
        {
            return Ok(None);
        }
        ledger.outgoing.try_reserve(1).map_err(reserve_error)?;
        Request {
            family,
            cancellation,
            client,
            server,
            format,
            original_item: item,
            item: name,
            id: ledger.identity()?,
        }
    };
    let id = request.id;
    let mut packed =
        wire::PackedDdeLParam::new(family.number(), usize::from(format), usize::from(item))?;
    // SAFETY: Both endpoints are verified and WM_DDE_REQUEST contains two WORDs.
    if unsafe { PostMessageW(to, family.number().into(), from as usize, packed.value()) } == 0 {
        return Ok(None);
    }
    packed.transfer_to_receiver();
    family
        .ledger(&mut state.borrow_mut())
        .outgoing
        .push(Outgoing {
            request,
            observed_ack: None,
        });
    Ok(Some(id))
}

pub(super) fn queued(
    state: &Worker,
    native: &MSG,
    removed: bool,
) -> Result<Option<Win16HostQueuedMessage>, RuntimeError> {
    let Some(family) = Family::from_message(native.message) else {
        return Ok(None);
    };
    if native.wParam == 0 {
        return Ok(None);
    }
    let Some(server) = public_receiver(state, native) else {
        return Ok(None);
    };
    {
        let mut worker = state.borrow_mut();
        let ledger = family.ledger(&mut worker);
        if let Some(i) = ledger
            .incoming
            .iter()
            .position(|r| r.request.server == server && r.is_preview(native))
        {
            ledger.incoming[i].removed = removed;
            let message = ledger.incoming[i].message();
            if removed && ledger.incoming[i].answered {
                ledger.incoming.swap_remove(i);
            }
            return Ok(Some(message));
        }
    }
    let Some(client) = capture_peer(state, native.wParam as _)? else {
        return Ok(None);
    };
    let Ok((format, item)) = wire::unpack_without_free(family.number(), native.lParam) else {
        return Ok(None);
    };
    let (Ok(format), Ok(item)) = (u16::try_from(format), u16::try_from(item)) else {
        return Ok(None);
    };
    let Some(name) = family.capture_item(format, item) else {
        return Ok(None);
    };
    let mut worker = state.borrow_mut();
    let cancellation = if family == Family::Unadvise {
        Some(
            worker
                .public_dde_advise
                .links
                .capture_cancellation(
                    client,
                    server,
                    DdeItemFormat16 { item, format },
                    name.as_ref(),
                )
                .map_err(reserve_error)?,
        )
    } else {
        None
    };
    let ledger = family.ledger(&mut worker);
    ledger.incoming.try_reserve(1).map_err(reserve_error)?;
    let request = Request {
        family,
        cancellation,
        client,
        server,
        format,
        original_item: item,
        item: name,
        id: ledger.identity()?,
    };
    let incoming = Incoming {
        request,
        native: *native,
        removed,
        answered: false,
    };
    let message = incoming.message();
    ledger.incoming.push(incoming);
    Ok(Some(message))
}

pub(super) fn post_response(
    state: &Worker,
    client: Window,
    server: Window,
    item: u16,
    bytes: &[u8],
    request: Win16DdeRequestMatch,
) -> Result<Option<Id>, RuntimeError> {
    let Some(header) = DdeData16::decode_inline(bytes).filter(|h| h.response()) else {
        return Ok(None);
    };
    {
        let worker = state.borrow();
        let ledger = &worker.public_dde_requests;
        let Some(i) = ledger.incoming_response(client, server, item, header.format) else {
            return Ok(None);
        };
        if ledger.incoming[i].request.reply() != request {
            return Ok(None);
        }
    }
    let posted = super::win16_public_dde_data::post(state, client, server, item, Some(bytes))?;
    if posted.is_some() {
        let mut worker = state.borrow_mut();
        let ledger = &mut worker.public_dde_requests;
        if let Some(i) = ledger
            .incoming
            .iter()
            .position(|r| r.request.id == request.transfer)
        {
            ledger.answered(i);
        }
    }
    Ok(posted.map(|(id, _)| id))
}

pub(super) fn dispatch_original(state: &Worker, message: Win16HostQueuedMessage) -> Option<i32> {
    let (family, client, item, format, receipt) = match message.l_param {
        Win16MessageParam::DdeRequest {
            peer,
            item,
            format,
            receipt,
            native_removed: true,
        } => (Family::Request, peer, item, format, receipt),
        Win16MessageParam::DdeUnadvise {
            peer,
            item,
            format,
            receipt,
            native_removed: true,
        } => (Family::Unadvise, peer, item, format, receipt),
        _ => return None,
    };
    let server = message.window?;
    let to = owned_window(state, server)?;
    if super::win16_public_dde_data::has_guest_receiver(state, server, to) {
        return None;
    }
    let from = live_window(state, client)?;
    if message.source != Win16MessageSource::GuestMessage
        || message.message != family.number()
        || message.w_param != 0
    {
        return None;
    }
    let native = {
        let mut worker = state.borrow_mut();
        let ledger = family.ledger(&mut worker);
        let incoming = &mut ledger.incoming;
        let Some(i) = incoming.iter().position(|r| {
            r.removed
                && !r.answered
                && r.request.id == receipt
                && r.request.original_item == item
                && r.request.server == server
                && r.request.client == client
                && r.request.format == format
                && r.native.hwnd == to
                && r.native.wParam == from as usize
                && r.native.time == message.time
                && i32::from(r.native.pt.x as i16) == message.point.x
                && i32::from(r.native.pt.y as i16) == message.point.y
        }) else {
            return None;
        };
        let entry = incoming.swap_remove(i);
        if let Some(cancellation) = entry.request.cancellation
            && !ledger
                .outgoing
                .iter()
                .any(|r| r.request.format == format && r.request.matches(client, server, item))
        {
            // An external client may consume the native procedure's ACK without
            // this worker seeing it. The selected old policies can no longer
            // certify unsolicited NULL DATA, irrespective of the unknown result.
            worker.public_dde_advise.links.cancel(cancellation);
        }
        entry.native
    };
    // SAFETY: The original removed MSG is transferred once to its registered recipient.
    Some(unsafe { DispatchMessageW(&native) } as i32)
}

#[cfg(test)]
pub(super) fn dispatch(state: &Worker, message: Win16HostQueuedMessage) -> isize {
    dispatch_original(state, message).unwrap_or(0) as isize
}
