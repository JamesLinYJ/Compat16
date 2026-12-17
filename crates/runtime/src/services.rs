//! Registered DOS, BIOS and XMS firmware services.

use crate::interrupts::{store_service_return_flags, validate_service_frame};
use crate::multiplex::{self, MultiplexOutcome};
use crate::trace::{GuestMemoryWriteObserver, GuestWriteBoundary};
use crate::{DiagnosticKind as Kind, Runtime, RuntimeError, RuntimeHost, runtime_error};
use devices::DeviceAction;
use dos_kernel::DosAction;
use guest_core::{GuestMemory, OwnerId, real_address};
use xms::{MoveRequest, PreparedXmsCall, XmsError};

impl Runtime {
    pub(crate) fn call_interrupt_service(
        &mut self,
        number: u8,
        host: &mut impl RuntimeHost,
    ) -> Result<DosAction, RuntimeError> {
        validate_service_frame(&self.memory.bus(), &self.cpu.regs)?;
        let data_segments_before = (
            self.cpu.regs.ds,
            self.cpu.regs.es,
            self.cpu.regs.fs,
            self.cpu.regs.gs,
        );
        let dos_service_before =
            (number == 0x21).then(|| (self.instructions, self.cpu.regs.clone()));
        // An installed INT 33h vector may point at an IRET even when no mouse
        // driver is connected. Preserve that empty-chain behavior for all
        // requests; the device model alone does not constitute a host driver.
        if number == 0x33 && !self.devices.mouse.present() {
            return Ok(DosAction::Continue);
        }
        let request = (
            self.cpu.regs.ax(),
            self.cpu.regs.bx(),
            self.cpu.regs.cx(),
            self.cpu.regs.dx(),
        );
        let action = if number == 0x2a {
            match crate::network::int2a(&mut self.cpu.regs) {
                DosAction::Unhandled => return Ok(DosAction::Continue),
                action => action,
            }
        } else if number == 0x2f {
            let outcome = if crate::dpmi_host::installation(&mut self.cpu.regs)
                || self.dos.message_address_service(&mut self.cpu.regs)
            {
                MultiplexOutcome::Handled
            } else {
                multiplex::dispatch(&mut self.cpu.regs)
            };
            match outcome {
                MultiplexOutcome::Handled => DosAction::Continue,
                // No installed provider claimed this multiplex request. Leave
                // its registers and saved FLAGS intact; the guest's IRET is
                // the end of the chain, not a BIOS service call.
                MultiplexOutcome::Unclaimed => return Ok(DosAction::Continue),
                MultiplexOutcome::MissingDosService => {
                    return Err(service_context(
                        RuntimeError::new(
                            Kind::CompatibilityGap,
                            "DOS internal multiplex service is not implemented",
                        ),
                        number,
                        request,
                    ));
                }
            }
        } else {
            let writer = self.cpu.regs.clone();
            let mut memory = GuestMemoryWriteObserver::new(
                self.memory.bus(),
                self.memory_write_watch.as_mut(),
                self.instructions,
                &writer,
                GuestWriteBoundary::DosInterrupt,
            );
            self.dos
                .interrupt(number, &mut self.cpu.regs, &mut memory, host)
                .map_err(|error| service_context(runtime_error(error), number, request))?
        };
        let action = match action {
            DosAction::Execute(request) => {
                let (instruction, before) = dos_service_before.as_ref().ok_or_else(|| {
                    RuntimeError::new(
                        Kind::InternalInvariant,
                        "DOS EXEC action originated outside INT 21h",
                    )
                })?;
                match self.start_child_process(request, host, *instruction, before.clone())? {
                    None => return Ok(DosAction::Continue),
                    Some(code) => {
                        self.dos.complete_exec_failure(&mut self.cpu.regs, code);
                        DosAction::Continue
                    }
                }
            }
            other => other,
        };
        if let DosAction::Exit(_) = &action {
            if let Some((instruction_count, before)) = dos_service_before.as_ref() {
                let after = self.cpu.regs.clone();
                host.observe_dos_service(*instruction_count, before, &after);
            }
            return Ok(action);
        }
        if matches!(&action, DosAction::Unhandled) {
            self.dispatch_bios_device(number, request, host)?;
        }
        if self.cpu.has_architectural_context() {
            let regs = &self.cpu.regs;
            // Host services publish visible registers without executing MOV
            // to a segment register. Reload only actual data outputs, not the
            // whole CPU context: unrelated unreal-mode caches must survive.
            let ds_returned = number == 0x21 && request.0 == 0x6300 && !regs.carry();
            let es_returned = (number == 0x21 && (matches!(request.0 >> 8, 0x2f | 0x35)
                || (request.0 >> 8 == 0x59 && !regs.carry())))
                // INT 2Fh/122Eh's even DL requests publish ES:DI even when
                // the returned selector equals the caller's visible ES.
                || (number == 0x2f && request.0 == 0x1687)
                || (number == 0x2f && request.0 == 0x122e
                    && matches!(request.3 & 0xff, 0 | 2 | 4 | 6 | 8));
            let outputs = x86_cpu::RealModeDataSegmentOutputs {
                ds: (ds_returned || regs.ds != data_segments_before.0).then_some(regs.ds),
                es: (es_returned || regs.es != data_segments_before.1).then_some(regs.es),
                fs: (regs.fs != data_segments_before.2).then_some(regs.fs),
                gs: (regs.gs != data_segments_before.3).then_some(regs.gs),
            };
            if outputs != x86_cpu::RealModeDataSegmentOutputs::default() {
                self.cpu
                    .set_real_mode_data_segment_outputs(outputs)
                    .map_err(|error| {
                        RuntimeError::with_source(
                            Kind::InternalInvariant,
                            "publish firmware data-segment outputs",
                            error,
                        )
                    })?;
            }
        }
        // The registered ROM instruction is IRET. Copy status results to its
        // saved FLAGS word while preserving the caller's IF/TF/control bits.
        {
            let writer = self.cpu.regs.clone();
            let mut memory = GuestMemoryWriteObserver::new(
                self.memory.bus(),
                self.memory_write_watch.as_mut(),
                self.instructions,
                &writer,
                GuestWriteBoundary::DosInterrupt,
            );
            store_service_return_flags(&mut memory, &self.cpu.regs)?;
        }
        if let Some((instruction_count, before)) = dos_service_before.as_ref() {
            let after = self.cpu.regs.clone();
            host.observe_dos_service(*instruction_count, before, &after);
        }
        Ok(DosAction::Continue)
    }

