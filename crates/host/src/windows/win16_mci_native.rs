//! Native WinMM MCI calls. All pointers here refer to call-local owned storage
//! or the owner thread's hidden notification HWND; guest pointers never cross.

use std::ffi::c_void;
use std::ptr;

use runtime::{
    DiagnosticKind as Kind, RuntimeError, Win16HostMciCall, Win16HostMciOutput,
    Win16HostMciQuiescenceEvidence, Win16HostMciResult, Win16HostMciStep,
    Win16HostMciYieldRegistration, Win16MciCommandSyntaxError, Win16MciCommandToken,
    parse_win16_mci_command,
};
use windows_sys::Win32::Foundation::{HANDLE, HWND};
use windows_sys::Win32::Media::Multimedia::*;

use super::{MciNativeContext, WorkerThreadState, worker_loop::mci_yield_proc};
use crate::windows::guest_text::GuestTextCodec;

const MCIERR_UNSUPPORTED_FUNCTION_VALUE: u32 = 274;
const MCIERR_DUPLICATE_ALIAS_VALUE: u32 = MCIERR_DUPLICATE_ALIAS;

#[path = "win16_mci_native_command.rs"]
mod command;
#[path = "win16_mci_native_error_string.rs"]
mod error_string;
#[path = "win16_mci_native_open.rs"]
mod open;
#[path = "win16_mci_native_retirement.rs"]
mod retirement;
#[path = "win16_mci_native_string_notify.rs"]
mod string_notify;
#[cfg(test)]
#[path = "win16_mci_native_text_tests.rs"]
mod text_tests;
#[path = "win16_mci_native_yield.rs"]
mod yield_source;

// Keep helpers local except the exact preflight used by the worker quiescer.
use retirement::{
    bind_open_notification, device_lookup, disable_yield_sources_for_close, query_device_type,
};
pub(super) use retirement::{classify_mci_cleanup, ensure_no_active_yields_for_close};
pub(super) use yield_source::disable_yield_registration;

