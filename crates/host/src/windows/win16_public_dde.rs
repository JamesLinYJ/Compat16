//! Public USER DDE initiation through the application's real window procedures.

use std::{cell::RefCell, rc::Rc};

use runtime::{
    DiagnosticKind, RuntimeError, Win16DdeAtomPair, Win16HostMessage, Win16HostWindow,
    Win16HostWindowLiveness, Win16MessageCallResult,
};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::DataExchange::GlobalGetAtomNameW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, ISMEX_REPLIED, ISMEX_SEND, InSendMessageEx, SendMessageW,
};

use super::super::win16_classic_dde_wire::{raw_atom_pair, split_raw_atom_pair};
use super::win16_window_identity as identity;
use super::win16_window_worker::{WorkerState, token_for_native};

const INITIATE: u32 = runtime::WM_DDE_INITIATE as u32;
const ACK: u32 = runtime::WM_DDE_ACK as u32;
pub(super) const TERMINATE: u32 = runtime::WM_DDE_TERMINATE as u32;

#[path = "win16_public_dde_termination.rs"]
mod termination;
pub(super) use termination::TerminationPosts;

pub(super) fn post_terminate(
    state: &Rc<RefCell<WorkerState>>,
    recipient: Win16HostWindow,
    sender: Win16HostWindow,
) -> bool {
    let Some(to) = live_window(state, recipient) else {
        return false;
    };
    let Some(from) = owned_window(state, sender) else {
        return false;
    };
    let Some(route) = termination::Route::new(state, sender, from, recipient, to) else {
        return false;
    };
    if !state
        .borrow_mut()
        .public_dde_terminations
        .reserve_post(route)
    {
        return false;
    }
    // SAFETY: Both arguments are checked HWNDs. WM_DDE_TERMINATE has no buffer or packed LPARAM.
    let posted = unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(to, TERMINATE, from as usize, 0)
            != 0
    };
    if posted {
        let mut worker = state.borrow_mut();
        worker.public_dde_terminations.posted(route);
        worker.public_dde_requests.retire_pair(sender, recipient);
        worker
            .public_dde_advise
            .links
            .retire_pair(sender, recipient);
    }
    posted
}

pub(super) fn terminate_peer(
    state: &Rc<RefCell<WorkerState>>,
    sender: usize,
    l_param: isize,
) -> Result<Option<Win16HostWindow>, RuntimeError> {
    if sender == 0 || l_param != 0 {
        return Ok(None);
    }
    capture_peer(state, sender as HWND)
}

pub(super) fn terminate_callback_peer(
    state: &Rc<RefCell<WorkerState>>,
    receiver: Win16HostWindow,
    sender: usize,
    l_param: isize,
) -> Result<Option<Win16HostWindow>, RuntimeError> {
    if sender == 0 || l_param != 0 {
        return Ok(None);
    }
    let Some(hwnd) = owned_window(state, receiver) else {
        return Ok(None);
    };
    // Only a live peer enters a native callback. A historical peer is
    // consumed through the receiver's guest MSG16 path.
    Ok(
        match termination::queued_peer(state, receiver, hwnd, sender, false)? {
            Some(runtime::Win16MessageParam::DdeTerminate { peer }) => {
                state
                    .borrow_mut()
                    .public_dde_requests
                    .retire_pair(receiver, peer);
                state
                    .borrow_mut()
                    .public_dde_advise
                    .links
                    .retire_pair(receiver, peer);
                Some(peer)
            }
            _ => None,
        },
    )
}

pub(super) fn public_receiver(
    state: &Rc<RefCell<WorkerState>>,
    native: &windows_sys::Win32::UI::WindowsAndMessaging::MSG,
) -> Option<Win16HostWindow> {
    let window = {
        let worker = state.borrow();
        if worker
            .classic_dde_endpoints_by_native
            .contains_key(&(native.hwnd as usize))
        {
            return None;
        }
        worker
            .windows_by_native
            .get(&(native.hwnd as usize))
            .map(|id| id.window)
    };
    let Some(window) = window else {
        return None;
    };
    if owned_window(state, window) != Some(native.hwnd) {
        return None;
    }
    Some(window)
}

pub(super) fn queued_terminate(
    state: &Rc<RefCell<WorkerState>>,
    native: &windows_sys::Win32::UI::WindowsAndMessaging::MSG,
    removed: bool,
) -> Result<Option<runtime::Win16HostQueuedMessage>, RuntimeError> {
    if native.message != TERMINATE || native.wParam == 0 || native.lParam != 0 {
        return Ok(None);
    }
    let Some(window) = public_receiver(state, native) else {
        return Ok(None);
    };
    let Some(parameter) =
        termination::queued_peer(state, window, native.hwnd, native.wParam, removed)?
    else {
        return Ok(None);
    };
    if removed
        && let runtime::Win16MessageParam::DdeTerminate { peer }
        | runtime::Win16MessageParam::DdeTerminateRetired { peer } = parameter
    {
        state
            .borrow_mut()
            .public_dde_requests
            .retire_pair(window, peer);
        state
            .borrow_mut()
            .public_dde_advise
            .links
            .retire_pair(window, peer);
    }
    Ok(Some(runtime::Win16HostQueuedMessage {
        source: runtime::Win16MessageSource::NativeQueue,
        window: Some(window),
        message: runtime::WM_DDE_TERMINATE,
        w_param: 0,
        l_param: parameter,
        time: native.time,
        point: runtime::Win16HostPoint {
            x: native.pt.x,
            y: native.pt.y,
        },
    }))
}

