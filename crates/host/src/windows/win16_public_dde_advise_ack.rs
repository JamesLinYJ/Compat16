//! A posted item ACK has no native tag distinguishing ADVISE, DATA, and a refused REQUEST.
//! Bind it to exactly one directed request before settling either transfer.
use super::super::win16_classic_dde_wire::{PackedDdeLParam, unpack_without_free};
use super::{win16_public_dde as public, win16_window_worker::WorkerState};
use runtime::{
    DiagnosticKind, RuntimeError, WM_DDE_ACK, Win16ClassicDdeTransferId as Transfer,
    Win16DdeItemAck, Win16DdeItemAckKind as ItemKind, Win16HostPoint, Win16HostQueuedMessage,
    Win16HostWindow, Win16MessageSource,
};
use std::{cell::RefCell, collections::HashMap, rc::Rc};
use windows_sys::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PostMessageW};

#[derive(Default)]
pub(super) struct AckReceipts {
    observed: HashMap<(Win16HostWindow, ItemKind, Transfer), NativeAck>,
    previews: HashMap<Envelope, (ItemKind, Transfer)>,
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
struct Envelope {
    client: Win16HostWindow,
    hwnd: usize,
    sender: usize,
    packed: isize,
    time: u32,
    x: i32,
    y: i32,
}

impl Envelope {
    fn from_native(client: Win16HostWindow, native: &MSG) -> Self {
        Self {
            client,
            hwnd: native.hwnd as usize,
            sender: native.wParam,
            packed: native.lParam,
            time: native.time,
            x: native.pt.x,
            y: native.pt.y,
        }
    }
}

struct NativeAck {
    message: Win16HostQueuedMessage,
    removed: bool,
    dispatched: bool,
}

impl AckReceipts {
    pub(super) fn retire_window(&mut self, token: Win16HostWindow) {
        self.previews.retain(|key, _| key.client != token);
        self.observed.retain(|(client, _, _), receipt| {
            *client != token
                && (!receipt.removed
                    || !receipt
                        .message
                        .l_param
                        .dde_item_ack()
                        .is_some_and(|ack| ack.peer == token))
        });
    }
}

pub(super) fn post(
    state: &Rc<RefCell<WorkerState>>,
    client: Win16HostWindow,
    server: Win16HostWindow,
    item: u16,
    status: u16,
    transfer: Transfer,
) -> Result<bool, RuntimeError> {
    post_item(
        state,
        client,
        Win16DdeItemAck {
            kind: ItemKind::Advise,
            peer: server,
            item,
            status,
            transfer,
        },
    )
}

pub(super) fn post_item(
    state: &Rc<RefCell<WorkerState>>,
    recipient: Win16HostWindow,
    ack: Win16DdeItemAck,
) -> Result<bool, RuntimeError> {
    let Win16DdeItemAck {
        kind,
        peer,
        item,
        status,
        transfer,
    } = ack;
    let Some(to) = public::live_window(state, recipient) else {
        return Ok(false);
    };
    let Some(from) = public::owned_window(state, peer) else {
        return Ok(false);
    };
    let unique = {
        let worker = state.borrow();
        match kind {
            ItemKind::Advise => {
                worker.public_dde_advise.incoming_id(peer, recipient, item) == Some(transfer)
                    && !worker.public_dde_data.has_incoming(peer, recipient, item)
                    && !worker
                        .public_dde_requests
                        .has_incoming(peer, recipient, item)
            }
            ItemKind::Data => {
                worker.public_dde_data.incoming_id(peer, recipient, item) == Some(transfer)
                    && !worker.public_dde_advise.has_incoming(peer, recipient, item)
                    && !worker
                        .public_dde_requests
                        .has_incoming(peer, recipient, item)
            }
            ItemKind::Request { original_item } => {
                status & 0x8000 == 0
                    && worker
                        .public_dde_requests
                        .incoming_id(peer, recipient, item)
                        == Some(transfer)
                    && worker
                        .public_dde_requests
                        .incoming_original_item(peer, transfer)
                        == Some(original_item)
                    && [item, original_item].into_iter().all(|word| {
                        !worker.public_dde_advise.has_incoming(peer, recipient, word)
                            && !worker.public_dde_data.has_incoming(peer, recipient, word)
                    })
            }
        }
    };
    if !unique {
        return Ok(false);
    }
    // Reserve the cleanup entry before allocating an envelope. Even if USER
    // rejects both the post and its immediate release, the original remains ours.
    state
        .borrow_mut()
        .public_dde_advise
        .reserve_packed_rollback()?;
    let mut packed = PackedDdeLParam::new(WM_DDE_ACK, usize::from(status), usize::from(item))?;
    // SAFETY: Verified live endpoints and a receiver-owned packed DDEACK value
    // on success. When posting fails the local worker must retire that block.
    if unsafe { PostMessageW(to, WM_DDE_ACK.into(), from as usize, packed.value()) } == 0 {
        state
            .borrow_mut()
            .public_dde_advise
            .rollback_packed(WM_DDE_ACK, &mut packed);
        return Ok(false);
    }
    packed.transfer_to_receiver();
    let positive = status & 0x8000 != 0;
    let mut worker = state.borrow_mut();
    match kind {
        ItemKind::Advise => worker
            .public_dde_advise
            .settle_incoming(peer, recipient, item, transfer, positive)?,
        ItemKind::Data => worker
            .public_dde_data
            .settle_incoming(peer, recipient, item, transfer, positive)?,
        ItemKind::Request { .. } => worker
            .public_dde_requests
            .settle_incoming(peer, recipient, item, transfer, false)?,
    }
    Ok(true)
}

pub(super) fn queued(
    state: &Rc<RefCell<WorkerState>>,
    native: &MSG,
    removed: bool,
) -> Result<Option<Win16HostQueuedMessage>, RuntimeError> {
    if native.message != u32::from(WM_DDE_ACK) || native.wParam == 0 {
        return Ok(None);
    }
    let Some(client) = public::public_receiver(state, native) else {
        return Ok(None);
    };
    let key = Envelope::from_native(client, native);
    let preview = {
        let worker = state.borrow();
        let acks = &worker.public_dde_advise_acks;
        acks.previews
            .get(&key)
            .and_then(|&(kind, transfer)| acks.observed.get(&(client, kind, transfer)))
            .map(|saved| saved.message)
    };
    if let Some(message) = preview {
        if removed {
            complete_removal(state, native, key, message)?;
        }
        return Ok(Some(message));
    }
    let Some(server) = public::capture_peer(state, native.wParam as _)? else {
        return Ok(None);
    };
    let (low, high) = match unpack_without_free(WM_DDE_ACK, native.lParam) {
        Ok(words) => words,
        Err(e) if e.kind() == DiagnosticKind::InvalidInput => return Ok(None),
        Err(e) => return Err(e),
    };
    let (Ok(status), Ok(item)) = (u16::try_from(low), u16::try_from(high)) else {
        return Ok(None);
    };
    let (kind, transfer) = {
        let worker = state.borrow();
        match (
            worker.public_dde_advise.outgoing_id(client, server, item),
            worker.public_dde_data.outgoing_id(client, server, item),
            worker
                .public_dde_requests
                .has_outgoing(client, server, item),
        ) {
            (Some(id), None, false) => (ItemKind::Advise, id),
            (None, Some(id), false) => (ItemKind::Data, id),
            (None, None, true) if status & 0x8000 == 0 => {
                let requests = &worker.public_dde_requests;
                let Some(id) = requests.outgoing_id(client, server, item) else {
                    return Ok(None);
                };
                let Some(original_item) = requests.outgoing_item(client, id) else {
                    return Ok(None);
                };
                // Other item-ACK families retain their original numeric atom.
                // A replacement REQUEST atom cannot disambiguate an older grant
                // registered with the previous number on the same route.
                if original_item != item
                    && (worker
                        .public_dde_advise
                        .outgoing_id(client, server, original_item)
                        .is_some()
                        || worker
                            .public_dde_data
                            .outgoing_id(client, server, original_item)
                            .is_some())
                {
                    return Ok(None);
                }
                (ItemKind::Request { original_item }, id)
            }
            _ => return Ok(None),
        }
    };
    let msg = Win16HostQueuedMessage {
        source: Win16MessageSource::NativeQueue,
        window: Some(client),
        message: WM_DDE_ACK,
        w_param: 0,
        l_param: Win16DdeItemAck {
            kind,
            peer: server,
            status,
            item,
            transfer,
        }
        .parameter(),
        time: native.time,
        point: Win16HostPoint {
            x: native.pt.x,
            y: native.pt.y,
        },
    };
    {
        let mut worker = state.borrow_mut();
        let receipts = &mut worker.public_dde_advise_acks;
        if receipts.observed.contains_key(&(client, kind, transfer)) {
            return Ok(None);
        }
        let capacity_error = |e| {
            RuntimeError::with_source(
                DiagnosticKind::ResourceExhausted,
                "retain a queued DDE advisory ACK",
                e,
            )
        };
        receipts.observed.try_reserve(1).map_err(capacity_error)?;
        if !removed {
            receipts.previews.try_reserve(1).map_err(capacity_error)?;
        }
        if !removed || matches!(kind, ItemKind::Request { .. }) {
            let positive = status & 0x8000 != 0;
            let observed = match kind {
                ItemKind::Advise => worker
                    .public_dde_advise
                    .observe_outgoing(client, server, item, transfer, positive),
                ItemKind::Data => worker
                    .public_dde_data
                    .observe_outgoing(client, server, item, transfer, positive),
                ItemKind::Request { .. } => worker
                    .public_dde_requests
                    .observe_outgoing(client, server, item, transfer, false),
            };
            if !observed {
                return Ok(None);
            }
        }
        if !removed {
            worker
                .public_dde_advise_acks
                .previews
                .insert(key, (kind, transfer));
        }
        worker.public_dde_advise_acks.observed.insert(
            (client, kind, transfer),
            NativeAck {
                message: msg,
                removed: false,
                dispatched: false,
            },
        );
    }
    if removed {
        complete_removal(state, native, key, msg)?;
    }
    Ok(Some(msg))
}

fn complete_removal(
    state: &Rc<RefCell<WorkerState>>,
    native: &MSG,
    key: Envelope,
    msg: Win16HostQueuedMessage,
) -> Result<(), RuntimeError> {
    let Win16DdeItemAck {
        kind,
        peer,
        item,
        status,
        transfer,
    } = msg.l_param.dde_item_ack().ok_or_else(|| {
        RuntimeError::new(
            DiagnosticKind::InternalInvariant,
            "removed DDE ACK lost its item transfer",
        )
    })?;
    let mut worker = state.borrow_mut();
    // The original was decoded when its receipt was bound. REMOVE already
    // committed delivery; only release of this exact native envelope may retry.
    worker
        .public_dde_advise
        .release_removed_parameter(WM_DDE_ACK, native.lParam);
    let receipts = &mut worker.public_dde_advise_acks;
    receipts.previews.remove(&key);
    if let Some(receipt) = receipts.observed.get_mut(&(key.client, kind, transfer)) {
        receipt.removed = true;
    }
    let positive = status & 0x8000 != 0;
    match kind {
        ItemKind::Advise => worker
            .public_dde_advise
            .settle_outgoing(key.client, peer, item, transfer, positive),
        ItemKind::Data => worker
            .public_dde_data
            .settle_outgoing(key.client, peer, item, transfer, positive),
        ItemKind::Request { .. } => worker
            .public_dde_requests
            .settle_outgoing(key.client, peer, item, transfer, false),
    }
}

pub(super) fn dispatch(
    state: &Rc<RefCell<WorkerState>>,
    msg: Win16HostQueuedMessage,
) -> Result<i32, RuntimeError> {
    let Some(Win16DdeItemAck {
        kind,
        peer,
        item,
        status,
        transfer,
    }) = msg.l_param.dde_item_ack()
    else {
        return Ok(0);
    };
    let Some(client) = msg.window else {
        return Ok(0);
    };
    let Some(to) = public::owned_window(state, client) else {
        return Ok(0);
    };
    let Some(from) = public::live_window(state, peer) else {
        return Ok(0);
    };
    let (mut packed, point) = {
        let mut worker = state.borrow_mut();
        let Some(receipt) = worker
            .public_dde_advise_acks
            .observed
            .get_mut(&(client, kind, transfer))
        else {
            return Ok(0);
        };
        let original = receipt.message;
        if !receipt.removed
            || receipt.dispatched
            || msg.message != WM_DDE_ACK
            || msg.source != Win16MessageSource::GuestMessage
            || msg.w_param != 0
            || msg.time != original.time
            || msg.l_param != original.l_param
            || msg.point.x != i32::from(original.point.x as i16)
            || msg.point.y != i32::from(original.point.y as i16)
        {
            return Ok(0);
        }
        let packed = PackedDdeLParam::new(WM_DDE_ACK, usize::from(status), usize::from(item))?;
        receipt.dispatched = true;
        (packed, original.point)
    };
    let native = MSG {
        hwnd: to,
        message: WM_DDE_ACK.into(),
        wParam: from as usize,
        lParam: packed.value(),
        time: msg.time,
        pt: windows_sys::Win32::Foundation::POINT {
            x: point.x,
            y: point.y,
        },
        ..Default::default()
    };
    packed.transfer_to_receiver();
    // SAFETY: A copied Win16 MSG has no native pointer. The checked words were
    // freshly packed for this single transfer to the original native receiver.
    Ok(unsafe { DispatchMessageW(&native) } as i32)
}