pub(super) fn execute(
    context: MciNativeContext,
    call: Win16HostMciCall,
) -> Result<Win16HostMciStep, RuntimeError> {
    let result = match call {
        Win16HostMciCall::SendCommand {
            target,
            message,
            flags,
            parameters,
            notify_target,
        } => command::send_command(&context, target, message, flags, parameters, notify_target)?,
        Win16HostMciCall::SendString {
            command,
            output_capacity,
            callback_target,
            resolved_device,
        } => send_string(
            &context,
            &command,
            output_capacity,
            callback_target,
            resolved_device,
        )?,
        Win16HostMciCall::GetDeviceId { name } => {
            let name = wide_terminated(context.state.text_codec, &name)?;
            // SAFETY: `name` is owned and UTF-16 NUL-terminated for this call.
            let native = unsafe { mciGetDeviceIDW(name.as_ptr()) };
            device_lookup(&context, native)?
        }
        Win16HostMciCall::GetDeviceIdFromElement {
            element_id,
            device_type,
        } => {
            let device_type = wide_terminated(context.state.text_codec, &device_type)?;
            // SAFETY: The UTF-16 NUL-terminated device-type string remains alive for the call.
            let native = unsafe { mciGetDeviceIDFromElementIDW(element_id, device_type.as_ptr()) };
            device_lookup(&context, native)?
        }
        Win16HostMciCall::GetErrorString { error, capacity } => {
            error_string::get_error_string(error, capacity, context.state.text_codec)?
        }
        Win16HostMciCall::SetDriverData { device: _, data: _ }
        | Win16HostMciCall::GetDriverData { device: _ } => {
            // The Win16 contract is a DWORD, while the modern native API uses
            // a pointer-sized driver-private slot. Without a target driver ABI
            // proof, neither direction can safely alias or truncate that slot.
            unsupported(MCIERR_UNSUPPORTED_FUNCTION_VALUE)
        }
        Win16HostMciCall::DriverYield { device } => {
            let (native, _) = context.state.native_id(device)?;
            Win16HostMciResult {
                return_value: 0,
                // SAFETY: The pointers in this block are caller-owned host addresses that stay live for the synchronous operation. They are not guest addresses.
                output: Win16HostMciOutput::Scalar(unsafe { mciDriverYield(native) }),
            }
        }
        Win16HostMciCall::DriverNotify {
            device,
            target,
            status,
        } => {
            let (native, _) = context.state.native_id(device)?;
            let id = retirement::reserve_device_notification(&context, native, device, target)?;
            let ok =
                // SAFETY: The pointers in this block are caller-owned host addresses that stay live for the synchronous operation. They are not guest addresses.
                unsafe { mciDriverNotify(context.state.sink as HANDLE, native, u32::from(status)) }
                    != 0;
            if !ok {
                cancel_notification(&context, id);
            }
            Win16HostMciResult {
                return_value: u32::from(ok),
                output: Win16HostMciOutput::None,
            }
        }
        Win16HostMciCall::SetYieldProc {
            device,
            enabled,
            data,
        } => {
            let (native, _) = context.state.native_id(device)?;
            let (ok, installed, registration) = if enabled {
                let registration = match context.state.current_yield_registration(device) {
                    Some(registration) => registration,
                    None => context.state.reserve_yield_registration(device)?,
                };
                // SAFETY: `Some` uses caller-owned borrows that stay live for this synchronous call. Invalid handles return the API's failure code, and no guest address is passed.
                let ok = unsafe { mciSetYieldProc(native, Some(mci_yield_proc), data) } != 0;
                if ok {
                    context
                        .state
                        .publish_yield_registration(device, registration);
                }
                (ok, ok, if ok { Some(registration) } else { None })
            } else {
                let registration = context.state.current_yield_registration(device);
                if let Some(registration) = registration {
                    match yield_source::disable_yield_registration(
                        &context.state,
                        Win16HostMciYieldRegistration {
                            device,
                            registration,
                        },
                    )? {
                        Win16HostMciQuiescenceEvidence::YieldSourceDisabled {
                            set_result,
                            observed_installed,
                            ..
                        } => (
                            set_result != 0 && !observed_installed,
                            observed_installed,
                            None,
                        ),
                        _ => unreachable!("MCI yield disable returns source-phase evidence"),
                    }
                } else {
                    let mut current_data = 0_u32;
                    // SAFETY: The pointers in this block are caller-owned host addresses that stay live for the synchronous operation. They are not guest addresses.
                    match unsafe { mciGetYieldProc(native, &mut current_data) } {
                        Some(proc) if proc as usize == mci_yield_proc as *const () as usize => {
                            return Err(RuntimeError::new(
                                Kind::CompatibilityGap,
                                format!(
                                    "MCI device {}:{} exposes the runtime yield thunk without its exact registration identity",
                                    device.token, device.generation
                                ),
                            ));
                        }
                        _ => {}
                    }
                    // SAFETY: The pointers in this block are caller-owned host addresses that stay live for the synchronous operation. They are not guest addresses.
                    let ok = unsafe { mciSetYieldProc(native, None, data) } != 0;
                    (ok, false, None)
                }
            };
            Win16HostMciResult {
                return_value: u32::from(ok),
                output: Win16HostMciOutput::YieldProc {
                    installed,
                    data,
                    registration,
                },
            }
        }
        Win16HostMciCall::GetYieldProc { device } => {
            let (native, _) = context.state.native_id(device)?;
            let mut data = 0_u32;
            // SAFETY: The pointers in this block are caller-owned host addresses that stay live for the synchronous operation. They are not guest addresses.
            let proc = unsafe { mciGetYieldProc(native, &mut data) };
            let registration = context.state.current_yield_registration(device);
            let installed = proc.map(|value| value as usize)
                == Some(mci_yield_proc as *const () as usize)
                && registration.is_some();
            Win16HostMciResult {
                return_value: 0,
                output: Win16HostMciOutput::YieldProc {
                    installed,
                    data,
                    registration: if installed { registration } else { None },
                },
            }
        }
        Win16HostMciCall::CloseDevice { device } => {
            let (native, _) = context.state.native_id(device)?;
            disable_yield_sources_for_close(&context.state, Some(device))?;
            let code = close_native_device(native, context.state.sink);
            if code == 0 {
                context.state.retire_device(device)?;
            }
            Win16HostMciResult {
                return_value: code,
                output: Win16HostMciOutput::None,
            }
        }
    };
    Ok(Win16HostMciStep::Complete(result))
}

