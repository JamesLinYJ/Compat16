use super::dde_data_receive_tests::read;
use super::*;
use crate::{
    WM_DDE_DATA, WM_DDE_REQUEST, Win16ClassicDdeTransferId as Id, Win16DdeRequestMatch as Bind,
};
use guest_core::GuestMemory;

const SERVER: Win16HostWindow = Win16HostWindow(8765);
const CLIENT: Win16HostWindow = Win16HostWindow(8567);
const ITEM: u16 = 0xc123;
const FORMAT: u16 = 0xc354;
const ID: Id = Id(71);

pub(super) fn setup() -> (Runtime, QueueHost, u32) {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], b"REQUEST.EXE").unwrap();
    runtime
        .win16
        .as_mut()
        .unwrap()
        .map_window_handle(SERVER, true)
        .unwrap();
    let far = (u32::from(runtime.cpu.regs.ds) << 16) | 0x10;
    let host = QueueHost {
        request: None,
        acknowledge_notification: false,
        data: None,
        fail_next_ack: false,
        message: Win16HostQueuedMessage {
            source: Win16MessageSource::NativeQueue,
            window: Some(SERVER),
            message: WM_DDE_REQUEST,
            w_param: 0,
            l_param: Win16MessageParam::DdeRequest {
                peer: CLIENT,
                format: FORMAT,
                item: ITEM,
                receipt: ID,
                native_removed: false,
            },
            time: 0xf080,
            point: Win16HostPoint { x: -7, y: 9 },
        },
        removed: false,
        retirement: None,
        operations: 0,
        dispatched: None,
    };
    (runtime, host, far)
}

pub(super) fn ack(runtime: &mut Runtime, host: &mut QueueHost, msg: Msg16, status: u16) -> u16 {
    let mut args = Vec::from(((msg.l_param & 0xffff_0000) | u32::from(status)).to_le_bytes());
    args.extend_from_slice(&msg.hwnd.to_le_bytes());
    args.extend_from_slice(&crate::WM_DDE_ACK.to_le_bytes());
    args.extend_from_slice(&msg.w_param.to_le_bytes());
    call_with_args(runtime, host, b"PostMessage", &args)
}

#[test]
fn public_dde_request_receive_peek_and_get_keep_format_and_atom_and_dispatch_guest_wndproc() {
    let (mut runtime, mut host, far) = setup();
    let globals = runtime.win16.as_ref().unwrap().global_handles.len();
    let msg = read(&mut runtime, &mut host, far, false);
    assert_eq!(msg.l_param, 0xc123_c354);
    assert_eq!(
        (msg.message, msg.time, msg.pt.x, msg.pt.y),
        (WM_DDE_REQUEST, 0xf080, -7, 9)
    );
    assert_eq!(read(&mut runtime, &mut host, far, false), msg);
    assert_eq!(read(&mut runtime, &mut host, far, true), msg);
    assert_eq!(call(&mut runtime, &mut host, b"TranslateMessage", far), 0);
    let state = runtime.win16.as_ref().unwrap();
    assert_eq!(state.global_handles.len(), globals);
    assert_eq!(state.window_handles[&msg.w_param], CLIENT);
    assert!(!state.owned_window_handles.contains(&msg.w_param));
    run_window_proc(&mut runtime, &mut host, far, msg, |state| {
        assert_eq!(
            state.received_dde_request_for_response(SERVER, CLIENT, ITEM, FORMAT),
            Some(Bind {
                original_item: ITEM,
                transfer: ID
            })
        );
    });
    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
    assert_eq!(
        runtime.win16.as_ref().unwrap().global_handles.len(),
        globals
    );
}

pub(super) fn run_window_proc(
    runtime: &mut Runtime,
    host: &mut QueueHost,
    far: u32,
    msg: Msg16,
    during_callback: impl FnOnce(&crate::win16_runtime::Win16State),
) {
    let code = u32::from(runtime.cpu.regs.cs) << 16 | 0x60;
    let state = runtime.win16.as_mut().unwrap();
    let pointer = state.selectors.pointer_from_far(code).unwrap();
    let physical = state
        .selectors
        .translate(pointer, win16_abi::Access::Execute, 3, &runtime.memory)
        .unwrap();
    runtime.memory.write(physical, &[0xca, 10, 0]).unwrap();
    state.window_procedures.insert(
        msg.hwnd,
        crate::win16_runtime::windows::WindowProcedure {
            address: code,
            class: crate::Win16HostClass(4),
            instance: runtime.cpu.regs.ds,
        },
    );
    let caller_sp = enter_with_args(runtime, host, b"DispatchMessage", &far.to_le_bytes()).unwrap();
    let state = runtime.win16.as_ref().unwrap();
    let frame = state.window_callbacks.last().unwrap();
    assert_eq!(
        (
            frame.payload.message,
            frame.payload.w_param,
            frame.payload.l_param
        ),
        (msg.message, msg.w_param, msg.l_param)
    );
    during_callback(state);
    let state = runtime.win16.as_mut().unwrap();
    let segments = crate::win16_loader::Win16Segments {
        selectors: &state.selectors,
        memory_len: runtime.memory.len(),
    };
    runtime.cpu.regs.set_ax(0x3456);
    runtime.cpu.regs.set_dx(0);
    runtime
        .cpu
        .step_with_context(
            &mut runtime.memory.bus(),
            &mut guest_core::io::NoPorts,
            &segments,
        )
        .unwrap();
    state
        .record_window_callback_return(
            crate::win16_runtime::CallbackKind::Window,
            x86_cpu::ControlTransfer::FarReturn,
        )
        .unwrap();
    state
        .finish_window_callback(&mut runtime.cpu.regs, &mut runtime.memory, host)
        .unwrap();
    state
        .drive_pending_window_completion(
            &mut runtime.cpu,
            &mut runtime.memory,
            &mut runtime.dos,
            host,
        )
        .unwrap();
    assert_eq!(
        (runtime.cpu.regs.sp(), runtime.cpu.regs.ax()),
        (caller_sp, 0x3456)
    );
}

