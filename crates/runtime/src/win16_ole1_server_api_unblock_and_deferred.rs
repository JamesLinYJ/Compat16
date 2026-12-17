impl Win16State {
    fn unblock_server_api(
        &mut self,
        owner: guest_core::OwnerId,
        server_long: i32,
        output_far: u32,
        execution: GuestExecution<'_>,
        host: &mut impl RuntimeHost,
    ) -> Result<u32, RuntimeError> {
        let GuestExecution { cpu, dos, memory } = execution;

        let handle = Ole1ServerHandle::from_guest_long(server_long as u32);
        if self.ole1_server_state.server(owner, handle).is_none() {
            return Ok(u32::from(OLE_ERROR_HANDLE));
        }
        let output = match self.ole1_checked_output_pointer(output_far, 2, memory) {
            Ok(pointer) => pointer,
            Err(error) => return Ok(u32::from(wire_status_or_runtime(error)?)),
        };
        if !self
            .ole1_server_state
            .has_deferred_classic_dde_event(owner, handle)
            .map_err(|status| {
                RuntimeError::new(
                    crate::DiagnosticKind::InternalInvariant,
                    format!("OleUnblockServer lost its exact registration ({status})"),
                )
            })?
        {
            let more = self
                .ole1_server_state
                .unblock_step(owner, handle, false)
                .map_err(|status| {
                    RuntimeError::new(
                        crate::DiagnosticKind::InternalInvariant,
                        format!("OleUnblockServer lost its exact registration ({status})"),
                    )
                })?;
            self.write_unblock_result(memory, output, more)?;
            return Ok(u32::from(OLE_OK));
        }
        if self
            .ole1_server_state
            .deferred_front_is_initiate(owner, handle)
            .map_err(|status| {
                RuntimeError::new(
                    crate::DiagnosticKind::InternalInvariant,
                    format!("OleUnblockServer could not inspect its queued message ({status})"),
                )
            })?
            == Some(false)
        {
            // The queue and blocked state are unchanged. This API path knows
            // how to resume only INITIATE; returning OLE_ERROR_COMMAND is a
            // recoverable protocol status, not a fabricated callback result.
            return Ok(u32::from(OLE_ERROR_COMMAND));
        }
        let deferred = self
            .ole1_server_state
            .begin_unblock_classic_dde_event(owner, handle)
            .map_err(|status| {
                RuntimeError::new(
                    crate::DiagnosticKind::InternalInvariant,
                    format!("OleUnblockServer could not dequeue its exact DDE message ({status})"),
                )
            })?
            .ok_or_else(|| {
                RuntimeError::new(
                    crate::DiagnosticKind::InternalInvariant,
                    "OleUnblockServer lost a previously observed deferred DDE message",
                )
            })?;
        let event_id = deferred.event.event_id;
        if let Err(primary) = self.begin_deferred_server_initiate(&deferred, cpu, dos, memory, host)
        {
            if let Err(rollback) = self
                .ole1_server_state
                .restore_unblock_classic_dde_event(owner, handle, event_id)
            {
                return Err(RuntimeError::new(
                    crate::DiagnosticKind::InternalInvariant,
                    format!(
                        "deferred OLE1 DDE dispatch failed ({primary}); restore also failed ({rollback})"
                    ),
                ));
            }
            return Err(primary);
        }
        // The shared operation now owns the issued child. A failed source
        // acknowledgement or parent resume retries that frame, never the FIFO item.
        let dispatch =
            self.drive_deferred_initiate_children(&deferred.step, cpu, dos, memory, host);
        self.ole1_server_state
            .finish_unblock_classic_dde_event(owner, handle, event_id)
            .map_err(|status| {
                RuntimeError::new(
                    crate::DiagnosticKind::InternalInvariant,
                    format!("OleUnblockServer lost its completed DDE message ({status})"),
                )
            })?;
        let has_pending = self
            .ole1_server_state
            .has_deferred_classic_dde_event(owner, handle)
            .map_err(|status| {
                RuntimeError::new(
                    crate::DiagnosticKind::InternalInvariant,
                    format!("OleUnblockServer lost its DDE queue ({status})"),
                )
            })?;
        let more = self
            .ole1_server_state
            .unblock_step(owner, handle, has_pending)
            .map_err(|status| {
                RuntimeError::new(
                    crate::DiagnosticKind::InternalInvariant,
                    format!("OleUnblockServer lost its exact registration ({status})"),
                )
            })?;
        dispatch?;
        self.write_unblock_result(memory, output, more)?;
        Ok(u32::from(OLE_OK))
    }

    fn write_unblock_result(
        &self,
        memory: &mut Memory,
        output: SegmentedPointer,
        more: bool,
    ) -> Result<(), RuntimeError> {
        self.selectors
            .write(memory, output, &u16::from(more).to_le_bytes())
            .map_err(|error| {
                super::super::win16_ole1_server_wire::into_runtime_error(
                    selector_error(error, OLE_ERROR_ADDRESS),
                    "write OleUnblockServer output after state transition",
                )
            })
    }

    pub(in crate::win16_runtime) fn classic_dde_waits_for_ole1_unblock(&self) -> bool {
        let Some(frame) = self.classic_dde.operations.last() else {
            return false;
        };
        let Win16HostClassicDdeStep::Callback(callback) = &frame.step else {
            return false;
        };
        self.ole1_server_state
            .server_for_any_endpoint(callback.owner, callback.endpoint)
            .is_some_and(|(_, server)| {
                server.blocked
                    && server
                        .deferred_events
                        .iter()
                        .any(|entry| same_deferred_callback(callback, &entry.step))
            })
    }

    fn begin_deferred_server_initiate(
        &mut self,
        deferred: &super::super::win16_ole1_server_state::Ole1DeferredClassicDdeEvent,
        cpu: &mut Cpu,
        dos: &mut DosKernel,
        memory: &mut Memory,
        host: &mut impl RuntimeHost,
    ) -> Result<(), RuntimeError> {
        let suspended = self.classic_dde.operations.last().is_some_and(|frame| {
            matches!(&frame.step, Win16HostClassicDdeStep::Callback(source)
                if same_deferred_callback(source, &deferred.step))
        });
        if !suspended || deferred.step.event != deferred.event {
            return Err(RuntimeError::new(
                crate::DiagnosticKind::InternalInvariant,
                "OleUnblockServer has no matching suspended classic DDE callback",
            ));
        }
        let disposition =
            self.route_classic_dde_callback(&deferred.step, cpu, dos, memory, host)?;
        let super::super::win16_ole1_server_dde::Ole1ServerDdeDisposition::HostCall {
            call,
            continuation: Some(continuation),
            ..
        } = disposition
        else {
            return Err(RuntimeError::new(
                crate::DiagnosticKind::InternalInvariant,
                "unblocked OLE1 INITIATE did not produce its exact host continuation",
            ));
        };
        self.begin_classic_dde_host_call(
            call,
            super::super::classic_dde_dispatch::ClassicDdeOperationOwner::ServerInitiate {
                continuation,
            },
            None,
            host,
        )?;
        Ok(())
    }

    fn drive_deferred_initiate_children(
        &mut self,
        parent: &crate::Win16HostClassicDdeCallbackStep,
        cpu: &mut Cpu,
        dos: &mut DosKernel,
        memory: &mut Memory,
        host: &mut impl RuntimeHost,
    ) -> Result<(), RuntimeError> {
        // Each forward/reply terminal consumes its source before replying to
        // its own parent. The original poll/send retains its own terminal.
        while let Some(frame) = self.classic_dde.operations.last() {
            if frame.identity.id == parent.operation_id
                && frame.identity.owner == parent.owner
                && frame.identity.worker_generation == parent.worker_generation
            {
                return Ok(());
            }
            if self.classic_dde_waits_for_ole1_unblock()
                || !matches!(
                    frame.owner,
                    super::super::classic_dde_dispatch::ClassicDdeOperationOwner::ServerInitiate { .. }
                )
                || matches!(&frame.step, Win16HostClassicDdeStep::Callback(callback)
                    if !matches!(callback.event.message, Win16ClassicDdeMessage::Initiate { .. })
                        || self.ole1_server_state.server_for_any_endpoint(callback.owner, callback.endpoint).is_none())
            {
                // A reentrant call may require a guest callback of its own.
                // The ordinary scheduler can enter it after this API returns.
                return Ok(());
            }
            self.service_classic_dde_operation(cpu, dos, memory, host)?;
        }
        Err(RuntimeError::new(
            crate::DiagnosticKind::InternalInvariant,
            "deferred OLE1 INITIATE lost its enclosing operation",
        ))
    }

    fn read_server_api_string(
        &self,
        far: u32,
        maximum: usize,
        memory: &mut Memory,
    ) -> Result<Vec<u8>, Ole1ServerWireError> {
        let length = self.ole1_checked_string_len(far, maximum, memory)?;
        let pointer = self
            .selectors
            .pointer_from_far(far)
            .map_err(|error| selector_error(error, OLE_ERROR_ADDRESS))?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(length).map_err(|_| {
            Ole1ServerWireError::GuestStatus(
                super::super::win16_ole1_server_state::OLE_ERROR_MEMORY,
            )
        })?;
        bytes.resize(length, 0);
        self.selectors
            .read(memory, pointer, &mut bytes)
            .map_err(|error| selector_error(error, OLE_ERROR_ADDRESS))?;
        if bytes.contains(&0) {
            return Err(Ole1ServerWireError::GuestStatus(OLE_ERROR_NAME));
        }
        Ok(bytes)
    }

    fn checked_server_input_pointer(
        &self,
        far: u32,
        bytes: usize,
        memory: &mut Memory,
    ) -> Result<SegmentedPointer, Ole1ServerWireError> {
        if far == 0 {
            return Err(Ole1ServerWireError::GuestStatus(OLE_ERROR_ADDRESS));
        }
        let pointer = self
            .selectors
            .pointer_from_far(far)
            .map_err(|error| selector_error(error, OLE_ERROR_ADDRESS))?;
        self.selectors
            .translate(pointer, Access::Read, bytes, memory)
            .map_err(|error| selector_error(error, OLE_ERROR_ADDRESS))?;
        Ok(pointer)
    }
}

// Event atoms may have acquired guest handles during materialization. The
// immutable callback and event identities still refer to the exact host frame.
fn same_deferred_callback(
    source: &crate::Win16HostClassicDdeCallbackStep,
    deferred: &crate::Win16HostClassicDdeCallbackStep,
) -> bool {
    source.owner == deferred.owner
        && source.worker_generation == deferred.worker_generation
        && source.operation_id == deferred.operation_id
        && source.callback == deferred.callback
        && source.frame == deferred.frame
        && source.endpoint == deferred.endpoint
        && source.event.event_id == deferred.event.event_id
        && source.event.peer == deferred.event.peer
        && source.source == deferred.source
        && source.causal_parents == deferred.causal_parents
}

#[cfg(test)]
#[path = "win16_ole1_server_unblock_tests.rs"]
mod deferred_initiate_tests;