fn send_string(
    context: &MciNativeContext,
    command: &[u8],
    capacity: Option<u32>,
    target: Option<runtime::Win16HostWindow>,
    resolved_device: Option<runtime::Win16HostMciDevice>,
) -> Result<Win16HostMciResult, RuntimeError> {
    // The guest command names the id string OPEN published. WinMM still
    // addresses the device by its native id.
    let (command, resolved) = match resolved_device {
        Some(device) => {
            let (native_id, _) = context.state.native_id(device)?;
            (
                rewrite_guest_device_token(command, native_id)?,
                Some((native_id, device)),
            )
        }
        None => (owned_bytes(command)?, None),
    };
    let command = command.as_slice();
    let action = analyze_string_action(context, command, resolved)?;
    let open_alias_z = match &action {
        MciStringAction::Open(Some(alias)) => {
            // Allocate and validate the exact alias lookup string before OPEN
            // can create a native device. This leaves no post-side-effect
            // allocation needed to recover its owner identity.
            let terminated_alias = wide_terminated(context.state.text_codec, alias)?;
            // SAFETY: mciGetDeviceIDW reads a caller-owned device name.
            let existing = unsafe { mciGetDeviceIDW(terminated_alias.as_ptr()) };
            if existing != 0 {
                return Ok(Win16HostMciResult {
                    return_value: MCIERR_DUPLICATE_ALIAS_VALUE,
                    output: Win16HostMciOutput::StringCommand {
                        bytes: zeroed_buffer(capacity)?,
                        opened: None,
                        closed: None,
                        closed_all: false,
                        unsupported_owner: false,
                    },
                });
            }
            Some(terminated_alias)
        }
        _ => None,
    };
    let open_source_id = if matches!(&action, MciStringAction::Open(_)) {
        Some(context.state.reserve_device_slot()?)
    } else {
        None
    };
    let Some(requests_notify) = string_notify::has_unquoted_notify_token(command)? else {
        // An unrecognized command grammar plus an unquoted `notify` token is
        // ambiguous between a driver-specific string value and MCI_NOTIFY.
        // Do not forward it with a guessed callback route.
        return Ok(unsupported(MCIERR_UNSUPPORTED_FUNCTION_VALUE));
    };
    // A notify token with a null callback window still runs. Windows returns
    // success for "pause <device> notify" when hwndCallback is null.
    let notify = requests_notify;
    let (native_for_route, device_for_route, allow_new_device) = match &action {
        MciStringAction::Open(_) => (None, None, true),
        MciStringAction::Close { native, device } => (*native, *device, false),
        MciStringAction::CloseAll => (None, None, false),
        MciStringAction::Other => {
            if let Some((native, device)) = resolved.filter(|_| notify) {
                (Some(native), Some(device), false)
            } else {
                let native = if notify {
                    string_device_id(command, context.state.text_codec)?
                } else {
                    None
                };
                let device = native.and_then(|native| context.state.existing_identity(native));
                (native, device, false)
            }
        }
    };
    let notification_source_id = retirement::string_notification_source_id(
        &context,
        notify,
        allow_new_device,
        open_source_id,
        device_for_route,
    )?;
    let sysinfo = command
        .split(|byte| byte.is_ascii_whitespace())
        .find(|token| !token.is_empty())
        .is_some_and(|token| token.eq_ignore_ascii_case(b"sysinfo"));
    let command = wide_terminated(context.state.text_codec, command)?;
    let guest_units = wide_capacity(capacity)?;
    // OPEN with no alias returns its device id in the string. Keep a private
    // buffer large enough to read that id when the guest buffer is null.
    let capture_units = if matches!(action, MciStringAction::Open(None)) {
        guest_units.max(16)
    } else {
        guest_units
    };
    let mut output = zeroed_wide_buffer(capture_units)?;
    let native_output_capacity = u32::try_from(output.len()).map_err(|error| {
        RuntimeError::with_source(
            Kind::ResourceExhausted,
            "MCI string output capacity exceeds the Windows API width",
            error,
        )
    })?;
    let notification = if let (true, Some(target)) = (
        notify && (allow_new_device || notification_source_id.is_some()),
        target,
    ) {
        Some(reserve_notification(
            context,
            native_for_route,
            device_for_route,
            target,
            allow_new_device,
            notification_source_id,
        )?)
    } else {
        None
    };
    let callback: HWND = if notification.is_some() {
        context.state.sink
    } else {
        ptr::null_mut()
    };
    let close_preflight = match &action {
        MciStringAction::Close {
            device: Some(device),
            ..
        } => disable_yield_sources_for_close(&context.state, Some(*device)),
        MciStringAction::CloseAll => disable_yield_sources_for_close(&context.state, None),
        _ => Ok(()),
    };
    if let Err(primary) = close_preflight {
        // The native string was not submitted; cancel only its exact reserved route.
        if let Some(id) = notification {
            cancel_notification(context, id);
        }
        return Err(primary);
    }
    let output_pointer = if output.is_empty() {
        ptr::null_mut()
    } else {
        output.as_mut_ptr()
    };
    // SAFETY: mciSendStringW reads a caller-owned command and writes a caller-owned buffer.
    let mut code = unsafe {
        mciSendStringW(
            command.as_ptr(),
            output_pointer,
            native_output_capacity,
            callback,
        )
    };
    let unaliased_native_id = if code == 0 && matches!(action, MciStringAction::Open(None)) {
        match decimal_device_id(&output) {
            Some(native_id) => Some(native_id),
            None => {
                if let Some(id) = notification {
                    quarantine_unbound_open_notification(context, id);
                }
                return Err(RuntimeError::new(
                    Kind::HostFailure,
                    "MCI string OPEN succeeded without a decimal device id in its return string",
                ));
            }
        }
    } else {
        None
    };
    let output = guest_output_projection(context.state.text_codec, &output, capacity).map(
        |(bytes, truncated)| {
            if code == 0 && sysinfo && truncated {
                code = MCIERR_PARAM_OVERFLOW;
            }
            bytes
        },
    );
    if code != 0 {
        if let Some(id) = notification {
            cancel_notification(context, id);
        }
    }
    let mut opened = None;
    let mut closed = None;
    let mut closed_all = false;
    if code == 0 {
        match action {
            MciStringAction::Open(alias) => {
                let native_id = if let Some(native_id) = unaliased_native_id {
                    native_id
                } else {
                    let alias_z = open_alias_z.as_deref().ok_or_else(|| {
                        RuntimeError::new(
                            Kind::InternalInvariant,
                            "MCI string OPEN lost its preallocated alias lookup string",
                        )
                    })?;
                    // SAFETY: mciGetDeviceIDW reads a caller-owned device name.
                    unsafe { mciGetDeviceIDW(alias_z.as_ptr()) }
                };
                if native_id == 0 || native_id == u32::MAX {
                    let primary = RuntimeError::new(
                        Kind::HostFailure,
                        "MCI string OPEN succeeded but mciGetDeviceID returned no alias identity",
                    );
                    if let Some(id) = notification {
                        quarantine_unbound_open_notification(context, id);
                    }
                    let cleanup = rollback_string_open(context, alias.as_deref(), native_id);
                    if cleanup.result == Some(0) && cleanup.failure.is_none() {
                        if let Some(id) = notification {
                            retire_failed_open_notification(context, id);
                        }
                        return Err(primary.with_context(
                            "MCI string OPEN alias lookup failed; native rollback close succeeded",
                        ));
                    }
                    return Err(RuntimeError::with_source(
                        classify_mci_cleanup(primary.kind(), cleanup_failure_kind(&cleanup)),
                        "MCI string OPEN succeeded but its explicit alias did not resolve to a host device identity",
                        MciStringOpenFailure { primary, cleanup },
                    ));
                }
                let device_type = query_device_type(native_id);
                match context
                    .state
                    .register_device(native_id, device_type, open_source_id)
                {
                    Ok(device) => {
                        if let Some(notification_id) = notification {
                            let binding = retirement::bind_open_notification(
                                &context,
                                notification_id,
                                native_id,
                                device,
                                open_source_id,
                            );
                            if let Err(primary) = binding {
                                quarantine_open_notification(
                                    context,
                                    notification_id,
                                    native_id,
                                    Some(device),
                                );
                                let close_result =
                                    close_native_device(native_id, context.state.sink);
                                if close_result == 0 {
                                    context.state.retire_device(device)?;
                                    retire_failed_open_notification(context, notification_id);
                                } else {
                                    context.state.retain_orphan_native_id(native_id);
                                    return Err(RuntimeError::with_source(
                                        classify_mci_cleanup(
                                            primary.kind(),
                                            Some(Kind::HostFailure),
                                        ),
                                        "MCI string OPEN notification binding failed and native rollback close also failed",
                                        MciStringRegistrationFailure {
                                            primary,
                                            cleanup: MciStringCloseOutcome {
                                                result: Some(close_result),
                                                failure: None,
                                            },
                                        },
                                    ));
                                }
                                return Err(primary.with_context(
                                    "MCI string OPEN notification binding failed; native rollback close succeeded",
                                ));
                            }
                        }
                        opened = Some((device, device_type));
                    }
                    Err(primary) => {
                        if let Some(id) = notification {
                            quarantine_open_notification(context, id, native_id, None);
                        }
                        let cleanup = rollback_string_open(context, alias.as_deref(), native_id);
                        if cleanup.result == Some(0) && cleanup.failure.is_none() {
                            if let Some(id) = notification {
                                retire_failed_open_notification(context, id);
                            }
                            return Err(primary.with_context(
                                "MCI string OPEN identity allocation failed; native rollback close succeeded",
                            ));
                        }
                        return Err(RuntimeError::with_source(
                            classify_mci_cleanup(primary.kind(), cleanup_failure_kind(&cleanup)),
                            "MCI string OPEN succeeded but its host identity could not be retained",
                            MciStringRegistrationFailure { primary, cleanup },
                        ));
                    }
                }
            }
            MciStringAction::Close { device, .. } => {
                if code == 0 {
                    if let Some(device) = device {
                        context.state.retire_device(device)?;
                        closed = Some(device);
                    }
                }
            }
            MciStringAction::CloseAll => {
                context.state.retire_all_devices()?;
                closed_all = true;
            }
            MciStringAction::Other => {}
        }
    }
    Ok(Win16HostMciResult {
        return_value: code,
        output: Win16HostMciOutput::StringCommand {
            bytes: output?,
            opened,
            closed,
            closed_all,
            unsupported_owner: false,
        },
    })
}

