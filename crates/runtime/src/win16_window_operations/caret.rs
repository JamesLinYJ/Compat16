//! Queue-owned caret marshalling; native USER owns shape, nesting and position.

use crate::invocation::{ReturnSite, Win16Call};

use super::*;
use win16_abi::Win16UserWindowRequest;

impl Win16State {
    pub(super) fn begin_caret_request(
        &mut self,
        registers: &mut Registers,
        memory: &mut Memory,
        host: &mut impl RuntimeHost,
        request: Win16UserWindowRequest,
        return_to: (u16, u16, u32),
        return_kind: Win16ReturnKind,
    ) -> Result<Option<u8>, RuntimeError> {
        use Win16UserWindowRequest as Request;

        let call = match request {
            Request::CreateCaret {
                window,
                bitmap,
                width,
                height,
            } => {
                // CreateCaret: bitmap 0 is solid, 1 is gray, and any other
                // value is an HBITMAP. Only a guest object the runtime already
                // retained can be resolved. An unknown handle does not replace
                // the queue's current caret.
                let shape = match bitmap {
                    0 => crate::Win16CaretShape::Solid,
                    1 => crate::Win16CaretShape::Gray,
                    handle => match self.guest_gdi.object(handle) {
                        Some(token) => crate::Win16CaretShape::Bitmap(token),
                        None => {
                            return Err(RuntimeError::new(
                                Kind::CompatibilityGap,
                                "Win16 bitmap carets require a retained native bitmap owner; the existing caret was not changed",
                            ));
                        }
                    },
                };
                Win16WindowCall::CreateCaret {
                    window: self.native_window(window),
                    shape,
                    width,
                    height,
                }
            }
            Request::DestroyCaret => Win16WindowCall::DestroyCaret,
            Request::SetCaretPos { x, y } => Win16WindowCall::SetCaretPos { x, y },
            Request::HideCaret { window } => Win16WindowCall::HideCaret {
                window: self.native_window(window),
            },
            Request::ShowCaret { window } => Win16WindowCall::ShowCaret {
                window: self.native_window(window),
            },
            Request::GetCaretPos { point } => {
                let pointer =
                    self.checked_guest_range(point, Point16::SIZE, Access::Write, memory)?;
                let output = super::super::guest_ranges::GuestOutputRange::capture(
                    self,
                    memory,
                    pointer,
                    Point16::SIZE,
                )?;
                return self.submit_call(
                    Win16Call {
                        registers,
                        memory,
                        host,
                    },
                    Win16WindowCall::GetCaretPos,
                    Win16WindowCallOutput::Point(output),
                    ReturnSite {
                        return_to,
                        return_kind,
                    },
                    None,
                );
            }
            _ => {
                return Err(RuntimeError::new(
                    Kind::InternalInvariant,
                    "non-caret request reached the Win16 caret bridge",
                ));
            }
        };
        // Win16 returns void for all six APIs. Native BOOL outcomes remain
        // internal and do not overwrite guest AX/DX, including native failure.
        self.submit_value_call(registers, memory, host, call, return_to, return_kind)
    }
}

/// Windows 3.1 Programmer's Reference, Volume 2: GetCaretPos is void and
/// copies the caret position into a POINT of signed ints. One coordinate
/// outside that int is not stored. The guest POINT stays unchanged, and the
/// call does not return a value. `None` means the host result already fits.
pub(in crate::win16_runtime) fn caret_point_for_guest(
    result: &crate::Win16WindowCallResult,
) -> Option<crate::Win16WindowCallResult> {
    let crate::Win16WindowCallResult::Point(Some(point)) = result else {
        return None;
    };
    (i16::try_from(point.x).is_err() || i16::try_from(point.y).is_err())
        .then_some(crate::Win16WindowCallResult::Point(None))
}
