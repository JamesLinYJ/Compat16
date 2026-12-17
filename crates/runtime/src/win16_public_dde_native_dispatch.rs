//! The worker owns the original removed MSG. Until it reports whether delivery
//! took place, neither a second dispatch nor a guest item ACK can take its place.
use super::{
    Win16State,
    windows::{DdeDispatchKind, WindowOperationCompletionPhase, WindowReturn},
};
use crate::{DiagnosticKind, RuntimeError, Win16ClassicDdeTransferId, Win16WindowResult};
use win16_abi::Win16ReturnKind;

impl Win16State {
    pub(super) fn dde_native_dispatch_pending(
        &self,
        kind: DdeDispatchKind,
        receipt: Win16ClassicDdeTransferId,
    ) -> bool {
        self.window_operations.iter().any(|frame| {
            let pending = frame.result.as_ref().or_else(|| frame.completion.as_ref().map(|c| &c.continuation));
            matches!(pending, Some(WindowReturn::DdeDispatch {kind:k,receipt:r}) if *k==kind && *r==receipt)
        })
    }

    pub(super) fn project_native_dde_dispatch(
        &mut self,
        frame_id: u64,
    ) -> Result<Option<(u32, Win16ReturnKind)>, RuntimeError> {
        let Some(completion) = self
            .window_operations
            .last()
            .filter(|frame| frame.id == frame_id)
            .and_then(|f| f.completion.as_ref())
        else {
            return Ok(None);
        };
        let WindowReturn::DdeDispatch { kind, receipt } = completion.continuation else {
            return Ok(None);
        };
        let Win16WindowResult::DdeDispatched(result) = completion.result else {
            return Err(RuntimeError::new(
                DiagnosticKind::InternalInvariant,
                "native DDE dispatch supplied no delivery receipt",
            ));
        };
        if !(completion.journal.phase == WindowOperationCompletionPhase::Received
            && completion.journal.owns_return(&completion.continuation))
        {
            return Err(RuntimeError::new(
                DiagnosticKind::InternalInvariant,
                "native DDE dispatch receipt does not match the suspended call",
            ));
        }
        match kind {
            DdeDispatchKind::Request | DdeDispatchKind::Unadvise => {
                self.finish_native_scalar_dde_dispatch(kind, receipt, result.is_some())?
            }
            DdeDispatchKind::Advise => {
                self.finish_native_dde_advise_dispatch(receipt, result.is_some())?
            }
            DdeDispatchKind::Poke => {
                self.finish_native_dde_poke_dispatch(receipt, result.is_some())?
            }
            DdeDispatchKind::Data => {
                self.finish_native_dde_data_dispatch(receipt, result.is_some())?
            }
        }
        let value = result.unwrap_or(0) as u32;
        let return_kind = Win16ReturnKind::Dword;
        let completion = self
            .window_operations
            .last_mut()
            .filter(|f| f.id == frame_id)
            .and_then(|f| f.completion.as_mut())
            .ok_or_else(|| {
                RuntimeError::new(
                    DiagnosticKind::InternalInvariant,
                    "native DDE dispatch lost its return frame",
                )
            })?;
        completion.journal.phase =
            WindowOperationCompletionPhase::GuestProjected { value, return_kind };
        Ok(Some((value, return_kind)))
    }
}
