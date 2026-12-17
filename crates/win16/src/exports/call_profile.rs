//! Stack argument decoding for KERNEL profile string and integer exports.

use super::super::Win16ExportId;
use super::super::request::Win16ApiRequest;
use super::call_helpers::{
    checked_output_buffer, dword_argument, read_far_bytes, read_nullable_far_string, word_argument,
};
use crate::{SelectorTable, Win16Error};
use guest_core::GuestMemory;

pub(super) fn decode(
    export: Win16ExportId,
    arguments: &[crate::Win16Argument],
    selectors: &SelectorTable,
    memory: &impl GuestMemory,
) -> Result<Win16ApiRequest, Win16Error> {
    Ok(match export {
        Win16ExportId::KernelGetPrivateProfileInt => {
            Win16ApiRequest::Kernel(super::Win16KernelRequest::Profiles(
                super::Win16KernelProfilesRequest::GetPrivateProfileInt {
                    section: read_nullable_far_string(
                        dword_argument(arguments, 0)?,
                        selectors,
                        memory,
                    )?,
                    key: read_nullable_far_string(
                        dword_argument(arguments, 1)?,
                        selectors,
                        memory,
                    )?,
                    default_value: word_argument(arguments, 2)? as i16,
                    filename: read_nullable_far_string(
                        dword_argument(arguments, 3)?,
                        selectors,
                        memory,
                    )?,
                },
            ))
        }
        Win16ExportId::KernelGetPrivateProfileString => {
            Win16ApiRequest::Kernel(super::Win16KernelRequest::Profiles(
                super::Win16KernelProfilesRequest::GetPrivateProfileString {
                    section: read_nullable_far_string(
                        dword_argument(arguments, 0)?,
                        selectors,
                        memory,
                    )?,
                    key: read_nullable_far_string(
                        dword_argument(arguments, 1)?,
                        selectors,
                        memory,
                    )?,
                    default_value: read_nullable_far_string(
                        dword_argument(arguments, 2)?,
                        selectors,
                        memory,
                    )?,
                    output_buffer: signed_profile_buffer(
                        dword_argument(arguments, 3)?,
                        word_argument(arguments, 4)?,
                        selectors,
                        memory,
                    )?,
                    filename: read_nullable_far_string(
                        dword_argument(arguments, 5)?,
                        selectors,
                        memory,
                    )?,
                },
            ))
        }
        Win16ExportId::KernelGetProfileString => {
            Win16ApiRequest::Kernel(super::Win16KernelRequest::Profiles(
                super::Win16KernelProfilesRequest::GetProfileString {
                    section: read_nullable_far_string(
                        dword_argument(arguments, 0)?,
                        selectors,
                        memory,
                    )?,
                    key: read_nullable_far_string(
                        dword_argument(arguments, 1)?,
                        selectors,
                        memory,
                    )?,
                    default_value: read_nullable_far_string(
                        dword_argument(arguments, 2)?,
                        selectors,
                        memory,
                    )?,
                    output_buffer: signed_profile_buffer(
                        dword_argument(arguments, 3)?,
                        word_argument(arguments, 4)?,
                        selectors,
                        memory,
                    )?,
                },
            ))
        }
        Win16ExportId::KernelWritePrivateProfileString => {
            Win16ApiRequest::Kernel(super::Win16KernelRequest::Profiles(
                super::Win16KernelProfilesRequest::WritePrivateProfileString {
                    section: read_nullable_far_string(
                        dword_argument(arguments, 0)?,
                        selectors,
                        memory,
                    )?,
                    key: read_nullable_far_string(
                        dword_argument(arguments, 1)?,
                        selectors,
                        memory,
                    )?,
                    value: read_nullable_far_string(
                        dword_argument(arguments, 2)?,
                        selectors,
                        memory,
                    )?,
                    filename: read_nullable_far_string(
                        dword_argument(arguments, 3)?,
                        selectors,
                        memory,
                    )?,
                },
            ))
        }
        Win16ExportId::KernelWritePrivateProfileStruct => {
            let key = read_nullable_far_string(dword_argument(arguments, 1)?, selectors, memory)?;
            let data_far = dword_argument(arguments, 2)?;
            let data_size = word_argument(arguments, 3)?;
            // A null key deletes or is ignored by the profile API. Do not
            // require a readable payload for that call. A null data pointer
            // is forwarded as a null structure.
            let data = if key.is_none() || data_far == 0 {
                None
            } else {
                Some(read_far_bytes(
                    data_far,
                    usize::from(data_size),
                    selectors,
                    memory,
                )?)
            };
            Win16ApiRequest::Kernel(super::Win16KernelRequest::Profiles(
                super::Win16KernelProfilesRequest::WritePrivateProfileStruct {
                    section: read_nullable_far_string(
                        dword_argument(arguments, 0)?,
                        selectors,
                        memory,
                    )?,
                    key,
                    data,
                    data_size,
                    filename: read_nullable_far_string(
                        dword_argument(arguments, 4)?,
                        selectors,
                        memory,
                    )?,
                },
            ))
        }
        Win16ExportId::KernelGetPrivateProfileStruct => {
            Win16ApiRequest::Kernel(super::Win16KernelRequest::Profiles(
                super::Win16KernelProfilesRequest::GetPrivateProfileStruct {
                    section: read_nullable_far_string(
                        dword_argument(arguments, 0)?,
                        selectors,
                        memory,
                    )?,
                    key: read_nullable_far_string(
                        dword_argument(arguments, 1)?,
                        selectors,
                        memory,
                    )?,
                    output: dword_argument(arguments, 2)?,
                    capacity: word_argument(arguments, 3)?,
                    filename: read_nullable_far_string(
                        dword_argument(arguments, 4)?,
                        selectors,
                        memory,
                    )?,
                },
            ))
        }
        Win16ExportId::KernelGetProfileInt => Win16ApiRequest::Kernel(
            super::Win16KernelRequest::Profiles(super::Win16KernelProfilesRequest::GetProfileInt {
                section: read_nullable_far_string(
                    dword_argument(arguments, 0)?,
                    selectors,
                    memory,
                )?,
                key: read_nullable_far_string(dword_argument(arguments, 1)?, selectors, memory)?,
                default_value: word_argument(arguments, 2)? as i16,
            }),
        ),
        _ => return Err(Win16Error::InvalidRange),
    })
}

/// `cbReturnBuffer` is a signed int. A non-positive size copies no bytes and
/// does not read the guest pointer, so the caller's buffer stays unchanged.
fn signed_profile_buffer(
    far: u32,
    capacity: u16,
    selectors: &SelectorTable,
    memory: &impl GuestMemory,
) -> Result<Option<crate::Win16OutputBuffer>, Win16Error> {
    let signed = capacity as i16;
    if signed <= 0 {
        return Ok(None);
    }
    checked_output_buffer(far, signed as u16, selectors, memory).map(Some)
}
