//! Dialog-item message entrypoints backed by the shared message codec.

use crate::invocation::{GuestMessage, Win16Call};

use super::*;

impl Win16State {
    pub(in crate::win16_runtime) fn begin_dialog_item_message(
        &mut self,
        call_state: Win16Call<'_, impl crate::RuntimeHost>,
        dialog: u16,
        id: u16,
        params: GuestMessage,
        return_to: (u16, u16, u32),
    ) -> Result<Option<u8>, RuntimeError> {
        let Win16Call {
            registers,
            memory,
            host,
        } = call_state;
        let GuestMessage {
            message,
            w_param,
            l_param,
        } = params;

        dialog_item_messages::begin(
            self,
            Win16Call {
                registers,
                memory,
                host,
            },
            dialog,
            id,
            GuestMessage {
                message,
                w_param,
                l_param,
            },
            return_to,
        )
    }
}