fn string_device_id(command: &[u8], codec: GuestTextCodec) -> Result<Option<u32>, RuntimeError> {
    let tokens = match parse_win16_mci_command(command)? {
        Ok(tokens) => tokens,
        Err(_) => return Ok(None),
    };
    let Some(device) = tokens.get(1) else {
        return Ok(None);
    };
    string_device_id_by_name(&device.bytes, codec)
}

fn string_device_id_by_name(
    name: &[u8],
    codec: GuestTextCodec,
) -> Result<Option<u32>, RuntimeError> {
    let owned = wide_terminated(codec, name)?;
    // SAFETY: the copied name is UTF-16 NUL-terminated and remains alive for the call.
    let native = unsafe { mciGetDeviceIDW(owned.as_ptr()) };
    Ok((native != 0 && native != u32::MAX).then_some(native))
}

fn owned_bytes(bytes: &[u8]) -> Result<Vec<u8>, RuntimeError> {
    let mut owned = Vec::new();
    owned.try_reserve_exact(bytes.len()).map_err(|error| {
        RuntimeError::with_source(Kind::ResourceExhausted, "copy MCI string token", error)
    })?;
    owned.extend_from_slice(bytes);
    Ok(owned)
}

enum MciStringAction {
    Open(Option<Vec<u8>>),
    Close {
        native: Option<u32>,
        device: Option<runtime::Win16HostMciDevice>,
    },
    CloseAll,
    Other,
}

