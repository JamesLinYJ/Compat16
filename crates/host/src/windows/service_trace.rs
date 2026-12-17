//! Bounded opt-in DOS, DPMI and display trace.

use runtime::GuestRegisters;
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;

const MAX_ROWS: usize = 4096;

pub(super) struct DosServiceTrace {
    file: File,
    rows: usize,
    display_rows: usize,
    last_display: Option<(&'static str, u16, u16)>,
}

impl DosServiceTrace {
    pub(super) fn create(path: &Path) -> io::Result<Self> {
        Ok(Self {
            file: File::create_new(path)?,
            rows: 0,
            display_rows: 0,
            last_display: None,
        })
    }

    pub(super) const fn is_full(&self) -> bool {
        self.rows >= MAX_ROWS
    }

    /// Record the first painted, nonuniform frames, never the guest's screen contents.
    pub(super) fn display(
        &mut self,
        mode: &'static str,
        width: u16,
        height: u16,
    ) -> io::Result<()> {
        let display = (mode, width, height);
        if self.display_rows < 32 && self.last_display != Some(display) {
            writeln!(self.file, "DISPLAY painted {mode} {width}x{height}")?;
            self.display_rows += 1;
            self.last_display = Some(display);
        }
        Ok(())
    }

    pub(super) fn dpmi(
        &mut self,
        count: u64,
        r: &GuestRegisters,
        result: &GuestRegisters,
        switched: bool,
    ) -> io::Result<()> {
        if self.is_full() {
            return Ok(());
        }
        self.rows += 1;
        writeln!(
            self.file,
            "#{count:012} INT31 request AX={:04X} EBX={:08X} ECX={:08X} EDX={:08X} ESI={:08X} EDI={:08X} ES={:04X} DS={:04X} {} AX={:04X} BX={:04X} CX={:04X} DX={:04X} SI={:04X} DI={:04X} CF={}",
            r.ax(),
            r.ebx,
            r.ecx,
            r.edx,
            r.esi,
            r.edi,
            r.es,
            r.ds,
            if switched { "real" } else { "return" },
            result.ax(),
            result.bx(),
            result.cx(),
            result.dx(),
            result.si(),
            result.di(),
            u8::from(result.carry())
        )
    }

    pub(super) fn record(
        &mut self,
        instruction_count: u64,
        before: &GuestRegisters,
        after: &GuestRegisters,
    ) -> io::Result<()> {
        if self.is_full() {
            return Ok(());
        }
        writeln!(
            self.file,
            "#{instruction_count:012} INT21 request AX={:04X} BX={:04X} CX={:04X} DX={:04X} DS={:04X} ES={:04X} SI={:04X} DI={:04X} return AX={:04X} BX={:04X} CX={:04X} DX={:04X} ES={:04X} FLAGS={:08X}",
            before.ax(),
            before.bx(),
            before.cx(),
            before.dx(),
            before.ds,
            before.es,
            before.si(),
            before.di(),
            after.ax(),
            after.bx(),
            after.cx(),
            after.dx(),
            after.es,
            after.eflags,
        )?;
        self.file.flush()?;
        self.rows += 1;
        Ok(())
    }
}
