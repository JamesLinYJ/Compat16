//! USER window request marshalling.

use crate::invocation::{ReturnSite, Win16Call};

use super::*;

// Windows 3.1 WINDOWS.H relationships. GetWindow accepts this set; an invalid
// fuRel returns NULL (Programmer's Reference, Volume 2). GetNextWindow accepts
// only the two adjacent-window selectors.
const GW_HWNDFIRST: u16 = 0;
const GW_HWNDLAST: u16 = 1;
const GW_HWNDNEXT: u16 = 2;
const GW_HWNDPREV: u16 = 3;
const GW_OWNER: u16 = 4;
const GW_CHILD: u16 = 5;

impl Win16State {
    pub(super) fn begin_window_request(
        &mut self,
        registers: &mut Registers,
        memory: &mut Memory,
        host: &mut impl RuntimeHost,
        request: Win16ApiRequest,
        return_to: (u16, u16, u32),
        return_kind: Win16ReturnKind,
    ) -> Result<Option<u8>, RuntimeError> {
        use Win16ApiRequest as Request;

        match request {
            Request::User(win16_abi::Win16UserRequest::Window(
                request @ (win16_abi::Win16UserWindowRequest::CreateCaret { .. }
                | win16_abi::Win16UserWindowRequest::DestroyCaret
                | win16_abi::Win16UserWindowRequest::SetCaretPos { .. }
                | win16_abi::Win16UserWindowRequest::HideCaret { .. }
                | win16_abi::Win16UserWindowRequest::ShowCaret { .. }
                | win16_abi::Win16UserWindowRequest::GetCaretPos { .. }),
            )) => {
                self.begin_caret_request(registers, memory, host, request, return_to, return_kind)
            }
            Request::User(win16_abi::Win16UserRequest::Window(
                win16_abi::Win16UserWindowRequest::GetClassName {
                    window,
                    output,
                    capacity,
                },
            )) => {
                if capacity <= 0 {
                    return self.complete_return(
                        registers,
                        return_to.0,
                        return_to.1,
                        return_to.2,
                        0,
                        return_kind,
                    );
                }
                let capacity = capacity as u16;
                let pointer =
                    self.checked_guest_range(output, usize::from(capacity), Access::Write, memory)?;
                let output_range = super::super::guest_ranges::GuestOutputRange::capture(
                    self,
                    memory,
                    pointer,
                    usize::from(capacity),
                )?;
                self.submit_call(
                    Win16Call {
                        registers,
                        memory,
                        host,
                    },
                    Win16WindowCall::GetClassName {
                        window: self.native_window(window),
                        capacity,
                    },
                    Win16WindowCallOutput::ClassName {
                        range: output_range,
                        capacity,
                    },
                    ReturnSite {
                        return_to,
                        return_kind,
                    },
                    None,
                )
            }
            Request::User(win16_abi::Win16UserRequest::Window(
                win16_abi::Win16UserWindowRequest::FindWindow {
                    class_name,
                    window_name,
                },
            )) => {
                let class_was_supplied = class_name.is_some();
                let class = self.find_window_class(class_name, host)?;
                if class_was_supplied && class.is_none() {
                    return self.complete_return(
                        registers,
                        return_to.0,
                        return_to.1,
                        return_to.2,
                        0,
                        return_kind,
                    );
                }
                self.submit_value_call(
                    registers,
                    memory,
                    host,
                    Win16WindowCall::FindWindow {
                        class,
                        title: window_name,
                    },
                    return_to,
                    return_kind,
                )
            }
            Request::User(win16_abi::Win16UserRequest::Window(
                win16_abi::Win16UserWindowRequest::FlashWindow { window, invert },
            )) => self.submit_call(
                Win16Call {
                    registers,
                    memory,
                    host,
                },
                Win16WindowCall::FlashWindow {
                    window: self.native_window(window),
                    invert: invert != 0,
                },
                Win16WindowCallOutput::Boolean,
                ReturnSite {
                    return_to,
                    return_kind,
                },
                None,
            ),
            // Native BOOL is validated internally; typed Void preserves guest AX/DX.
            Request::User(win16_abi::Win16UserRequest::Window(
                win16_abi::Win16UserWindowRequest::CloseWindow { window },
            )) => self.submit_call(
                Win16Call {
                    registers,
                    memory,
                    host,
                },
                Win16WindowCall::CloseWindow {
                    window: self.native_window(window),
                },
                Win16WindowCallOutput::Boolean,
                ReturnSite {
                    return_to,
                    return_kind,
                },
                None,
            ),
            Request::User(win16_abi::Win16UserRequest::Window(
                win16_abi::Win16UserWindowRequest::OpenIcon { window },
            )) => self.submit_call(
                Win16Call {
                    registers,
                    memory,
                    host,
                },
                Win16WindowCall::OpenIcon {
                    window: self.native_window(window),
                },
                Win16WindowCallOutput::Boolean,
                ReturnSite {
                    return_to,
                    return_kind,
                },
                None,
            ),
            Request::User(win16_abi::Win16UserRequest::Window(
                win16_abi::Win16UserWindowRequest::ArrangeIconicWindows { window },
            )) => self.submit_call(
                Win16Call {
                    registers,
                    memory,
                    host,
                },
                Win16WindowCall::ArrangeIconicWindows {
                    window: self.native_window(window),
                },
                Win16WindowCallOutput::Integer,
                ReturnSite {
                    return_to,
                    return_kind,
                },
                None,
            ),
            Request::User(win16_abi::Win16UserRequest::Window(
                win16_abi::Win16UserWindowRequest::CascadeChildWindows { parent, flags },
            )) => self.begin_arrange_children(
                Win16Call {
                    registers,
                    memory,
                    host,
                },
                parent,
                flags,
                crate::Win16ChildArrangeMode::Cascade,
                ReturnSite {
                    return_to,
                    return_kind,
                },
            ),
            Request::User(win16_abi::Win16UserRequest::Window(
                win16_abi::Win16UserWindowRequest::TileChildWindows { parent, flags },
            )) => self.begin_arrange_children(
                Win16Call {
                    registers,
                    memory,
                    host,
                },
                parent,
                flags,
                crate::Win16ChildArrangeMode::Tile,
                ReturnSite {
                    return_to,
                    return_kind,
                },
            ),
            Request::User(win16_abi::Win16UserRequest::Window(
                win16_abi::Win16UserWindowRequest::IsIconic { window },
            )) => self.submit_value_call(
                registers,
                memory,
                host,
                Win16WindowCall::IsIconic {
                    window: self.native_window(window),
                },
                return_to,
                return_kind,
            ),
            Request::User(win16_abi::Win16UserRequest::Window(
                win16_abi::Win16UserWindowRequest::EnableWindow { window, enable },
            )) => self.submit_value_call(
                registers,
                memory,
                host,
                Win16WindowCall::EnableWindow {
                    window: self.native_window(window),
                    enable: enable != 0,
                },
                return_to,
                return_kind,
            ),
            Request::User(win16_abi::Win16UserRequest::Window(
                win16_abi::Win16UserWindowRequest::IsWindowEnabled { window },
            )) => self.submit_value_call(
                registers,
                memory,
                host,
                Win16WindowCall::IsWindowEnabled {
                    window: self.native_window(window),
                },
                return_to,
                return_kind,
            ),
            Request::User(win16_abi::Win16UserRequest::Window(
                win16_abi::Win16UserWindowRequest::BringWindowToTop { window },
            )) => self.submit_value_call(
                registers,
                memory,
                host,
                Win16WindowCall::BringWindowToTop {
                    window: self.native_window(window),
                },
                return_to,
                return_kind,
            ),
            Request::User(win16_abi::Win16UserRequest::Window(
                win16_abi::Win16UserWindowRequest::GetParent { window },
            )) => self.submit_value_call(
                registers,
                memory,
                host,
                Win16WindowCall::GetParent {
                    window: self.native_window(window),
                },
                return_to,
                return_kind,
            ),
            Request::User(win16_abi::Win16UserRequest::Window(
                win16_abi::Win16UserWindowRequest::IsWindow { window },
            )) => self.submit_value_call(
                registers,
                memory,
                host,
                Win16WindowCall::IsWindow {
                    window: self.native_window(window),
                },
                return_to,
                return_kind,
            ),
            Request::User(win16_abi::Win16UserRequest::Window(
                win16_abi::Win16UserWindowRequest::IsWindowVisible { window },
            )) => self.submit_value_call(
                registers,
                memory,
                host,
                Win16WindowCall::IsWindowVisible {
                    window: self.native_window(window),
                },
                return_to,
                return_kind,
            ),
            Request::User(win16_abi::Win16UserRequest::Window(
                win16_abi::Win16UserWindowRequest::DestroyWindow { window },
            )) => self.submit_call(
                Win16Call {
                    registers,
                    memory,
                    host,
                },
                Win16WindowCall::DestroyWindow {
                    window: self.native_window(window),
                },
                Win16WindowCallOutput::None,
                ReturnSite {
                    return_to,
                    return_kind,
                },
                Some(window),
            ),
            Request::User(win16_abi::Win16UserRequest::Window(
                win16_abi::Win16UserWindowRequest::SetActiveWindow { window },
            )) => self.submit_value_call(
                registers,
                memory,
                host,
                Win16WindowCall::SetActiveWindow {
                    window: self.native_window(window),
                },
                return_to,
                return_kind,
            ),
            Request::User(win16_abi::Win16UserRequest::Window(
                win16_abi::Win16UserWindowRequest::GetActiveWindow,
            )) => self.submit_value_call(
                registers,
                memory,
                host,
                Win16WindowCall::GetActiveWindow,
                return_to,
                return_kind,
            ),
            Request::User(win16_abi::Win16UserRequest::Window(
                win16_abi::Win16UserWindowRequest::GetWindow { window, command },
            )) => {
                // Volume 2 returns NULL for an unrecognized relationship.
                // Win32's GW_ENABLEDPOPUP is outside the Windows 3.1 set.
                if !matches!(
                    command,
                    GW_HWNDFIRST | GW_HWNDLAST | GW_HWNDNEXT | GW_HWNDPREV | GW_OWNER | GW_CHILD
                ) {
                    return self.complete_return(
                        registers,
                        return_to.0,
                        return_to.1,
                        return_to.2,
                        0,
                        return_kind,
                    );
                }
                self.submit_value_call(
                    registers,
                    memory,
                    host,
                    Win16WindowCall::GetWindow {
                        window: self.native_window(window),
                        command,
                    },
                    return_to,
                    return_kind,
                )
            }
            Request::User(win16_abi::Win16UserRequest::Window(
                win16_abi::Win16UserWindowRequest::GetTopWindow { window },
            )) => self.submit_value_call(
                registers,
                memory,
                host,
                Win16WindowCall::GetTopWindow {
                    window: self.native_window(window),
                },
                return_to,
                return_kind,
            ),
            Request::User(win16_abi::Win16UserRequest::Window(
                win16_abi::Win16UserWindowRequest::GetNextWindow { window, direction },
            )) => {
                let command = match direction {
                    GW_HWNDNEXT | GW_HWNDPREV => direction,
                    _ => {
                        return self.complete_return(
                            registers,
                            return_to.0,
                            return_to.1,
                            return_to.2,
                            0,
                            return_kind,
                        );
                    }
                };
                self.submit_value_call(
                    registers,
                    memory,
                    host,
                    Win16WindowCall::GetWindow {
                        window: self.native_window(window),
                        command,
                    },
                    return_to,
                    return_kind,
                )
            }
            Request::User(win16_abi::Win16UserRequest::Window(
                win16_abi::Win16UserWindowRequest::ShowOwnedPopups { window, show },
            )) => self.submit_value_call(
                registers,
                memory,
                host,
                Win16WindowCall::ShowOwnedPopups {
                    window: self.native_window(window),
                    show: show != 0,
                },
                return_to,
                return_kind,
            ),
            Request::User(win16_abi::Win16UserRequest::Window(
                win16_abi::Win16UserWindowRequest::IsZoomed { window },
            )) => self.submit_value_call(
                registers,
                memory,
                host,
                Win16WindowCall::IsZoomed {
                    window: self.native_window(window),
                },
                return_to,
                return_kind,
            ),
            Request::User(win16_abi::Win16UserRequest::Window(
                win16_abi::Win16UserWindowRequest::GetDlgCtrlID { window },
            )) => self.submit_value_call(
                registers,
                memory,
                host,
                Win16WindowCall::GetDlgCtrlId {
                    window: self.native_window(window),
                },
                return_to,
                return_kind,
            ),
            Request::User(win16_abi::Win16UserRequest::Window(
                win16_abi::Win16UserWindowRequest::WindowFromDC { dc },
            )) => {
                let Some(dc) = self.guest_gdi.dc(dc) else {
                    return self.complete_return(
                        registers,
                        return_to.0,
                        return_to.1,
                        return_to.2,
                        0,
                        return_kind,
                    );
                };
                self.submit_value_call(
                    registers,
                    memory,
                    host,
                    Win16WindowCall::WindowFromDc { dc },
                    return_to,
                    return_kind,
                )
            }
            Request::User(win16_abi::Win16UserRequest::Window(
                win16_abi::Win16UserWindowRequest::GetDesktopWindow,
            )) => self.submit_value_call(
                registers,
                memory,
                host,
                Win16WindowCall::GetDesktopWindow,
                return_to,
                return_kind,
            ),
            Request::User(win16_abi::Win16UserRequest::Window(
                win16_abi::Win16UserWindowRequest::GetLastActivePopup { window },
            )) => self.submit_value_call(
                registers,
                memory,
                host,
                Win16WindowCall::GetLastActivePopup {
                    window: self.native_window(window),
                },
                return_to,
                return_kind,
            ),
            _ => Err(RuntimeError::new(
                Kind::InternalInvariant,
                "non-window request reached the Win16 window-operation bridge",
            )),
        }
    }