fn analyze_string_action(
    context: &MciNativeContext,
    command: &[u8],
    resolved: Option<(u32, runtime::Win16HostMciDevice)>,
) -> Result<MciStringAction, RuntimeError> {
    let tokens = match parse_win16_mci_command(command)? {
        Ok(tokens) => tokens,
        Err(
            Win16MciCommandSyntaxError::NoClosingQuote
            | Win16MciCommandSyntaxError::ExtraCharacters,
        ) => {
            return Ok(MciStringAction::Other);
        }
    };
    let Some(verb) = tokens.first() else {
        return Ok(MciStringAction::Other);
    };
    if keyword(verb, b"open") {
        let mut alias = None;
        for index in 2..tokens.len() {
            if keyword(&tokens[index], b"alias") {
                let Some(name) = tokens.get(index + 1) else {
                    return Ok(MciStringAction::Open(None));
                };
                alias = Some(owned_bytes(&name.bytes)?);
                break;
            }
        }
        return Ok(MciStringAction::Open(alias));
    }
    if keyword(verb, b"close") {
        let Some(name) = tokens.get(1) else {
            return Ok(MciStringAction::Other);
        };
        if keyword(name, b"all") {
            return Ok(MciStringAction::CloseAll);
        }
        if let Some((native, device)) = resolved {
            return Ok(MciStringAction::Close {
                native: Some(native),
                device: Some(device),
            });
        }
        let native = string_device_id_by_name(&name.bytes, context.state.text_codec)?;
        let device = native.and_then(|native| context.state.existing_identity(native));
        return Ok(MciStringAction::Close { native, device });
    }
    Ok(MciStringAction::Other)
}

