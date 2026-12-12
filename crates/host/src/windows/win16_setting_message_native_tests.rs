use super::super::super::{win16_setting_messages, win16_window_worker};
use super::*;
use runtime::{DiagnosticKind, Win16MessageCallResult, Win16SettingChange};

#[derive(Debug, PartialEq)]
struct Observation {
    w_param: usize,
    first_utf16: Option<u16>,
    captured: Option<(Win16SettingChange, Option<Vec<u8>>)>,
}

thread_local! {
    static RECEIVED: Cell<Option<Observation>> = const { Cell::new(None) };
}

// SAFETY: USER invokes this procedure on the hidden window's owner thread.
unsafe extern "system" fn record_setting(hwnd: HWND, message: u32, w: usize, l: isize) -> isize {
    let kind = u16::try_from(message)
        .ok()
        .and_then(Win16SettingChange::from_raw);
    if let Some(kind) = kind {
        // SAFETY: Synchronous WM_WININICHANGE and WM_DEVMODECHANGE carry a live LPCWSTR or NULL.
        let first_utf16 = unsafe { (l as *const u16).as_ref().copied() };
        let captured = win16_window_worker::worker_context().and_then(|state| {
            // SAFETY: The capture completes before the native sender regains ownership of the string.
            match unsafe { win16_setting_messages::capture(&state, kind, l) } {
                Ok(Some(Win16HostMessage::SettingChange { kind, name })) => Some((kind, name)),
                _ => None,
            }
        });
        RECEIVED.set(Some(Observation {
            w_param: w,
            first_utf16,
            captured,
        }));
        return -301;
    }
    // SAFETY: Forward the original native parameters for this invocation.
    unsafe { DefWindowProcW(hwnd, message, w, l) }
}

#[test]
#[ignore = "requires a Windows USER desktop; sends only to a hidden window"]
fn setting_send_and_capture_preserve_null_empty_and_encoded_names() {
    use Win16SettingChange::{DeviceMode, Profile};
    on_worker(|state| {
        let class = RegisteredClass::new(Some(record_setting));
        let mut windows = HiddenWindows::new(state);
        let (_, recipient) = windows.create(class.0.as_ptr());
        for (kind, name, first_utf16) in [
            (Profile, None, None),
            (Profile, Some(&b""[..]), Some(0)),
            (Profile, Some(&b"\x80 profile"[..]), Some(0x20ac)),
            (DeviceMode, Some(&b"\xe9 printer"[..]), Some(0x00e9)),
        ] {
            let result = win16_setting_messages::broadcast(state, recipient, kind, name).unwrap();
            assert_eq!(result, Win16MessageCallResult::Long(-301));
            assert_eq!(
                RECEIVED.take(),
                Some(Observation {
                    w_param: 0,
                    first_utf16,
                    captured: Some((kind, name.map(<[u8]>::to_vec))),
                })
            );
        }
        let failure = win16_setting_messages::broadcast(state, recipient, DeviceMode, None);
        assert_eq!(failure.unwrap_err().kind(), DiagnosticKind::InvalidInput);
        assert_eq!(RECEIVED.take(), None);
        // SAFETY: NULL is a valid input to the capture guard for this message.
        assert!(
            unsafe { win16_setting_messages::capture(state, DeviceMode, 0) }
                .unwrap()
                .is_none()
        );
    });
}