    fn begin_arrange_children(
        &mut self,
        call_state: Win16Call<'_, impl crate::RuntimeHost>,
        parent: u16,
        flags: u16,
        mode: crate::Win16ChildArrangeMode,
        return_site: ReturnSite,
    ) -> Result<Option<u8>, RuntimeError> {
        let Win16Call {
            registers,
            memory,
            host,
        } = call_state;
        let ReturnSite {
            return_to,
            return_kind,
        } = return_site;

        let Some(&parent_native) = self.window_handles.get(&parent).filter(|_| parent != 0) else {
            return self.complete_return(
                registers,
                return_to.0,
                return_to.1,
                return_to.2,
                0,
                return_kind,
            );
        };
        let mut children = Vec::new();
        for &child in &self.mdi_children {
            if self.window_parents.get(&child).copied() != Some(parent) {
                continue;
            }
            if let Some(&native) = self.window_handles.get(&child) {
                children.push(native);
            }
        }
        if children.is_empty() {
            return self.complete_return(
                registers,
                return_to.0,
                return_to.1,
                return_to.2,
                0,
                return_kind,
            );
        }
        self.submit_call(
            Win16Call {
                registers,
                memory,
                host,
            },
            Win16WindowCall::ArrangeChildWindows {
                parent: parent_native,
                children,
                flags,
                mode,
            },
            Win16WindowCallOutput::Integer,
            ReturnSite {
                return_to,
                return_kind,
            },
            None,
        )
    }
}