fn rewrite_guest_device_token(command: &[u8], native_id: u32) -> Result<Vec<u8>, RuntimeError> {
    let Some((start, end)) = second_unquoted_token_span(command) else {
        return Err(RuntimeError::new(
            Kind::InternalInvariant,
            "MCI string device token was not in the command",
        ));
    };
    let mut rewritten = Vec::new();
    let digits = decimal_len(native_id);
    rewritten
        .try_reserve_exact(command.len() - (end - start) + digits)
        .map_err(|error| {
            RuntimeError::with_source(
                Kind::ResourceExhausted,
                "rewrite the MCI string device token",
                error,
            )
        })?;
    rewritten.extend_from_slice(&command[..start]);
    append_decimal(&mut rewritten, native_id);
    rewritten.extend_from_slice(&command[end..]);
    Ok(rewritten)
}

fn decimal_len(value: u32) -> usize {
    if value == 0 {
        1
    } else {
        let mut length = 0;
        let mut value = value;
        while value > 0 {
            value /= 10;
            length += 1;
        }
        length
    }
}

fn append_decimal(out: &mut Vec<u8>, value: u32) {
    let start = out.len();
    let mut value = value;
    if value == 0 {
        out.push(b'0');
        return;
    }
    while value > 0 {
        out.push(b'0' + (value % 10) as u8);
        value /= 10;
    }
    out[start..].reverse();
}

fn second_unquoted_token_span(command: &[u8]) -> Option<(usize, usize)> {
    let mut cursor = skip_ascii_space(command, 0);
    cursor = skip_command_token(command, cursor)?;
    cursor = skip_ascii_space(command, cursor);
    if cursor >= command.len() || command[cursor] == b'"' {
        return None;
    }
    let start = cursor;
    while cursor < command.len() && !command[cursor].is_ascii_whitespace() {
        cursor += 1;
    }
    Some((start, cursor))
}

fn skip_ascii_space(command: &[u8], mut cursor: usize) -> usize {
    while command.get(cursor).is_some_and(u8::is_ascii_whitespace) {
        cursor += 1;
    }
    cursor
}

