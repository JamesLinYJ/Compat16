//! Session-global Win16 atoms. Each explicit GlobalDeleteAtom releases one reference,
//! including references transferred between applications.

use runtime::{DiagnosticKind as Kind, RuntimeError, Win16HostAtomName};
use windows_sys::Win32::System::DataExchange::{
    GlobalAddAtomW, GlobalDeleteAtom, GlobalFindAtomW, GlobalGetAtomNameW,
};

use super::guest_text::GuestTextCodec;

const MAX_ATOM_NAME_BYTES: usize = 255;
const FIRST_STRING_ATOM: u16 = 0xC000;

fn call_name(
    codec: GuestTextCodec,
    name: Win16HostAtomName<'_>,
    call: unsafe extern "system" fn(*const u16) -> u16,
) -> Result<u16, RuntimeError> {
    match name {
        Win16HostAtomName::Integer(id) => {
            if !(1..FIRST_STRING_ATOM).contains(&id) {
                return Ok(0);
            }
            // SAFETY: MAKEINTATOM is the documented low-word integer
            // encoding. No Rust code dereferences the pseudo-pointer.
            Ok(unsafe { call(usize::from(id) as *const u16) })
        }
        Win16HostAtomName::String(bytes) => {
            if bytes.len() > MAX_ATOM_NAME_BYTES || bytes.contains(&0) {
                return Ok(0);
            }
            let wide = match codec.to_wide_z(bytes) {
                Ok(wide) => wide,
                Err(error) if guest_text_failure(&error) => return Ok(0),
                Err(error) => return Err(error),
            };
            // SAFETY: The converted name is an owned NUL-terminated UTF-16
            // string and remains live for the native atom-table call.
            Ok(unsafe { call(wide.as_ptr()) })
        }
    }
}

pub(super) fn add(codec: GuestTextCodec, name: Win16HostAtomName<'_>) -> Result<u16, RuntimeError> {
    call_name(codec, name, GlobalAddAtomW)
}

pub(super) fn find(
    codec: GuestTextCodec,
    name: Win16HostAtomName<'_>,
) -> Result<u16, RuntimeError> {
    call_name(codec, name, GlobalFindAtomW)
}

pub(super) fn delete(atom: u16) -> Result<(), RuntimeError> {
    // SAFETY: GlobalDeleteAtom accepts integer and string atom values. A
    // zero result is its documented return regardless of success.
    (crate::windows::win32_safe::set_last_error(0));
    unsafe { GlobalDeleteAtom(atom) };
    // The documented ATOM return is always zero. Resource retirement
    // needs the actual deletion outcome, independent of the guest return.
    let error = crate::windows::win32_safe::last_error();
    if error != 0 {
        return Err(RuntimeError::with_source(
            Kind::HostFailure,
            "delete Windows global atom",
            std::io::Error::from_raw_os_error(error as i32),
        ));
    }
    Ok(())
}

pub(super) fn query_name(
    codec: GuestTextCodec,
    atom: u16,
    capacity: u16,
) -> Result<Option<(Vec<u8>, u16)>, RuntimeError> {
    if capacity == 0 {
        return Ok(None);
    }
    let mut wide = Vec::new();
    wide.try_reserve_exact(MAX_ATOM_NAME_BYTES + 1)
        .map_err(|error| {
            RuntimeError::with_source(
                Kind::ResourceExhausted,
                "allocate Win16 atom name output",
                error,
            )
        })?;
    wide.resize(MAX_ATOM_NAME_BYTES + 1, 0);
    // Win16 reports a truncated name's copied length, while Win32
    // reports zero for a short caller buffer. Read the full atom name,
    // then apply the Win16 buffer contract at the guest boundary.
    // SAFETY: `wide` is writable for 256 UTF-16 units and stays live.
    let full_length =
        unsafe { GlobalGetAtomNameW(atom, wide.as_mut_ptr(), (MAX_ATOM_NAME_BYTES + 1) as i32) };
    if full_length == 0 {
        return Ok(None);
    }
    let full_length = usize::try_from(full_length).map_err(|_| {
        RuntimeError::new(
            Kind::InternalInvariant,
            "Windows returned an invalid atom name length",
        )
    })?;
    if full_length >= wide.len() {
        return Err(RuntimeError::new(
            Kind::InternalInvariant,
            "Windows atom name exceeded the native buffer",
        ));
    }
    encode_found_name(codec, &wide[..full_length], capacity).map(Some)
}

fn encode_found_name(
    codec: GuestTextCodec,
    wide: &[u16],
    capacity: u16,
) -> Result<(Vec<u8>, u16), RuntimeError> {
    let guest_capacity = usize::from(capacity)
        .saturating_sub(1)
        .min(MAX_ATOM_NAME_BYTES);
    let output = match codec.encode_from_utf16_bounded(wide, guest_capacity) {
        Ok(output) => output,
        Err(error) if guest_text_failure(&error) => return Ok((Vec::new(), 0)),
        Err(error) => return Err(error),
    };
    let copied = u16::try_from(output.bytes.len()).map_err(|error| {
        RuntimeError::with_source(
            Kind::InternalInvariant,
            "Win16 atom name length exceeds WORD",
            error,
        )
    })?;
    let mut bytes = output.bytes;
    bytes.try_reserve(1).map_err(|error| {
        RuntimeError::with_source(
            Kind::ResourceExhausted,
            "terminate Win16 atom name output",
            error,
        )
    })?;
    bytes.push(0);
    Ok((bytes, copied))
}

fn guest_text_failure(error: &RuntimeError) -> bool {
    matches!(error.kind(), Kind::HostFailure | Kind::InvalidInput)
}

#[cfg(test)]
#[path = "win16_global_atom_tests.rs"]
mod tests;
