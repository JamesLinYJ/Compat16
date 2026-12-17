//! Win16 global atom requests translated to host-neutral names and buffers.

use guest_core::memory::Memory;
use win16_abi::{Win16AtomName, Win16OutputBuffer};

use super::Win16State;
use crate::{DiagnosticKind, RuntimeError, RuntimeHost, Win16HostAtomName};

/// String atoms start at `MAXINTATOM`. Values below this are integer atoms
/// or the invalid atom zero.
const FIRST_STRING_ATOM: u16 = 0xC000;

fn host_name(name: &Win16AtomName) -> Win16HostAtomName<'_> {
    match name {
        Win16AtomName::Integer(id) => Win16HostAtomName::Integer(*id),
        Win16AtomName::String(bytes) => Win16HostAtomName::String(bytes),
    }
}

impl Win16State {
    /// Win3.1 `GlobalDeleteAtom`: zero when a reference count is decremented,
    /// and the atom itself when it is not. Integer atoms have no count.
    pub(super) fn global_delete_atom(
        &mut self,
        atom: u16,
        host: &mut impl RuntimeHost,
    ) -> Result<u16, RuntimeError> {
        if atom < FIRST_STRING_ATOM {
            return Ok(0);
        }
        if self.is_registered_class_atom(atom) {
            return Ok(atom);
        }
        match host.win16_global_delete_atom(atom) {
            Ok(()) => Ok(0),
            Err(error) if error.kind() == DiagnosticKind::HostFailure => Ok(atom),
            Err(error) => Err(error),
        }
    }

    pub(super) fn global_add_atom(
        &mut self,
        name: Win16AtomName,
        host: &mut impl RuntimeHost,
    ) -> Result<u16, RuntimeError> {
        host.win16_global_add_atom(host_name(&name))
    }

    pub(super) fn global_find_atom(
        &self,
        name: Win16AtomName,
        host: &mut impl RuntimeHost,
    ) -> Result<u16, RuntimeError> {
        if let Win16AtomName::String(bytes) = &name {
            let lower = host.win16_ansi_lower_string(bytes)?;
            if let Some(class_atom) = self.registered_class_atom_by_lower_name(&lower) {
                // Windows uses distinct USER and global atom tables. Preserve a live
                // global atom's identity even when a guest class has the same name.
                return match host.win16_global_find_atom(host_name(&name)) {
                    Ok(0) => Ok(class_atom),
                    Err(error) if error.kind() == DiagnosticKind::CompatibilityGap => {
                        Ok(class_atom)
                    }
                    result => result,
                };
            }
        }
        host.win16_global_find_atom(host_name(&name))
    }

    pub(super) fn global_get_atom_name(
        &self,
        atom: u16,
        output_buffer: Option<Win16OutputBuffer>,
        memory: &mut Memory,
        host: &mut impl RuntimeHost,
    ) -> Result<u16, RuntimeError> {
        let Some(output_buffer) = output_buffer else {
            return Ok(0);
        };
        if output_buffer.capacity == 0 {
            return Ok(0);
        }
        let class_name = self.registered_class_name(atom);
        match host.win16_query_global_atom_name(atom, output_buffer.capacity) {
            Ok(Some((bytes, copied))) => {
                self.write_output(memory, output_buffer, &bytes)?;
                return Ok(copied);
            }
            Ok(None) => {}
            Err(error)
                if error.kind() == DiagnosticKind::CompatibilityGap && class_name.is_some() => {}
            Err(error) => return Err(error),
        }
        let Some(name) = class_name else {
            return Ok(0);
        };
        let (copied, bytes) = super::text::bounded_class_name(name, output_buffer.capacity, host)?;
        self.write_output(memory, output_buffer, &bytes)?;
        Ok(copied)
    }
}