pub(super) fn replay_terminate(
    state: &Rc<RefCell<WorkerState>>,
    hwnd: HWND,
    msg: runtime::Win16HostQueuedMessage,
    peer: Win16HostWindow,
) -> Option<usize> {
    if msg.message != runtime::WM_DDE_TERMINATE
        || msg.w_param != 0
        || owned_window(state, msg.window?)? != hwnd
    {
        return None;
    }
    live_window(state, peer).map(|from| from as usize)
}

pub(super) const fn is_handshake_message(message: u32) -> bool {
    matches!(message, INITIATE | ACK)
}

#[derive(Clone, Copy)]
pub(super) struct NativeSend {
    operation: Option<u64>,
    message: u32,
    sender: Win16HostWindow,
    recipient: Option<Win16HostWindow>,
    atoms: Win16DdeAtomPair,
}

pub(super) fn live_window(
    state: &Rc<RefCell<WorkerState>>,
    token: Win16HostWindow,
) -> Option<HWND> {
    match identity::liveness(state, token).ok()? {
        Win16HostWindowLiveness::Live => identity::resolve_user_window(state, token),
        Win16HostWindowLiveness::Retired => None,
    }
}

pub(super) fn owned_window(
    state: &Rc<RefCell<WorkerState>>,
    token: Win16HostWindow,
) -> Option<HWND> {
    let hwnd = identity::resolve(state, token)?;
    state
        .borrow()
        .windows_by_native
        .get(&(hwnd as usize))?
        .owned
        .then_some(hwnd)
}

fn pair_from_native(value: isize) -> Option<Win16DdeAtomPair> {
    // Native callers may widen MAKELONG with or without sign extension. A
    // packed data-phase ACK owns a different representation.
    if value != value as u32 as isize && value != value as i32 as isize {
        return None;
    }
    let (application, topic) = split_raw_atom_pair(value);
    Some(Win16DdeAtomPair { application, topic })
}

fn live_atoms(atoms: Win16DdeAtomPair) -> bool {
    let mut name = [0u16; 256];
    [atoms.application, atoms.topic].into_iter().all(|atom| {
        atom == 0
            || atom >= 0xc000 && {
                // SAFETY: Win32 writes into the supplied local buffer. Looking up
                // either spelling borrows the global reference without consuming it.
                unsafe { GlobalGetAtomNameW(atom, name.as_mut_ptr(), name.len() as i32) != 0 }
            }
    })
}

pub(super) fn initiate(
    state: &Rc<RefCell<WorkerState>>,
    server: Option<Win16HostWindow>,
    client: Win16HostWindow,
    atoms: Win16DdeAtomPair,
) -> Result<Win16MessageCallResult, RuntimeError> {
    let operation = state.borrow().active_operations.last().map(|op| op.id);
    send(
        state,
        NativeSend {
            operation,
            message: INITIATE,
            sender: client,
            recipient: server,
            atoms,
        },
    )
}

pub(super) fn acknowledge(
    state: &Rc<RefCell<WorkerState>>,
    client: Win16HostWindow,
    server: Win16HostWindow,
    atoms: Win16DdeAtomPair,
) -> Result<Win16MessageCallResult, RuntimeError> {
    let Some(client_hwnd) = live_window(state, client) else {
        return Ok(Win16MessageCallResult::Long(0));
    };
    // The acceptor may create a new conversation HWND for the ACK. Its
    // original INITIATE callback still identifies the exact client and names.
    let receiver = state.borrow().live_callbacks.last().and_then(|callback| {
        match callback.native_message_context? {
            super::win16_window_worker::NativeCallbackContext::PublicDde {
                peer,
                atoms: request,
            } if callback.message == Some(INITIATE)
                && peer == client
                && callback.w_param == Some(client_hwnd as usize)
                && request.accepts(atoms) =>
            {
                Some((callback.identity?.window, callback.hwnd))
            }
            _ => None,
        }
    });
    if !receiver.is_some_and(|(token, hwnd)| identity::resolve(state, token) == Some(hwnd)) {
        return Ok(Win16MessageCallResult::Long(0));
    }
    let operation = state.borrow().active_operations.last().map(|op| op.id);
    send(
        state,
        NativeSend {
            operation,
            message: ACK,
            sender: server,
            recipient: Some(client),
            atoms,
        },
    )
}

