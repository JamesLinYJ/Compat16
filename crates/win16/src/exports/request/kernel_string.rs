//! Typed KERNEL bounded string-copy requests.

use crate::{SelectorTable, Win16Argument, Win16Error};
use guest_core::GuestMemory;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Win16KernelStringRequest {
    Lstrcatn {
        destination: u32,
        source: u32,
        limit: u16,
    },
    Lstrcpyn {
        destination: u32,
        source: Vec<u8>,
        limit: u16,
    },
}

pub fn decode_kernel_string(
    ordinal: u16,
    arguments: &[Win16Argument],
    selectors: &SelectorTable,
    memory: &impl GuestMemory,
) -> Result<Option<Win16KernelStringRequest>, Win16Error> {
    if !matches!(ordinal, 352 | 353) {
        return Ok(None);
    }
    let destination = dword(arguments, 0)?;
    let source_pointer = dword(arguments, 1)?;
    let limit = word(arguments, 2)?;
    let request = if ordinal == 352 {
        // The readable source prefix depends on the destination's current length.
        Win16KernelStringRequest::Lstrcatn {
            destination,
            source: source_pointer,
            limit,
        }
    } else {
        let count = (limit as i16).max(1) as u16 - 1;
        let source = crate::strings::read_ansi_prefix(selectors, memory, source_pointer, count)?;
        Win16KernelStringRequest::Lstrcpyn {
            destination,
            source,
            limit,
        }
    };
    Ok(Some(request))
}

fn word(arguments: &[Win16Argument], index: usize) -> Result<u16, Win16Error> {
    match arguments.get(index) {
        Some(Win16Argument::Word(value)) => Ok(*value),
        _ => Err(Win16Error::InvalidRange),
    }
}

fn dword(arguments: &[Win16Argument], index: usize) -> Result<u32, Win16Error> {
    match arguments.get(index) {
        Some(Win16Argument::Dword(value)) => Ok(*value),
        _ => Err(Win16Error::InvalidRange),
    }
}

#[cfg(test)]
#[path = "kernel_string_tests.rs"]
mod tests;
