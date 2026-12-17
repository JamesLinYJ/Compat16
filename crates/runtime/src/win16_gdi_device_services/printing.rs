//! GDI printing services used by the Win16 device request decoder.

use super::*;

impl Win16State {
    pub(super) fn reset_dc(
        &mut self,
        guest_dc: u16,
        devmode_far: u32,
        memory: &Memory,
        host: &mut impl RuntimeHost,
    ) -> Result<u32, RuntimeError> {
        let Some(dc) = self.guest_gdi.dc(guest_dc) else {
            return Ok(0);
        };
        let devmode =
            if devmode_far == 0 {
                None
            } else {
                let Some(mode) = self.decode_guest_devmode(devmode_far, memory)? else {
                    return Ok(0);
                };
                if !mode.has_mapped_fields() {
                    host.report_diagnostic(&Diagnostic::warning(Kind::CompatibilityGap,
                    "Win16 ResetDC selects fields without a verified native value conversion")
                    .with_context("Win16 GDI ResetDC"));
                    return Ok(0);
                }
                Some(mode)
            };
        match host.win16_gdi_device(Operation::ResetDc { dc, devmode })? {
            HostResult::Dc(Some(returned)) if returned == dc => Ok(u32::from(guest_dc)),
            HostResult::Dc(Some(_)) => Err(RuntimeError::new(
                Kind::InternalInvariant,
                "native ResetDC changed the opaque Win16 device-context identity",
            )),
            HostResult::Dc(None) => Ok(0),
            _ => Err(wrong_device_result("ResetDC")),
        }
    }

    pub(super) fn start_doc(
        &mut self,
        guest_dc: u16,
        doc_info: Option<DocInfo16>,
        host: &mut impl RuntimeHost,
    ) -> Result<u32, RuntimeError> {
        let Some(dc) = self.guest_gdi.dc(guest_dc) else {
            return Ok(SP_ERROR16);
        };
        let Some(info) = doc_info else {
            return Ok(SP_ERROR16);
        };
        match host.win16_gdi_device(Operation::StartDoc {
            dc,
            document_name: info.document_name,
            output: info.output,
        })? {
            HostResult::Count(value) => {
                if value <= 0 {
                    return Ok(SP_ERROR16);
                }
                self.guest_gdi.set_print_document_open(guest_dc, true);
                // A new job has no published band. Escape and the exported
                // StartDoc share this path, so a band left by the previous
                // job cannot eject the new page.
                self.guest_gdi.clear_next_band(guest_dc);
                // Win32 returns a job ID. The Windows 3.1 SDK (vol. 2, p. 914)
                // specifies a positive int for success and SP_ERROR for failure.
                Ok(value.min(i32::from(i16::MAX)) as u32)
            }
            _ => Err(wrong_device_result("StartDoc")),
        }
    }

    /// `AbortDoc` for a document `StartDoc` already opened. A DC with no open
    /// document is left unchanged.
    pub(in super::super) fn abort_print_document_if_open(
        &mut self,
        guest_dc: u16,
        host: &mut impl RuntimeHost,
    ) -> Result<(), RuntimeError> {
        if self.guest_gdi.print_document_open(guest_dc) {
            self.print(PrintOperation::AbortDocument, guest_dc, host)?;
        }
        Ok(())
    }

    pub(super) fn print(
        &mut self,
        operation: PrintOperation,
        guest_dc: u16,
        host: &mut impl RuntimeHost,
    ) -> Result<u32, RuntimeError> {
        let Some(dc) = self.guest_gdi.dc(guest_dc) else {
            return Ok(SP_ERROR16);
        };
        let operation = match operation {
            PrintOperation::EndDocument => Win16PrintOperation::EndDocument,
            PrintOperation::StartPage => Win16PrintOperation::StartPage,
            PrintOperation::EndPage => Win16PrintOperation::EndPage,
            PrintOperation::AbortDocument => Win16PrintOperation::AbortDocument,
        };
        match host.win16_gdi_device(Operation::Print { operation, dc })? {
            HostResult::Count(value) => {
                let status = spool_status(value);
                if positive_spool_status(status)
                    && matches!(
                        operation,
                        Win16PrintOperation::EndDocument | Win16PrintOperation::AbortDocument
                    )
                {
                    self.guest_gdi.set_print_document_open(guest_dc, false);
                    // Exported EndDoc and AbortDoc close the job here and do
                    // not pass through the Escape wrappers. Drop the band so
                    // the next document's first NEXTBAND publishes the page.
                    self.guest_gdi.clear_next_band(guest_dc);
                }
                Ok(status)
            }
            _ => Err(wrong_device_result("print lifecycle")),
        }
    }
}

/// StartDoc, EndDoc, StartPage, EndPage, and AbortDoc return a signed int.
/// `SP_ERROR` is -1. A host count outside that int is the same failure and
/// is not wrapped into a positive job id.
fn spool_status(value: i32) -> u32 {
    match i16::try_from(value) {
        Ok(status) => u32::from(status as u16),
        Err(_) => SP_ERROR16,
    }
}

fn positive_spool_status(status: u32) -> bool {
    i16::try_from(status).ok().is_some_and(|value| value > 0)
}
