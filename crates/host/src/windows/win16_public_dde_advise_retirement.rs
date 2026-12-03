//! Retire native ADVISE and DATA envelopes only after removing them from a queue.
use super::super::win16_classic_dde_wire as wire;
use super::win16_window_worker::WorkerState;
use super::{win16_deferred_native_messages, win16_guest_notifications, win16_public_dde};
use runtime::{
    RuntimeError, WM_DDE_ADVISE, WM_DDE_DATA, WM_DDE_POKE, WM_DDE_REQUEST, WM_DDE_UNADVISE,
    Win16HostWindow,
};
use std::{cell::RefCell, rc::Rc};
use windows_sys::Win32::Foundation::{HGLOBAL, HWND};
use windows_sys::Win32::System::DataExchange::GlobalDeleteAtom;
use windows_sys::Win32::UI::WindowsAndMessaging::{MSG, PM_REMOVE, PeekMessageW, WM_QUIT};

pub(super) fn discard(state: &Rc<RefCell<WorkerState>>, native: &MSG) {
    discard_owned(&mut state.borrow_mut(), native);
}

fn discard_owned(state: &mut WorkerState, native: &MSG) {
    let Ok(
        message @ (WM_DDE_ADVISE | WM_DDE_DATA | WM_DDE_POKE | WM_DDE_REQUEST | WM_DDE_UNADVISE),
    ) = u16::try_from(native.message)
    else {
        return;
    };
    if native.lParam == 0 && message != WM_DDE_UNADVISE {
        return;
    }
    if win16_guest_notifications::is_carrier_message(
        native.hwnd,
        native.message,
        native.wParam,
        native.lParam,
    ) {
        return;
    }
    if state
        .classic_dde_endpoints_by_native
        .contains_key(&(native.hwnd as usize))
    {
        return;
    }
    if matches!(message, WM_DDE_REQUEST | WM_DDE_UNADVISE) {
        let ledger = if message == WM_DDE_UNADVISE {
            &mut state.public_dde_unadvises
        } else {
            &mut state.public_dde_requests
        };
        if !ledger.discard_preview(native)
            && let Ok((_, high)) = wire::unpack_without_free(message, native.lParam)
            && let Ok(item) = u16::try_from(high)
            && item >= 0xc000
        {
            // SAFETY: This undelivered, removed request transferred its item to the window.
            unsafe { GlobalDeleteAtom(item) };
        }
        return;
    }
    let ledger = match message {
        WM_DDE_DATA => &mut state.public_dde_data,
        WM_DDE_POKE => &mut state.public_dde_poke,
        _ => &mut state.public_dde_advise,
    };
    if ledger.discard_preview(native) {
        return;
    }
    // This native MSG has been removed and is being discarded without dispatch. Its
    // atom has never been exposed to a guest which could already have deleted it.
    let fields = wire::unpack_without_free(message, native.lParam);
    ledger.release_removed_parameter(message, native.lParam);
    let Ok((options, high)) = fields else {
        return;
    };
    if let Ok(item) = u16::try_from(high)
        && item >= 0xc000
    {
        // SAFETY: A string item carries its original GlobalAddAtom reference in the envelope.
        unsafe { GlobalDeleteAtom(item) };
    }
    let options = options as HGLOBAL;
    if !options.is_null() {
        let receiver_owns = match message {
            WM_DDE_ADVISE => true,
            WM_DDE_POKE => super::win16_public_dde_advise::poke_header(options)
                .is_some_and(|h| h.format == 1 && h.release()),
            WM_DDE_DATA => super::win16_public_dde_data::header(options).is_some_and(|data| {
                data.release_after_receive()
                    && win16_abi::dde_abi::DdeData16::supports_inline_format(data.format)
            }),
            _ => false,
        };
        if receiver_owns {
            ledger.release_discarded(options);
        }
    }
}

pub(super) fn discard_deferred(state: &mut WorkerState, window: Option<Win16HostWindow>) {
    // A saved queue entry belongs to its recorded recipient incarnation even if
    // the HWND is already gone. It must be examined before generic queue retirement.
    while let Some(native) = state.deferred_native_messages.take_dde_payload(window) {
        discard_owned(state, &native);
    }
}

pub(super) fn retire(
    state: &Rc<RefCell<WorkerState>>,
    window: Win16HostWindow,
    hwnd: HWND,
) -> Result<(), RuntimeError> {
    if state
        .borrow()
        .classic_dde_endpoints_by_native
        .contains_key(&(hwnd as usize))
    {
        return Ok(());
    }
    // The COM/STA pump may have already removed the physical message while the
    // virtual USER queue still owns it. Take only entries carrying this incarnation.
    discard_deferred(&mut state.borrow_mut(), Some(window));
    // An HWND filter can include its children and WM_QUIT. Preserve either in
    // the normal virtual queue instead of dropping or dispatching it here.
    for message in [
        u32::from(WM_DDE_ADVISE),
        u32::from(WM_DDE_DATA),
        u32::from(WM_DDE_POKE),
        u32::from(WM_DDE_REQUEST),
        u32::from(WM_DDE_UNADVISE),
    ] {
        while win16_public_dde::owned_window(state, window) == Some(hwnd) {
            let slot = win16_deferred_native_messages::reserve_slot(state)?;
            let mut native = MSG::default();

            // SAFETY: The output is a live MSG; this exact worker owns the retiring HWND.
            if unsafe { PeekMessageW(&mut native, hwnd, message, message, PM_REMOVE) } == 0 {
                break;
            }
            if native.hwnd != hwnd || native.message != message {
                let child = state
                    .borrow()
                    .windows_by_native
                    .get(&(native.hwnd as usize))
                    .map(|record| record.window);
                slot.defer(native, child)?;
                if native.message == WM_QUIT {
                    break;
                }
                continue;
            }
            if win16_guest_notifications::is_carrier_message(
                native.hwnd,
                native.message,
                native.wParam,
                native.lParam,
            ) {
                let _ = win16_guest_notifications::lookup(state, &native, true)?;
            } else {
                discard(state, &native);
            }
        }
    }
    Ok(())
}