fn send(
    state: &Rc<RefCell<WorkerState>>,
    frame: NativeSend,
) -> Result<Win16MessageCallResult, RuntimeError> {
    let Some(sender) = owned_window(state, frame.sender) else {
        return Ok(Win16MessageCallResult::Long(0));
    };
    let recipient = match frame.recipient {
        Some(token) => match live_window(state, token) {
            Some(hwnd) => hwnd,
            None => return Ok(Win16MessageCallResult::Long(0)),
        },
        None => HWND_BROADCAST,
    };
    if !frame.atoms.is_request() || !live_atoms(frame.atoms) {
        return Ok(Win16MessageCallResult::Long(0));
    }
    {
        let mut worker = state.borrow_mut();
        worker.public_dde_sends.try_reserve(1).map_err(|error| {
            RuntimeError::with_source(
                DiagnosticKind::ResourceExhausted,
                "reserve synchronous Win16 DDE send",
                error,
            )
        })?;
        worker.public_dde_sends.push(frame);
    }
    let l_param = raw_atom_pair(frame.atoms.application, frame.atoms.topic);
    // SAFETY: USER receives live window handles and two global atom words.
    // It can call either guest synchronously; no WorkerState borrow is held.
    let result = unsafe { SendMessageW(recipient, frame.message, sender as usize, l_param) };
    state.borrow_mut().public_dde_sends.pop();
    Ok(Win16MessageCallResult::Long(result as i32))
}

pub(super) fn capture(
    state: &Rc<RefCell<WorkerState>>,
    recipient: Win16HostWindow,
    message: u32,
    w_param: usize,
    l_param: isize,
) -> Result<Option<Win16HostMessage>, RuntimeError> {
    let Some(atoms) = pair_from_native(l_param) else {
        return Ok(None);
    };
    if !is_handshake_message(message) || !atoms.is_request() || w_param == 0 {
        return Ok(None);
    }
    // SAFETY: InSendMessageEx takes a reserved NULL pointer and reports the
    // current thread's synchronous USER dispatch.
    let flags = unsafe { InSendMessageEx(std::ptr::null()) };
    let (local, waiting) = {
        let worker = state.borrow();
        let sends = &worker.public_dde_sends;
        let current = worker.active_operations.last().map(|op| op.id);
        let local = sends.last().copied().filter(|send| {
            send.operation == current
                && send.message == message
                && send.atoms == atoms
                && send.recipient.is_none_or(|window| window == recipient)
        });
        // A nested INITIATE to this client shadows its outer request even
        // when the two requests have different filters.
        let waiting = sends
            .iter()
            .rev()
            .find(|send| send.message == INITIATE && send.sender == recipient)
            .is_some_and(|send| send.atoms.accepts(atoms));
        (local, waiting)
    };
    if message == ACK && !waiting {
        return Ok(None);
    }
    let sender = w_param as HWND;
    let sent_by_worker = local.is_some_and(|send| owned_window(state, send.sender) == Some(sender));
    if !sent_by_worker && flags & (ISMEX_SEND | ISMEX_REPLIED) != ISMEX_SEND {
        return Ok(None);
    }
    if !live_atoms(atoms) {
        return Ok(None);
    }
    let Some(peer) = capture_peer(state, sender)? else {
        return Ok(None);
    };
    Ok(Some(if message == INITIATE {
        Win16HostMessage::DdeInitiate {
            client: peer,
            atoms,
        }
    } else {
        Win16HostMessage::DdeInitiateAck {
            server: peer,
            atoms,
        }
    }))
}

pub(super) fn capture_peer(
    state: &Rc<RefCell<WorkerState>>,
    sender: HWND,
) -> Result<Option<Win16HostWindow>, RuntimeError> {
    if identity::native_owner_identity(sender).is_none() {
        return Ok(None);
    }
    let peer = match token_for_native(state, sender) {
        Ok(peer) => peer,
        Err(error) if error.kind() == DiagnosticKind::InvalidInput => return Ok(None),
        Err(error) => return Err(error),
    };
    Ok((live_window(state, peer) == Some(sender)).then_some(peer))
}

/// An observed UNADVISE may stop any format/item on this pair. Until a later
/// confirmed ADVISE is observed, its old warm policy cannot authorize an ACK.
pub(super) fn observe_removed_unadvise(
    state: &Rc<RefCell<WorkerState>>,
    native: &windows_sys::Win32::UI::WindowsAndMessaging::MSG,
) {
    if native.message != u32::from(runtime::WM_DDE_UNADVISE) || native.wParam == 0 {
        return;
    }
    let Some(receiver) = public_receiver(state, native) else {
        return;
    };
    let Ok((format, item)) = super::super::win16_classic_dde_wire::unpack_without_free(
        runtime::WM_DDE_UNADVISE,
        native.lParam,
    ) else {
        return;
    };
    if u16::try_from(format).is_err() || u16::try_from(item).is_err() {
        return;
    }
    if let Ok(Some(sender)) = capture_peer(state, native.wParam as HWND) {
        state
            .borrow_mut()
            .public_dde_advise
            .links
            .retire_pair(receiver, sender);
    }
}