#[test]
fn public_dde_request_receive_early_nack_retries_after_failure_and_never_rearms_on_remove() {
    let (mut runtime, mut host, far) = setup();
    let msg = read(&mut runtime, &mut host, far, false);
    assert_eq!(ack(&mut runtime, &mut host, msg, 0x8000), 0);
    host.fail_next_ack = true;
    assert_eq!(ack(&mut runtime, &mut host, msg, 0x4025), 0);
    assert_eq!(ack(&mut runtime, &mut host, msg, 0x4025), 1);
    assert_eq!(
        host.dispatched.take().unwrap().l_param,
        Win16MessageParam::DdeRequestAck {
            peer: SERVER,
            item: ITEM,
            status: 0x4025,
            transfer: ID,
            original_item: ITEM
        }
    );
    for remove in [false, true] {
        assert_eq!(read(&mut runtime, &mut host, far, remove), msg);
        assert_eq!(ack(&mut runtime, &mut host, msg, 0x4025), 0);
        assert!(
            runtime
                .win16
                .as_ref()
                .unwrap()
                .received_dde_request_for_response(SERVER, CLIENT, ITEM, FORMAT)
                .is_none()
        );
    }
}

#[test]
fn public_dde_request_receive_duplicate_item_nack_is_ambiguous_but_response_formats_disambiguate() {
    let (mut runtime, mut host, far) = setup();
    let msg = read(&mut runtime, &mut host, far, true);
    host.message.l_param = Win16MessageParam::DdeRequest {
        peer: CLIENT,
        format: 1,
        item: ITEM,
        receipt: Id(72),
        native_removed: false,
    };
    host.removed = false;
    let msg2 = read(&mut runtime, &mut host, far, true);
    assert_eq!(msg2.l_param, 0xc123_0001);
    assert_eq!(ack(&mut runtime, &mut host, msg, 0x4025), 0);
    let state = runtime.win16.as_mut().unwrap();
    assert_eq!(
        state.received_dde_request_for_response(SERVER, CLIENT, ITEM, FORMAT),
        Some(Bind {
            original_item: ITEM,
            transfer: ID
        })
    );
    assert_eq!(
        state.received_dde_request_for_response(SERVER, CLIENT, ITEM, 1),
        Some(Bind {
            original_item: ITEM,
            transfer: Id(72)
        })
    );
    assert!(
        state
            .received_dde_request_for_response(CLIENT, SERVER, ITEM, FORMAT)
            .is_none()
    );
    state.retire_window_handle(msg.hwnd).unwrap();
    assert!(
        state
            .received_dde_request_for_response(SERVER, CLIENT, ITEM, FORMAT)
            .is_none()
    );
}

fn response_setup(proof: Option<Bind>, flags: u8) -> (Runtime, QueueHost, u32) {
    let (mut runtime, mut host, far) = setup();
    let state = runtime.win16.as_mut().unwrap();
    state.map_window_handle(CLIENT, true).unwrap();
    state
        .posted_dde_requests
        .record(
            crate::win16_host_message_calls::DdeScalarPost::Request,
            state.tasks.current().unwrap(),
            CLIENT,
            SERVER,
            ITEM,
            1,
            ID,
        )
        .unwrap();
    host.message.window = Some(CLIENT);
    host.message.message = WM_DDE_DATA;
    host.message.l_param = Win16MessageParam::DdeData {
        peer: SERVER,
        item: ITEM + 1,
        receipt: Id(110),
    };
    host.data = Some(vec![0, flags, 1, 0, b'A', 0]);
    host.request = proof;
    (runtime, host, far)
}