fn skip_command_token(command: &[u8], mut cursor: usize) -> Option<usize> {
    if cursor >= command.len() {
        return None;
    }
    if command[cursor] == b'"' {
        cursor += 1;
        while cursor < command.len() {
            if command[cursor] == b'"' {
                if command.get(cursor + 1) == Some(&b'"') {
                    cursor += 2;
                } else {
                    return Some(cursor + 1);
                }
            } else {
                cursor += 1;
            }
        }
        return None;
    }
    while command
        .get(cursor)
        .is_some_and(|byte| !byte.is_ascii_whitespace())
    {
        cursor += 1;
    }
    Some(cursor)
}

fn decimal_device_id(wide: &[u16]) -> Option<u32> {
    let end = wide
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(wide.len());
    let text = &wide[..end];
    if text.is_empty() {
        return None;
    }
    let mut value = 0_u32;
    for unit in text {
        let digit = u32::from(unit.checked_sub(u16::from(b'0'))?);
        if digit > 9 {
            return None;
        }
        value = value.checked_mul(10)?.checked_add(digit)?;
    }
    (value != 0 && value != u32::MAX).then_some(value)
}

fn rollback_string_open(
    context: &MciNativeContext,
    alias: Option<&[u8]>,
    native_id: u32,
) -> MciStringCloseOutcome {
    let Some(alias) = alias else {
        let code = close_native_device(native_id, context.state.sink);
        if code != 0 {
            context.state.retain_orphan_native_id(native_id);
        }
        return MciStringCloseOutcome {
            result: Some(code),
            failure: None,
        };
    };
    let retain = |bytes: &[u8]| -> Result<(), RuntimeError> {
        context.state.retain_orphan_alias(owned_bytes(bytes)?);
        Ok(())
    };
    match close_string_alias(alias, context.state.text_codec) {
        Ok(code) => {
            if code != 0 {
                if let Err(error) = retain(alias) {
                    return MciStringCloseOutcome {
                        result: Some(code),
                        failure: Some(error),
                    };
                }
            }
            MciStringCloseOutcome {
                result: Some(code),
                failure: None,
            }
        }
        Err(error) => {
            if let Err(retain_error) = retain(alias) {
                return MciStringCloseOutcome {
                    result: None,
                    failure: Some(retain_error),
                };
            }
            MciStringCloseOutcome {
                result: None,
                failure: Some(error),
            }
        }
    }
}

pub(super) fn close_string_alias(alias: &[u8], codec: GuestTextCodec) -> Result<u32, RuntimeError> {
    if alias.contains(&0) {
        return Err(RuntimeError::new(
            Kind::InvalidInput,
            "MCI rollback alias contains an embedded terminator",
        ));
    }
    let escaped_quotes = alias.iter().filter(|byte| **byte == b'"').count();
    let mut command = owned_bytes(b"close \"")?;
    command
        .try_reserve(alias.len().saturating_add(escaped_quotes).saturating_add(2))
        .map_err(|error| {
            RuntimeError::with_source(
                Kind::ResourceExhausted,
                "build MCI close rollback command",
                error,
            )
        })?;
    for &byte in alias {
        command.push(byte);
        if byte == b'"' {
            // The shared parser and MCI command grammar encode a quote inside
            // a quoted token as a doubled quote pair.
            command.push(byte);
        }
    }
    command.push(b'"');
    let command = wide_terminated(codec, &command)?;
    // SAFETY: this rollback command owns a complete UTF-16 NUL-terminated string.
    Ok(unsafe { mciSendStringW(command.as_ptr(), ptr::null_mut(), 0, ptr::null_mut()) })
}

fn keyword(token: &Win16MciCommandToken, value: &[u8]) -> bool {
    !token.quoted && token.bytes.eq_ignore_ascii_case(value)
}

pub(super) fn close_native_device(native: u32, _sink: HWND) -> u32 {
    // SAFETY: mciSendCommandW receives an integer device id. A null parameter pointer carries no record; a non-null record stays live for the call.
    unsafe { mciSendCommandW(native, MCI_CLOSE, 0, 0) }
}

