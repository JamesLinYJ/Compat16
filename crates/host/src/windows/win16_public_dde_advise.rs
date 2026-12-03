//! Ownership of posted ADVISE requests on an ordinary USER window thread.

use std::{cell::RefCell, rc::Rc};

use super::super::win16_classic_dde_wire as wire;
use super::win16_public_dde::{capture_peer, live_window, owned_window, public_receiver};
use super::win16_window_worker::WorkerState;
use runtime::{
    DiagnosticKind, RuntimeError, WM_DDE_ADVISE, Win16ClassicDdeTransferId as Id, Win16HostPoint,
    Win16HostQueuedDdeAdvise, Win16HostQueuedDelivery, Win16HostQueuedMessage,
    Win16HostWindow as Window, Win16MessageParam, Win16MessageSource,
};
use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL, HWND, LPARAM};
use windows_sys::Win32::System::DataExchange::FreeDDElParam;
use windows_sys::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PostMessageW};

type Worker = Rc<RefCell<WorkerState>>;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Route {
    client: Window,
    server: Window,
    item: u16,
}

struct Outgoing {
    id: Id,
    route: Route,
    options: HGLOBAL,
    observed_ack: Option<bool>,
    release_pending: bool,
}

struct Incoming {
    id: Id,
    route: Route,
    native: MSG,
    options: HGLOBAL,
    bytes: Vec<u8>,
    removed: bool,
    answered: Option<bool>,
    release_pending: bool,
}

impl Incoming {
    fn matches(&self, server: Window, native: &MSG) -> bool {
        !self.removed
            && self.route.server == server
            && self.native.hwnd == native.hwnd
            && self.native.wParam == native.wParam
            && self.native.lParam == native.lParam
            && self.native.time == native.time
            && self.native.pt.x == native.pt.x
            && self.native.pt.y == native.pt.y
    }

