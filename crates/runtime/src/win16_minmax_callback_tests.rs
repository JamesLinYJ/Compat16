use crate::invocation::GuestMessage;

use super::{WM_GETMINMAXINFO, guest_minmax_info, host_minmax_info};
use crate::win16_runtime::test_support::{NoHost, tiny_ne_executable};
use crate::{
    Runtime, Win16HostDialogMessage, Win16HostMessage, Win16HostMessageOutput, Win16HostMinMaxInfo,
    Win16HostPoint,
};
use win16_abi::window_geometry::MinMaxInfo16;

fn source(point: Win16HostPoint) -> Win16HostMinMaxInfo {
    Win16HostMinMaxInfo {
        reserved: point,
        max_size: point,
        max_position: point,
        min_track_size: point,
        max_track_size: point,
    }
}

#[test]
fn minmax_callback_retains_each_original_coordinate_across_nested_payloads() {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], b"MINMAX.NE").unwrap();
    let state = runtime.win16.as_mut().unwrap();
    let outer = source(Win16HostPoint {
        x: 32768,
        y: -65537,
    });
    // Different wide values with the same sixteen-bit images.
    let inner = source(Win16HostPoint { x: 98304, y: 65535 });
    assert_eq!(guest_minmax_info(outer), guest_minmax_info(inner));
    let window = state
        .prepare_window_payload(
            Win16HostMessage::MinMaxInfo(outer),
            None,
            None,
            &mut runtime.memory,
            &mut NoHost,
        )
        .unwrap();
    let dialog = state
        .prepare_dialog_callback_payload(
            Win16HostDialogMessage::Message(Win16HostMessage::MinMaxInfo(inner)),
            &mut runtime.memory,
            &mut NoHost,
        )
        .unwrap();
    let ptr = state.selectors.pointer_from_far(dialog.l_param).unwrap();
    let mut bytes = [0; MinMaxInfo16::SIZE];
    state
        .selectors
        .read(&runtime.memory, ptr, &mut bytes)
        .unwrap();
    let mut edited = MinMaxInfo16::decode(&bytes);
    edited.pt_max_size.x = 7;
    edited.pt_min_track_size.y = -123;
    state
        .selectors
        .write(&mut runtime.memory, ptr, &edited.encode())
        .unwrap();
    let rejected = state
        .project_callback_window_payload(
            dialog.projection(),
            0,
            Some(0),
            true,
            &runtime.memory,
            &mut NoHost,
        )
        .unwrap();
    assert!(matches!(rejected.output, Win16HostMessageOutput::None));
    let handled = state
        .project_callback_window_payload(
            dialog.projection(),
            1,
            Some(0),
            true,
            &runtime.memory,
            &mut NoHost,
        )
        .unwrap();
    let mut expected = inner;
    // The Windows 3.1 reserved point follows the existing projected icon-size policy.
    expected.reserved = host_minmax_info(edited).reserved;
    expected.max_size.x = 7;
    expected.min_track_size.y = -123;
    assert_eq!(handled.output, Win16HostMessageOutput::MinMaxInfo(expected));

    let unchanged = state
        .project_callback_window_payload(
            window.projection(),
            0,
            None,
            false,
            &runtime.memory,
            &mut NoHost,
        )
        .unwrap();
    let mut expected = outer;
    expected.reserved = host_minmax_info(guest_minmax_info(outer)).reserved;
    assert_eq!(
        unchanged.output,
        Win16HostMessageOutput::MinMaxInfo(expected)
    );

    // An independent default/send from guest memory has no native input record.
    let (direct, _) = state
        .translate_window_message(
            0,
            GuestMessage {
                message: WM_GETMINMAXINFO,
                w_param: 0,
                l_param: window.l_param,
            },
            &mut runtime.memory,
            &mut NoHost,
            false,
        )
        .unwrap()
        .unwrap();
    assert!(matches!(direct, Win16HostMessage::MinMaxInfo(value)
        if value == host_minmax_info(guest_minmax_info(outer))));
}
