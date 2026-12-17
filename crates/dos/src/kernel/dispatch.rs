use crate::caller_address_space::DosCallAddressSpace;
use crate::{DosAction, DosError, DosErrorCode, DosHost, DosHostError};
use guest_core::Registers;

use super::DosKernel;

impl DosKernel {
    pub(super) fn int21(
        &mut self,
        regs: &mut Registers,
        memory: &mut impl DosCallAddressSpace,
        host: &mut impl DosHost,
    ) -> Result<DosAction, DosError> {
        let ah = regs.ah();
        match ah {
            0x00 => Ok(DosAction::Exit(0)),
            0x01 => self.console_input(regs, host, true),
            0x02 => {
                let byte = regs.dl();
                self.console_output(regs, host, byte)
            }
            0x06 => self.direct_console_io(regs, host),
            0x07 => self.console_input(regs, host, false),
            0x08 => self.console_input(regs, host, false),
            0x09 => self.print_dollar_string(regs, memory, host),
            0x0a => self.buffered_input(regs, memory, host),
            0x0b => self.input_status(regs, host),
            0x0c => self.flush_and_input(regs, memory, host),
            0x0e => self.select_drive(regs, host),
            0x11 | 0x12 => self.fcb_search(regs, memory, host),
            0x13 | 0x17 => self.fcb_mutation(regs, memory, host),
            0x19 => {
                let drive = host.current_drive();
                if drive > 25 {
                    return Err(DosError::HostContractViolation(
                        "host returned an invalid current drive",
                    ));
                }
                regs.set_al(drive);
                Ok(DosAction::Continue)
            }
            0x1a => {
                self.set_caller_dta(memory, regs.ds, regs.dx())?;
                Ok(DosAction::Continue)
            }
            0x2f => {
                let (segment_or_selector, offset) = self.caller_dta_words(memory)?;
                regs.es = segment_or_selector;
                regs.set_bx(offset);
                Ok(DosAction::Continue)
            }
            0x2a | 0x2c => self.get_date_time(regs, host),
            0x29 => self.parse_fcb_name(regs, memory, host),
            0x30 => self.dos_version(regs, memory),
            0x31 => self.terminate_resident(regs, memory),
            0x33 => Ok(self.extended_version(regs)),
            0x25 => self.set_interrupt_vector(regs, memory),
            0x35 => self.get_interrupt_vector(regs, memory),
            0x36 => self.disk_space(regs, host),
            0x3c | 0x5b => self.create_file(regs, memory, host),
            0x5a => self.create_temporary_file(regs, memory, host),
            0x3d => self.open_file(regs, memory, host),
            0x6c => self.extended_open_file(regs, memory, host),
            0x3e => self.close_file(regs, host),
            0x3f => self.read_file(regs, memory, host),
            0x40 => self.write_file(regs, memory, host),
            0x41 => self.delete_file(regs, memory, host),
            0x42 => self.seek_file(regs, host),
            0x39 => self.create_directory(regs, memory, host),
            0x3a => self.remove_directory(regs, memory, host),
            0x3b => self.change_directory(regs, memory, host),
            0x38 => self.get_set_country_data(regs, memory, host),
            0x43 => self.file_attributes(regs, memory, host),
            0x44 => self.ioctl(regs, host),
            0x65 => self.extended_country_information(regs, memory, host),
            0x63 => self.extended_code_system(regs, memory, host),
            0x47 => self.get_current_directory(regs, memory, host),
            0x4e => self.find_first(regs, memory, host),
            0x4f => self.find_next(regs, memory, host),
            0x45 => self.duplicate_file(regs, host),
            0x46 => self.force_duplicate_file(regs, host),
            0x48 => self.allocate_memory(regs, memory),
            0x49 => self.free_memory(regs, memory),
            0x4a => self.resize_memory(regs, memory),
            0x4b => self.execute_program(regs, memory),
            0x4c => Ok(DosAction::Exit(regs.al())),
            0x56 => self.rename_file(regs, memory, host),
            0x57 => self.file_date_time(regs, host),
            0x59 => Ok(self.get_extended_error(regs)),
            0x60 => self.canonical_name(regs, memory, host),
            0x68 => self.commit_file(regs, host),
            0x71 => {
                // Win95 LFN callers, including DJGPP, probe for AX=7100h
                // with CF set before trying the short-name DOS services.
                self.failure(regs, DosHostError::new(DosErrorCode::InvalidFunction));
                regs.set_ax(0x7100);
                Ok(DosAction::Continue)
            }
            0x4d => {
                regs.set_ax(u16::from_le_bytes([
                    self.last_exit_code,
                    if self.last_exit_resident { 3 } else { 0 },
                ]));
                self.last_exit_code = 0;
                self.last_exit_resident = false;
                Ok(DosAction::Continue)
            }
            0x50 => {
                self.psp_segment = regs.bx();
                Ok(DosAction::Continue)
            }
            0x51 | 0x62 => {
                regs.set_bx(self.psp_segment);
                Ok(DosAction::Continue)
            }
            0x52 => self.list_of_lists(regs, memory, host),
            _ => {
                self.failure(regs, DosHostError::new(DosErrorCode::InvalidFunction));
                Ok(DosAction::Continue)
            }
        }
    }
}