    fn delivery(&self) -> Win16HostQueuedDelivery {
        let message = Win16HostQueuedMessage {
            source: Win16MessageSource::NativeQueue,
            window: Some(self.route.server),
            message: WM_DDE_ADVISE,
            w_param: 0,
            l_param: Win16MessageParam::DdeAdvise {
                peer: self.route.client,
                item: self.route.item,
                receipt: self.id,
            },
            time: self.native.time,
            point: Win16HostPoint {
                x: self.native.pt.x,
                y: self.native.pt.y,
            },
        };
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

impl Drop for Incoming {
    fn drop(&mut self) {
        if self.removed {
            // SAFETY: Only REMOVE transfers this exact original envelope to this record.
            // Native replay explicitly disarms the record before handing it to DispatchMessageW.
            unsafe { wire::free_packed_lparam(WM_DDE_ADVISE, self.native.lParam) };
        }
    }
}

#[derive(Default)]
pub(super) struct AdviseState {
    counter: u64,
    outgoing: Vec<Outgoing>,
    incoming: Vec<Incoming>,
    discarded_options: Vec<HGLOBAL>,
    unposted_parameters: Vec<(u16, LPARAM)>,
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
        let route = Route {
            client,
            server,
            item,
        };
        self.outgoing
            .iter()
            .find(|request| !request.release_pending && request.route == route)
            .map(|request| request.id)
    }

    pub(super) fn observe_outgoing(
        &mut self,
        client: Window,
        server: Window,
        item: u16,
        id: Id,
        positive: bool,
    ) -> bool {
        let route = Route {
            client,
            server,
            item,
        };
        let Some(request) = self
            .outgoing
            .iter_mut()
            .find(|request| !request.release_pending && request.id == id && request.route == route)
        else {
            return false;
        };
        if request
            .observed_ack
            .is_some_and(|previous| previous != positive)
        {
            return false;
        }
        request.observed_ack = Some(positive);
        true
    }

    pub(super) fn incoming_id(&self, server: Window, client: Window, item: u16) -> Option<Id> {
        let route = Route {
            client,
            server,
            item,
        };
        let mut matches = self.incoming.iter().filter(|request| {
            request.answered.is_none() && !request.release_pending && request.route == route
        });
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
            client,
            server,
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
        if !positive {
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
            client,
            server,
            item,
        };
        let index = self
            .incoming
            .iter()
            .position(|r| {
                r.answered.is_none() && !r.release_pending && r.id == id && r.route == route
            })
            .ok_or_else(missing_receipt)?;
        self.incoming[index].answered = Some(positive);
        if !self.incoming[index].removed {
            // A guest may answer a PM_NOREMOVE preview. Until USER removes it, keep
            // its original envelope and stable snapshot for subsequent queue reads.
            return Ok(());
        }
        self.finish_incoming(index, positive)
    }

    fn finish_incoming(&mut self, index: usize, positive: bool) -> Result<(), RuntimeError> {
        if positive {
            self.incoming[index].release_pending = true;
            if release_options(self.incoming[index].options).is_err() {
                // The positive ACK is already queued. Never permit it to be posted again.
                return Ok(());
            }
        }
        self.incoming.swap_remove(index);
        Ok(())
    }

    pub(super) fn reserve_packed_rollback(&mut self) -> Result<(), RuntimeError> {
        self.retry_releases();
        self.unposted_parameters.try_reserve(1).map_err(|error| {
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
        if !release_parameter(message, value) {
            self.unposted_parameters.push((message, value));
        }
    }

    pub(super) fn release_discarded(&mut self, options: HGLOBAL) {
        if release_options(options).is_err() {
            self.discarded_options.push(options);
        }
    }

    fn retry_releases(&mut self) {
        self.unposted_parameters
            .retain(|&(message, value)| !release_parameter(message, value));
        self.discarded_options
            .retain(|block| release_options(*block).is_err());
        self.outgoing
            .retain(|r| !r.release_pending || release_options(r.options).is_err());
        self.incoming
            .retain(|r| !r.release_pending || release_options(r.options).is_err());
    }

    pub(super) fn discard_preview(&mut self, native: &MSG) -> bool {
        let Some(index) = self
            .incoming
            .iter()
            .position(|r| r.matches(r.route.server, native))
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
        // A successful outbound Post has entered the DDE protocol: a server may have
        // freed the options before its reply reached this process. No unconditional
        // client-side GlobalFree is valid during teardown without a negative ACK.
        self.outgoing.retain_mut(|r| {
            if r.route.client == window && r.observed_ack == Some(false) {
                r.release_pending = true;
            }
            r.release_pending
                || (r.route.client != window
                    && (r.route.server != window || r.observed_ack.is_some()))
        });
        self.incoming.retain_mut(|r| {
            if r.route.server != window || r.release_pending {
                return true;
            }
            if (r.removed && r.answered.is_none()) || r.answered == Some(true) {
                // This receiver has taken the allocation and never posted a negative ACK.
                // Closing the receiver discards the transfer instead of returning it to the client.
                r.release_pending = true;
                return true;
            }
            false
        });
        self.retry_releases();
    }
}

impl Drop for AdviseState {
    fn drop(&mut self) {
        for request in &mut self.outgoing {
            if request.observed_ack == Some(false) {
                request.release_pending = true;
            }
        }
        for request in &mut self.incoming {
            if (request.removed && request.answered.is_none()) || request.answered == Some(true) {
                request.release_pending = true;
            }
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

fn release_parameter(message: u16, value: LPARAM) -> bool {
    #[cfg(all(test, windows))]
    if rollback_tests::fail_parameter(message, value) {
        return false;
    }
    // SAFETY: This exact PackDDElParam value was never accepted by PostMessageW.
    unsafe { FreeDDElParam(u32::from(message), value) != 0 }
}

fn release_options(block: HGLOBAL) -> Result<(), RuntimeError> {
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
    let Some(to) = live_window(state, server) else {
        return Ok(None);
    };
    let Some(from) = owned_window(state, client) else {
        return Ok(None);
    };
    if !valid_item(item)
        || win16_abi::dde_abi::DdeAdvise16::decode_prefix(bytes).is_none()
        || state
            .borrow()
            .classic_dde_endpoints_by_native
            .contains_key(&(to as usize))
    {
        return Ok(None);
    }
    let route = Route {
        client,
        server,
        item,
    };
    let id = {
        let mut worker = state.borrow_mut();
        let ledger = &mut worker.public_dde_advise;
        ledger.reserve_packed_rollback()?;
        // A native posted ACK carries the item, never the clipboard format or transfer ID.
        if ledger.outgoing_id(client, server, item).is_some() {
            return Ok(None);
        }
        ledger.outgoing.try_reserve(1).map_err(|e| {
            RuntimeError::with_source(
                DiagnosticKind::ResourceExhausted,
                "reserve outgoing public DDE subscription",
                e,
            )
        })?;
        ledger.discarded_options.try_reserve(1).map_err(|error| {
            RuntimeError::with_source(
                DiagnosticKind::ResourceExhausted,
                "reserve public DDE options rollback",
                error,
            )
        })?;
        ledger.next_id()?
    };
    let mut block = wire::NativeGlobalBlockLease::copy_from(bytes)?;
    let mut packed =
        match wire::PackedDdeLParam::new(WM_DDE_ADVISE, block.handle() as usize, usize::from(item))
        {
            Ok(packed) => packed,
            Err(error) => {
                state
                    .borrow_mut()
                    .public_dde_advise
                    .release_discarded(block.transfer_to_ledger());
                return Err(error);
            }
        };
    // SAFETY: Checked HWNDs; Win32 marshals the protocol-specific envelope across processes.
    if unsafe { PostMessageW(to, u32::from(WM_DDE_ADVISE), from as usize, packed.value()) } == 0 {
        let mut worker = state.borrow_mut();
        worker
            .public_dde_advise
            .rollback_packed(WM_DDE_ADVISE, &mut packed);
        worker
            .public_dde_advise
            .release_discarded(block.transfer_to_ledger());
        return Ok(None);
    }
    packed.transfer_to_receiver();
    let options = block.transfer_to_ledger();
    state
        .borrow_mut()
        .public_dde_advise
        .outgoing
        .push(Outgoing {
            id,
            route,
            options,
            observed_ack: None,
            release_pending: false,
        });
    Ok(Some(id))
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
    if native.message != u32::from(WM_DDE_ADVISE) || native.wParam == 0 || native.lParam == 0 {
        return Ok(None);
    }
    let Some(server) = public_receiver(state, native) else {
        return Ok(None);
    };
    {
        let mut worker = state.borrow_mut();
        let ledger = &mut worker.public_dde_advise;
        if let Some(index) = ledger
            .incoming
            .iter()
            .position(|r| r.matches(server, native))
        {
            let request = &mut ledger.incoming[index];
            request.removed = removed;
            let delivery = request.delivery();
            if removed && let Some(positive) = request.answered {
                // The read is committed even if a release must be retried during cleanup.
                let _ = ledger.finish_incoming(index, positive);
            }
            return Ok(Some(delivery));
        }
    }
    let Some(client) = capture_peer(state, native.wParam as HWND)? else {
        return Ok(None);
    };
    let Ok((options, atom)) = wire::unpack_without_free(WM_DDE_ADVISE, native.lParam) else {
        return Ok(None);
    };
    let Ok(item) = u16::try_from(atom) else {
        return Ok(None);
    };
    let options = options as HGLOBAL;
    if options.is_null() || !valid_item(item) {
        return Ok(None);
    }
    let route = Route {
        client,
        server,
        item,
    };
    let mut worker = state.borrow_mut();
    let ledger = &mut worker.public_dde_advise;
    let bytes = match wire::snapshot_global_block(options) {
        Ok(bytes) if win16_abi::dde_abi::DdeAdvise16::decode_prefix(&bytes).is_some() => bytes,
        _ => return Ok(None),
    };
    ledger.incoming.try_reserve(1).map_err(|e| {
        RuntimeError::with_source(
            DiagnosticKind::ResourceExhausted,
            "reserve incoming public DDE subscription",
            e,
        )
    })?;
    let request = Incoming {
        id: ledger.next_id()?,
        route,
        native: *native,
        options,
        bytes,
        removed,
        answered: None,
        release_pending: false,
    };
    let delivery = request.delivery();
    ledger.incoming.push(request);
    Ok(Some(delivery))
}

pub(super) fn dispatch(state: &Worker, message: Win16HostQueuedMessage) -> isize {
    let Some(server) = message.window else {
        return 0;
    };
    let Win16MessageParam::DdeAdvise {
        peer: client,
        item,
        receipt,
    } = message.l_param
    else {
        return 0;
    };
    let Some(to) = owned_window(state, server) else {
        return 0;
    };
    let Some(from) = live_window(state, client) else {
        return 0;
    };
    if message.message != WM_DDE_ADVISE
        || message.w_param != 0
        || message.source != Win16MessageSource::GuestMessage
    {
        return 0;
    }
    let route = Route {
        client,
        server,
        item,
    };
    let native = {
        let mut worker = state.borrow_mut();
        let incoming = &mut worker.public_dde_advise.incoming;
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
            return 0;
        };
        let mut request = incoming.swap_remove(index);
        request.removed = false;
        request.native
    };
    // SAFETY: This is the exact removed native MSG. The registered receiver now owns its envelope.
    unsafe { DispatchMessageW(&native) }
}

#[cfg(all(test, windows))]
#[path = "win16_public_dde_advise_rollback_tests.rs"]
mod rollback_tests;