fn reserve_notification(
    context: &MciNativeContext,
    native: Option<u32>,
    device: Option<runtime::Win16HostMciDevice>,
    target: runtime::Win16HostWindow,
    allow_new_device: bool,
    source_id: Option<u64>,
) -> Result<runtime::Win16HostMciNotificationId, RuntimeError> {
    // The guest target is stored in the route at decode time. The owner receives
    // only that opaque window identity; HWND remains this worker's hidden sink.
    context
        .state
        .notifications
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .reserve(native, device, target, allow_new_device, source_id)
}

fn cancel_notification(context: &MciNativeContext, id: runtime::Win16HostMciNotificationId) {
    context
        .state
        .notifications
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .cancel(id);
}

pub(super) fn quarantine_open_notification(
    context: &MciNativeContext,
    id: runtime::Win16HostMciNotificationId,
    native: u32,
    device: Option<runtime::Win16HostMciDevice>,
) {
    context
        .state
        .notifications
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .quarantine_open(id, native, device);
}

pub(super) fn retire_failed_open_notification(
    context: &MciNativeContext,
    id: runtime::Win16HostMciNotificationId,
) {
    context
        .state
        .notifications
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .retire_failed_open_callback(id);
}

pub(super) fn quarantine_unbound_open_notification(
    context: &MciNativeContext,
    id: runtime::Win16HostMciNotificationId,
) {
    context
        .state
        .notifications
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .quarantine_unbound_open(id);
}

#[path = "win16_mci_native_text.rs"]
mod text;
pub(super) use text::{
    guest_output_from_wide, guest_output_projection, wide_capacity, wide_terminated, zeroed_buffer,
    zeroed_wide_buffer,
};

#[derive(Debug)]
struct MciStringCloseOutcome {
    result: Option<u32>,
    failure: Option<RuntimeError>,
}

fn cleanup_failure_kind(cleanup: &MciStringCloseOutcome) -> Option<Kind> {
    cleanup
        .failure
        .as_ref()
        .map(RuntimeError::kind)
        .or_else(|| {
            cleanup
                .result
                .filter(|code| *code != 0)
                .map(|_| Kind::HostFailure)
        })
}

impl std::fmt::Display for MciStringCloseOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (self.result, &self.failure) {
            (Some(code), _) => write!(f, "rollback MCI close returned 0x{code:08X}"),
            (None, Some(error)) => write!(f, "rollback MCI close could not be issued: {error}"),
            (None, None) => f.write_str("rollback MCI close outcome is unavailable"),
        }
    }
}
impl std::error::Error for MciStringCloseOutcome {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.failure
            .as_ref()
            .map(|error| error as &(dyn std::error::Error + 'static))
    }
}

#[derive(Debug)]
struct MciStringOpenFailure {
    primary: RuntimeError,
    cleanup: MciStringCloseOutcome,
}
impl std::fmt::Display for MciStringOpenFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}; cleanup: {}", self.primary, self.cleanup)
    }
}
impl std::error::Error for MciStringOpenFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.primary)
    }
}

#[derive(Debug)]
struct MciStringRegistrationFailure {
    primary: RuntimeError,
    cleanup: MciStringCloseOutcome,
}
impl std::fmt::Display for MciStringRegistrationFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}; cleanup: {}", self.primary, self.cleanup)
    }
}
impl std::error::Error for MciStringRegistrationFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.primary)
    }
}

fn unsupported(code: u32) -> Win16HostMciResult {
    Win16HostMciResult {
        return_value: code,
        output: Win16HostMciOutput::None,
    }
}

#[cfg(test)]
mod guest_device_token_tests {
    use super::rewrite_guest_device_token;

    #[test]
    fn substitutes_the_native_id_for_the_published_guest_token() {
        let rewritten = rewrite_guest_device_token(b"play 1 notify", 15).unwrap();
        assert_eq!(rewritten, b"play 15 notify");
        let rewritten = rewrite_guest_device_token(b"status 10 mode", 3).unwrap();
        assert_eq!(rewritten, b"status 3 mode");
    }
}
