//! USER rectangle, icon, and text drawing guest argument decoding.

use super::super::request::Win16ApiRequest;
use super::{Win16ExportId, dword_argument, gdi_calls, read_far_string, word_argument};
use crate::window_geometry::Rect16;
use crate::{SelectorTable, Win16Argument, Win16Error};
use guest_core::GuestMemory;

pub(super) fn decode(
    export: Win16ExportId,
    arguments: &[Win16Argument],
    selectors: &SelectorTable,
    memory: &impl GuestMemory,
) -> Result<Win16ApiRequest, Win16Error> {
    match export {
        Win16ExportId::UserGrayString => Ok(Win16ApiRequest::User(
            super::Win16UserRequest::Drawing(super::Win16UserDrawingRequest::GrayString {
                dc: word_argument(arguments, 0)?,
                brush: word_argument(arguments, 1)?,
                procedure: dword_argument(arguments, 2)?,
                data: dword_argument(arguments, 3)?,
                count: word_argument(arguments, 4)? as i16,
                x: word_argument(arguments, 5)? as i16,
                y: word_argument(arguments, 6)? as i16,
                width: word_argument(arguments, 7)? as i16,
                height: word_argument(arguments, 8)? as i16,
            }),
        )),
        Win16ExportId::UserTabbedTextOut => {
            let count = word_argument(arguments, 4)? as i16;
            let tab_count = word_argument(arguments, 5)? as i16;
            let (text, tab_stops) = read_tabbed_text_input(
                dword_argument(arguments, 3)?,
                count,
                tab_count,
                dword_argument(arguments, 6)?,
                selectors,
                memory,
            )?;
            Ok(Win16ApiRequest::User(super::Win16UserRequest::Drawing(
                super::Win16UserDrawingRequest::TabbedTextOut {
                    dc: word_argument(arguments, 0)?,
                    x: word_argument(arguments, 1)? as i16,
                    y: word_argument(arguments, 2)? as i16,
                    text,
                    count,
                    tab_count,
                    tab_stops,
                    tab_origin: word_argument(arguments, 7)? as i16,
                },
            )))
        }
        Win16ExportId::UserGetTabbedTextExtent => {
            let count = word_argument(arguments, 2)? as i16;
            let tab_count = word_argument(arguments, 3)? as i16;
            let (text, tab_stops) = read_tabbed_text_input(
                dword_argument(arguments, 1)?,
                count,
                tab_count,
                dword_argument(arguments, 4)?,
                selectors,
                memory,
            )?;
            Ok(Win16ApiRequest::User(super::Win16UserRequest::Drawing(
                super::Win16UserDrawingRequest::GetTabbedTextExtent {
                    dc: word_argument(arguments, 0)?,
                    text,
                    count,
                    tab_count,
                    tab_stops,
                },
            )))
        }
        Win16ExportId::UserInvertRect => Ok(Win16ApiRequest::User(
            super::Win16UserRequest::Drawing(super::Win16UserDrawingRequest::InvertRect {
                dc: word_argument(arguments, 0)?,
                rect: read_optional_rect(dword_argument(arguments, 1)?, selectors, memory)?,
            }),
        )),
        Win16ExportId::UserFrameRect => Ok(Win16ApiRequest::User(
            super::Win16UserRequest::Drawing(super::Win16UserDrawingRequest::FrameRect {
                dc: word_argument(arguments, 0)?,
                rect: read_optional_rect(dword_argument(arguments, 1)?, selectors, memory)?,
                brush: word_argument(arguments, 2)?,
            }),
        )),
        Win16ExportId::UserDrawIcon => Ok(Win16ApiRequest::User(super::Win16UserRequest::Drawing(
            super::Win16UserDrawingRequest::DrawIcon {
                dc: word_argument(arguments, 0)?,
                x: word_argument(arguments, 1)? as i16,
                y: word_argument(arguments, 2)? as i16,
                icon: word_argument(arguments, 3)?,
            },
        ))),
        Win16ExportId::UserDrawFocusRect => Ok(Win16ApiRequest::User(
            super::Win16UserRequest::Drawing(super::Win16UserDrawingRequest::DrawFocusRect {
                dc: word_argument(arguments, 0)?,
                rect: read_optional_rect(dword_argument(arguments, 1)?, selectors, memory)?,
            }),
        )),
        Win16ExportId::UserFillRect => Ok(Win16ApiRequest::User(super::Win16UserRequest::Drawing(
            super::Win16UserDrawingRequest::FillRect {
                dc: word_argument(arguments, 0)?,
                rect: read_optional_rect(dword_argument(arguments, 1)?, selectors, memory)?,
                brush: word_argument(arguments, 2)?,
            },
        ))),
        Win16ExportId::UserDrawText => {
            let text_far = dword_argument(arguments, 1)?;
            let count = word_argument(arguments, 2)? as i16;
            let text = match count {
                -1 => read_far_string(text_far, selectors, memory)?,
                value if value > 0 => gdi_calls::read_exact_bytes(
                    text_far,
                    usize::try_from(value).map_err(|_| Win16Error::InvalidRange)?,
                    selectors,
                    memory,
                )?,
                _ => Vec::new(),
            };
            let rect_output = dword_argument(arguments, 3)?;
            Ok(Win16ApiRequest::User(super::Win16UserRequest::Drawing(
                super::Win16UserDrawingRequest::DrawText {
                    dc: word_argument(arguments, 0)?,
                    text,
                    count,
                    rect: read_optional_rect(rect_output, selectors, memory)?,
                    rect_output,
                    flags: word_argument(arguments, 4)?,
                },
            )))
        }
        _ => Err(Win16Error::InvalidRange),
    }
}

fn read_tabbed_text_input(
    text_far: u32,
    count: i16,
    tab_count: i16,
    tabs_far: u32,
    selectors: &SelectorTable,
    memory: &impl GuestMemory,
) -> Result<(Vec<u8>, Option<Vec<i16>>), Win16Error> {
    // Both counts are signed SDK int values. Invalid counts reach the runtime
    // as an ordinary zero result without dereferencing either guest pointer.
    if count < 0 || tab_count < 0 {
        return Ok((Vec::new(), None));
    }
    let text = if count == 0 {
        Vec::new()
    } else {
        gdi_calls::read_exact_bytes(text_far, count as usize, selectors, memory)?
    };
    if tab_count == 0 || tabs_far == 0 {
        return Ok((text, None));
    }
    let tab_count = tab_count as usize;
    let byte_count = tab_count.checked_mul(2).ok_or(Win16Error::InvalidRange)?;
    let bytes = gdi_calls::read_exact_bytes(tabs_far, byte_count, selectors, memory)?;
    let mut tabs = Vec::new();
    tabs.try_reserve_exact(tab_count)
        .map_err(|_| Win16Error::OutOfMemory)?;
    for pair in bytes.as_chunks::<2>().0 {
        tabs.push(i16::from_le_bytes([pair[0], pair[1]]));
    }
    Ok((text, Some(tabs)))
}

fn read_optional_rect(
    far: u32,
    selectors: &SelectorTable,
    memory: &impl GuestMemory,
) -> Result<Option<Rect16>, Win16Error> {
    if far == 0 {
        return Ok(None);
    }
    let bytes = gdi_calls::read_exact_bytes(far, Rect16::SIZE, selectors, memory)?;
    let bytes: [u8; Rect16::SIZE] = bytes.try_into().map_err(|_| Win16Error::InvalidRange)?;
    Ok(Some(Rect16::decode(&bytes)))
}