#[test]
fn public_dde_request_receive_response_binds_original_ticket_once_and_preserves_readded_item() {
    let (mut runtime, mut host, far) = response_setup(
        Some(Bind {
            transfer: ID,
            original_item: ITEM,
        }),
        0xb0,
    );
    let msg = read(&mut runtime, &mut host, far, false);
    assert_eq!(msg.l_param >> 16, u32::from(ITEM + 1));
    let state = runtime.win16.as_mut().unwrap();
    assert!(!state.posted_dde_request_data_matches(CLIENT, SERVER, ITEM, 1, ID));
    assert_eq!(
        state
            .copy_global_bytes(msg.l_param as u16, &runtime.memory)
            .unwrap(),
        host.data
    );
    assert_eq!(read(&mut runtime, &mut host, far, false), msg);
    assert_eq!(read(&mut runtime, &mut host, far, true), msg);
    assert!(matches!(
        runtime.win16.as_ref().unwrap().public_dde_item_ack_post(
            msg.w_param,
            msg.hwnd,
            (msg.l_param & 0xffff_0000) | 0x8000
        ),
        Some(crate::Win16MessageCall::PostMessage {
            l_param: Win16MessageParam::DdeDataAck {
                transfer: Id(110),
                ..
            },
            ..
        })
    ));
}

#[test]
fn public_dde_request_receive_unbound_data_delivers_without_settling_and_forged_proof_preserves_request()
 {
    for (binding, flags, ok) in [
        (None, 0xb0, true),
        (None, 0xa0, true),
        (
            Some(Bind {
                transfer: ID,
                original_item: ITEM,
            }),
            0xa0,
            false,
        ),
        (
            Some(Bind {
                transfer: Id(99),
                original_item: ITEM,
            }),
            0xb0,
            false,
        ),
        (
            Some(Bind {
                transfer: ID,
                original_item: ITEM + 1,
            }),
            0xb0,
            false,
        ),
    ] {
        let (mut runtime, mut host, far) = response_setup(binding, flags);
        let count = runtime.win16.as_ref().unwrap().global_handles.len();
        let mut args = vec![0; 6];
        args.extend_from_slice(&far.to_le_bytes());
        let result = try_call_with_args(&mut runtime, &mut host, b"GetMessage", &args);
        if ok {
            assert_eq!(result.unwrap(), 1);
        } else {
            assert!(result.is_err());
        }
        let state = runtime.win16.as_ref().unwrap();
        assert!(state.posted_dde_request_data_matches(CLIENT, SERVER, ITEM, 1, ID));
        assert_eq!(state.global_handles.len(), count + usize::from(ok));
    }
}

#[test]
fn public_dde_request_receive_response_post_failure_allows_retry_and_success_excludes_nack() {
    let (mut runtime, mut host, far) = setup();
    if let Win16MessageParam::DdeRequest { format, .. } = &mut host.message.l_param {
        *format = 1;
    }
    let msg = read(&mut runtime, &mut host, far, true);
    let (handle, _) = runtime
        .win16
        .as_mut()
        .unwrap()
        .copy_received_dde_global(&[0, 0x30, 1, 0, b'7', 0], &mut runtime.memory, &mut host)
        .unwrap();
    let mut args = Vec::from(((msg.l_param & 0xffff_0000) | u32::from(handle)).to_le_bytes());
    args.extend_from_slice(&msg.hwnd.to_le_bytes());
    args.extend_from_slice(&WM_DDE_DATA.to_le_bytes());
    args.extend_from_slice(&msg.w_param.to_le_bytes());
    host.fail_next_ack = true;
    assert_eq!(
        call_with_args(&mut runtime, &mut host, b"PostMessage", &args),
        0
    );
    assert!(
        runtime
            .win16
            .as_ref()
            .unwrap()
            .received_dde_request_for_response(SERVER, CLIENT, ITEM, 1)
            .is_some()
    );
    assert_eq!(
        call_with_args(&mut runtime, &mut host, b"PostMessage", &args),
        1
    );
    assert!(
        runtime
            .win16
            .as_ref()
            .unwrap()
            .received_dde_request_for_response(SERVER, CLIENT, ITEM, 1)
            .is_none()
    );
    assert_eq!(ack(&mut runtime, &mut host, msg, 0), 0);
}

#[test]
fn public_dde_request_receive_native_dispatch_requires_removal_and_distinguishes_zero_from_refusal()
{
    let (mut runtime, mut host, far) = setup();
    let preview = read(&mut runtime, &mut host, far, false);
    let calls = host.operations;
    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
    assert_eq!(host.operations, calls);
    let msg = read(&mut runtime, &mut host, far, true);
    assert_eq!(msg, preview);
    host.fail_next_ack = true;
    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
    let first = host.dispatched.take().unwrap();
    assert_eq!(first.source, Win16MessageSource::GuestMessage);
    assert_eq!(
        first.l_param,
        Win16MessageParam::DdeRequest {
            peer: CLIENT,
            item: ITEM,
            format: FORMAT,
            receipt: ID,
            native_removed: true
        }
    );
    assert!(
        runtime
            .win16
            .as_ref()
            .unwrap()
            .received_dde_request_for_response(SERVER, CLIENT, ITEM, FORMAT)
            .is_some()
    );
    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
    assert_eq!(host.dispatched.take(), Some(first));
    let calls = host.operations;
    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
    assert_eq!(ack(&mut runtime, &mut host, msg, 0), 0);
    assert_eq!(host.operations, calls);
    assert!(
        runtime
            .win16
            .as_ref()
            .unwrap()
            .received_dde_request_for_response(SERVER, CLIENT, ITEM, FORMAT)
            .is_none()
    );
}
