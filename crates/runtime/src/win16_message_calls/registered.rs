//! Win16 RegisterWindowMessage receipts and parameter-free message delivery.
use super::{HWND_BROADCAST, Win16State};
use crate::{
    Diagnostic, DiagnosticKind, RuntimeError, RuntimeHost, Win16MessageCall,
    Win16RegisteredMessageId, Win16RegisteredMessageTarget,
};

impl Win16State {
    pub(in crate::win16_runtime) fn register_window_message(
        &mut self,
        name: Option<&[u8]>,
        host: &mut impl RuntimeHost,
    ) -> Result<u16, RuntimeError> {
        let Some(name) = name else { return Ok(0) };
        let value = host.win16_register_window_message(Some(name))?;
        if value == 0 {
            return Ok(0);
        }
        let Some(id) = Win16RegisteredMessageId::from_result(value) else {
            host.report_diagnostic(&Diagnostic::warning(
                DiagnosticKind::InternalInvariant,
                format!("RegisterWindowMessage returned an out-of-range ID 0x{value:04X}"),
            ));
            return Ok(0);
        };
        // These existing message protocols carry a dialog or control payload.
        // RegisterWindowMessage still returns their ID; their dedicated bridges
        // decide how to transport each notification.
        let dedicated = [
            b"commdlg_FindReplace".as_slice(),
            b"commdlg_help",
            b"commctrl_DragListMsg",
        ]
        .iter()
        .any(|known| name.eq_ignore_ascii_case(known));
        if dedicated {
            self.registered_window_messages.remove(&id);
        } else {
            self.registered_window_messages.insert(id);
        }
        Ok(value)
    }

    pub(super) fn registered_message_call(
        &self,
        window: u16,
        message: u16,
        w_param: u16,
        l_param: u32,
        post: bool,
    ) -> Option<Win16MessageCall> {
        let id = Win16RegisteredMessageId::registered_zero(
            &self.registered_window_messages,
            message,
            w_param,
            l_param,
        )?;
        let target = if window == HWND_BROADCAST {
            Win16RegisteredMessageTarget::Broadcast
        } else {
            let native = self.window_handles.get(&window).filter(|_| window != 0)?;
            Win16RegisteredMessageTarget::Window(*native)
        };
        Some(Win16MessageCall::RegisteredMessage {
            target,
            post,
            message: id,
        })
    }
}

#[cfg(test)]
#[path = "registered_tests.rs"]
mod tests;