    /// The caller validates its mode-specific return frame before entering.
    /// Both modes use the actual CPU registers for BIOS writes and host input.
    pub(crate) fn dispatch_bios_device(
        &mut self,
        number: u8,
        request: (u16, u16, u16, u16),
        host: &mut impl RuntimeHost,
    ) -> Result<(), RuntimeError> {
        let keyboard_peek = number == 0x16 && matches!(self.cpu.regs.ah(), 0x01 | 0x11);
        loop {
            let writer = self.cpu.regs.clone();
            let mut memory = GuestMemoryWriteObserver::new(
                self.memory.bus(),
                self.memory_write_watch.as_mut(),
                self.instructions,
                &writer,
                GuestWriteBoundary::BiosDeviceService,
            );
            let response = self
                .devices
                .dispatch_interrupt(
                    number,
                    &mut self.cpu.regs,
                    &mut memory,
                    host.epoch_seconds(),
                )
                .map_err(|error| service_context(runtime_error(error), number, request))?;
            let mut await_key = false;
            for action in response.actions {
                match action {
                    DeviceAction::RenderText(screen) => {
                        host.render_text(&screen)?;
                        self.rendered_video_version = screen.version;
                    }
                    DeviceAction::AwaitKeyboard => await_key = true,
                    DeviceAction::SetHostMousePosition { x, y } => host.set_mouse_position(x, y)?,
                }
            }
            if !await_key && !(keyboard_peek && self.cpu.regs.eflags & (1 << 6) != 0) {
                break;
            }
            // A legacy read/peek can discard enhanced-only keys before it
            // reaches the empty ring. Only then may we consume host input.
            if !self
                .devices
                .can_accept_host_key(&mut memory)
                .map_err(|error| service_context(runtime_error(error), number, request))?
            {
                if await_key {
                    return Err(RuntimeError::new(
                        Kind::CompatibilityGap,
                        "blocking BIOS input needs an external change to a keyboard ring with no usable slot",
                    ));
                }
                break;
            }
            let key = if let Some(key) = host.try_read_bios_key()? {
                key
            } else if await_key {
                self.flush_video(host)?;
                host.read_bios_key()?
            } else {
                break;
            };
            self.enqueue_bios_key(key)?;
            // AX is unspecified after an empty peek. Restore the caller's
            // function before BIOS dispatches the newly published key.
            self.cpu.regs.set_ax(request.0);
        }
        Ok(())
    }

    pub(crate) fn call_xms(&mut self) -> Result<(), RuntimeError> {
        let prepared = if self.cpu.regs.ah() == 0x0b {
            let mut descriptor = [0; MoveRequest::BYTE_LEN];
            let address = real_address(self.cpu.regs.ds, self.cpu.regs.si());
            let request = self
                .memory
                .bus()
                .read(address, &mut descriptor)
                .map_err(XmsError::Memory)
                .and_then(|()| MoveRequest::decode(&descriptor));
            PreparedXmsCall::Move(request)
        } else {
            PreparedXmsCall::OtherFunction(self.cpu.regs.ah())
        };
        {
            let writer = self.cpu.regs.clone();
            let mut memory = GuestMemoryWriteObserver::new(
                &mut self.memory,
                self.memory_write_watch.as_mut(),
                self.instructions,
                &writer,
                GuestWriteBoundary::XmsService,
            );
            self.xms
                .handle_prepared_call(
                    OwnerId(u32::from(self.dos.psp_segment())),
                    &mut self.cpu.regs,
                    &mut memory,
                    prepared,
                )
                .map_err(runtime_error)?;
        }
        self.memory.set_a20_enabled(self.xms.a20_state().enabled)?;
        Ok(())
    }

    /// Both host reads run while guest instruction execution is suspended, so
    /// the verified empty ring still has a slot when the host returns a key.
    fn enqueue_bios_key(&mut self, key: devices::keyboard::KeyStroke) -> Result<(), RuntimeError> {
        let mut memory = GuestMemoryWriteObserver::new(
            self.memory.bus(),
            self.memory_write_watch.as_mut(),
            self.instructions,
            &self.cpu.regs,
            GuestWriteBoundary::BiosDeviceService,
        );
        if !self
            .devices
            .push_key_to_bda(key, &mut memory)
            .map_err(runtime_error)?
        {
            return Err(RuntimeError::new(
                Kind::InternalInvariant,
                "empty BIOS keyboard queue rejected host input",
            ));
        }
        Ok(())
    }
}

fn service_context(error: RuntimeError, number: u8, request: (u16, u16, u16, u16)) -> RuntimeError {
    error.with_context(format!(
        "INT {number:02X}h AX={:04X} BX={:04X} CX={:04X} DX={:04X}",
        request.0, request.1, request.2, request.3,
    ))
}

#[cfg(test)]
#[path = "bios_keyboard_service_tests.rs"]
mod keyboard_tests;
