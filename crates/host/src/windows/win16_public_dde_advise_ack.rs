//! A posted advisory ACK has a packed status WORD and an item atom. It can
//! retire an options block only for the matching, directed advisory transfer.
use super::super::win16_classic_dde_wire::{PackedDdeLParam, unpack_and_free, unpack_without_free};
use super::{win16_public_dde as public, win16_window_worker::WorkerState};
use runtime::{
    DiagnosticKind, RuntimeError, WM_DDE_ACK, Win16ClassicDdeTransferId as Transfer,
    Win16HostPoint, Win16HostQueuedMessage, Win16HostWindow, Win16MessageParam, Win16MessageSource,
};
use std::{cell::RefCell, collections::HashMap, rc::Rc};
use windows_sys::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PostMessageW};

#[derive(Default)]
pub(super) struct AckReceipts {
    observed: HashMap<(Win16HostWindow, Transfer), NativeAck>,
    previews: HashMap<Envelope, Transfer>,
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
        self.observed.retain(|(client, _), receipt| {
            *client != token && (!receipt.removed ||
                !matches!(receipt.message.l_param, Win16MessageParam::DdeAdviseAck { peer, .. } if peer == token))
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
    let Some(to) = public::live_window(state, client) else {
        return Ok(false);
    };
    let Some(from) = public::owned_window(state, server) else {
        return Ok(false);
    };
    if state
        .borrow()
        .public_dde_advise
        .incoming_id(server, client, item)
        != Some(transfer)
    {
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
    state.borrow_mut().public_dde_advise.settle_incoming(
        server,
        client,
        item,
        transfer,
        status & 0x8000 != 0,
    )?;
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
            .and_then(|transfer| acks.observed.get(&(client, *transfer)))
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
    let Some(transfer) = state
        .borrow()
        .public_dde_advise
        .outgoing_id(client, server, item)
    else {
        return Ok(None);
    };
    let msg = Win16HostQueuedMessage {
        source: Win16MessageSource::NativeQueue,
        window: Some(client),
        message: WM_DDE_ACK,
        w_param: 0,
        l_param: Win16MessageParam::DdeAdviseAck {
            peer: server,
            status,
            item,
            transfer,
        },
        time: native.time,
        point: Win16HostPoint {
            x: native.pt.x,
            y: native.pt.y,
        },
    };
    {
        let mut worker = state.borrow_mut();
        let receipts = &mut worker.public_dde_advise_acks;
        if receipts.observed.contains_key(&(client, transfer)) {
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
            if !worker.public_dde_advise.observe_outgoing(
                client,
                server,
                item,
                transfer,
                status & 0x8000 != 0,
            ) {
                return Ok(None);
            }
            worker.public_dde_advise_acks.previews.insert(key, transfer);
        }
        worker.public_dde_advise_acks.observed.insert(
            (client, transfer),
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
    let Win16MessageParam::DdeAdviseAck {
        peer,
        item,
        status,
        transfer,
    } = msg.l_param
    else {
        return Err(RuntimeError::new(
            DiagnosticKind::InternalInvariant,
            "removed DDE advisory ACK lost its transfer",
        ));
    };
    unpack_and_free(WM_DDE_ACK, native.lParam)?;
    let mut worker = state.borrow_mut();
    let receipts = &mut worker.public_dde_advise_acks;
    receipts.previews.remove(&key);
    if let Some(receipt) = receipts.observed.get_mut(&(key.client, transfer)) {
        receipt.removed = true;
    }
    worker
        .public_dde_advise
        .settle_outgoing(key.client, peer, item, transfer, status & 0x8000 != 0)
}

pub(super) fn dispatch(
    state: &Rc<RefCell<WorkerState>>,
    msg: Win16HostQueuedMessage,
) -> Result<i32, RuntimeError> {
    let Win16MessageParam::DdeAdviseAck {
        peer,
        item,
        status,
        transfer,
    } = msg.l_param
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
            .get_mut(&(client, transfer))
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
