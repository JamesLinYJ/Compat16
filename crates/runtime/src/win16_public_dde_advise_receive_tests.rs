use super::*;
use crate::win16_runtime::{test_support::NoHost, windows::WindowProcedure};
use crate::{WM_DDE_ADVISE, Win16ClassicDdeTransferId as Transfer};
use win16_abi::global::{GMEM_DDESHARE, GMEM_MOVEABLE};

const SERVER: Win16HostWindow = Win16HostWindow(0x1000_0123);
const CLIENT: Win16HostWindow = Win16HostWindow(0x2000_0123);
const RECEIPT: Transfer = Transfer(7);

fn setup() -> (Runtime, QueueHost, u32) {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], b"ADVISE.EXE").unwrap();
    runtime
        .win16
        .as_mut()
        .unwrap()
        .map_window_handle(SERVER, true)
        .unwrap();
    let host = QueueHost {
        request: None,
        acknowledge_notification: false,
        data: None,
        fail_next_ack: false,
        message: Win16HostQueuedMessage {
            source: Win16MessageSource::NativeQueue,
            window: Some(SERVER),
            message: WM_DDE_ADVISE,
            w_param: 0,
            l_param: Win16MessageParam::DdeAdvise {
                peer: CLIENT,
                item: 42,
                receipt: RECEIPT,
            },
            time: 0x1234_5678,
            point: Win16HostPoint { x: -4, y: 7 },
        },
        removed: false,
        retirement: None,
        operations: 0,
        dispatched: None,
    };
    let far = (u32::from(runtime.cpu.regs.ds) << 16) | 0x10;
    (runtime, host, far)
}

fn read_msg(runtime: &Runtime, far: u32) -> Msg16 {
    let state = runtime.win16.as_ref().unwrap();
    let ptr = state.selectors.pointer_from_far(far).unwrap();
    let mut bytes = [0; Msg16::SIZE];
    state
        .selectors
        .read(&runtime.memory, ptr, &mut bytes)
        .unwrap();
    Msg16::decode(&bytes)
}

fn reply(runtime: &mut Runtime, host: &mut QueueHost, msg: Msg16, status: u16) -> u16 {
    let mut args = Vec::from(((msg.l_param & 0xffff_0000) | u32::from(status)).to_le_bytes());
    args.extend_from_slice(&msg.hwnd.to_le_bytes());
    args.extend_from_slice(&crate::WM_DDE_ACK.to_le_bytes());
    args.extend_from_slice(&msg.w_param.to_le_bytes());
    call_with_args(runtime, host, b"PostMessage", &args)
}

#[test]
fn public_dde_advise_receive_preview_get_and_callback_stack_keep_the_same_allocation() {
    let (mut runtime, mut host, far) = setup();
    let count = runtime.win16.as_ref().unwrap().global_handles.len();
    assert_eq!(call(&mut runtime, &mut host, b"PeekMessage", far), 1);
    let first = read_msg(&runtime, far);
    for name in [b"PeekMessage".as_slice(), b"GetMessage"] {
        assert_eq!(call(&mut runtime, &mut host, name, far), 1);
        assert_eq!(read_msg(&runtime, far), first);
    }
    assert_eq!(call(&mut runtime, &mut host, b"TranslateMessage", far), 0);
    let state = runtime.win16.as_mut().unwrap();
    assert_eq!(state.global_handles.len(), count + 1);
    let handle = first.l_param as u16;
    assert_eq!(first.l_param >> 16, 42);
    assert_eq!(state.window_handles[&first.hwnd], SERVER);
    assert_eq!(state.window_handles[&first.w_param], CLIENT);
    assert!(!state.owned_window_handles.contains(&first.w_param));
    let info = state.heap.info(state.global_handles[&handle]).unwrap();
    assert_eq!(
        (
            info.size,
            info.allocation_flags & (GMEM_DDESHARE | GMEM_MOVEABLE)
        ),
        (6, GMEM_DDESHARE | GMEM_MOVEABLE)
    );
    assert_eq!(
        state
            .copy_global_bytes(handle, &runtime.memory)
            .unwrap()
            .unwrap(),
        [0x01, 0x80, 1, 0, 0xa5, 0x5a]
    );
    for edited in [
        Msg16 {
            l_param: first.l_param ^ (1 << 16),
            ..first
        },
        Msg16 { time: 0, ..first },
        Msg16 {
            w_param: first.hwnd,
            ..first
        },
    ] {
        assert!(!state.can_dispatch_received_dde_advise(&edited));
    }
    state.window_procedures.insert(
        first.hwnd,
        WindowProcedure {
            address: (u32::from(runtime.cpu.regs.cs) << 16) | u32::from(runtime.cpu.regs.ip()),
            class: crate::Win16HostClass(5),
            instance: runtime.cpu.regs.ds,
        },
    );
    state.window_dispatch_context = Some(runtime.cpu.capture_context());
    let to = (runtime.cpu.regs.cs, 0x12, u32::from(runtime.cpu.regs.sp()));
    let operations = host.operations;
    state
        .begin_dispatch_message(
            &mut runtime.cpu.regs,
            &mut runtime.memory,
            &mut host,
            first,
            to,
        )
        .unwrap();
    let payload = &state.window_callbacks.last().unwrap().payload;
    assert_eq!(
        (payload.message, payload.w_param, payload.l_param),
        (WM_DDE_ADVISE, first.w_param, first.l_param)
    );
    assert_eq!(host.operations, operations);
}

#[test]
fn public_dde_advise_receive_early_reply_preserves_peek_until_remove_without_resurrection() {
    for status in [0u16, 0x8000] {
        let (mut runtime, mut host, far) = setup();
        assert_eq!(call(&mut runtime, &mut host, b"PeekMessage", far), 1);
        let msg = read_msg(&runtime, far);
        let handle = msg.l_param as u16;
        let state = runtime.win16.as_mut().unwrap();
        let allocation = state.global_handles[&handle];
        // An application may answer and release through PM_NOREMOVE.
        if status != 0 {
            assert_eq!(state.global_free(handle).unwrap(), handle);
        }
        assert_eq!(reply(&mut runtime, &mut host, msg, status), 1);
        for name in [b"PeekMessage".as_slice(), b"PeekMessage"] {
            assert_eq!(call(&mut runtime, &mut host, name, far), 1);
            assert_eq!(read_msg(&runtime, far), msg);
            let state = runtime.win16.as_ref().unwrap();
            assert_eq!(state.global_handles.get(&handle), Some(&allocation));
            assert!(!state.can_dispatch_received_dde_advise(&msg));
        }
        let mut args = Vec::from(1u16.to_le_bytes());
        args.extend_from_slice(&[0; 6]);
        args.extend_from_slice(&far.to_le_bytes());
        assert_eq!(
            call_with_args(&mut runtime, &mut host, b"PeekMessage", &args),
            1
        );
        assert_eq!(read_msg(&runtime, far), msg);
        let state = runtime.win16.as_mut().unwrap();
        assert!(!state.global_handles.contains_key(&handle));
        let reused = state
            .global_alloc_with_context(GMEM_MOVEABLE, 6, None, &mut runtime.memory, &mut NoHost)
            .unwrap();
        assert_eq!(reused, handle);
        assert_ne!(state.global_handles[&handle], allocation);
        assert!(!state.can_dispatch_received_dde_advise(&msg));
        assert_eq!(reply(&mut runtime, &mut host, msg, status), 0);
    }
}

#[test]
fn public_dde_advise_receive_reject_defers_locked_copy_until_last_page_unlock() {
    let (mut runtime, mut host, far) = setup();
    assert_eq!(call(&mut runtime, &mut host, b"GetMessage", far), 1);
    let msg = read_msg(&runtime, far);
    let handle = msg.l_param as u16;
    let state = runtime.win16.as_mut().unwrap();
    let allocation = state.global_handles[&handle];
    let selector = state.global_selectors[&handle].raw().0;
    assert_eq!(state.kernel_global_page_lock(selector).unwrap(), 1);
    assert_eq!(reply(&mut runtime, &mut host, msg, 0), 1);
    let state = runtime.win16.as_mut().unwrap();
    assert_eq!(state.global_handles.get(&handle), Some(&allocation));
    assert!(!state.can_dispatch_received_dde_advise(&msg));
    assert_eq!(state.kernel_global_page_unlock(selector).unwrap(), 0);
    assert!(!state.global_handles.contains_key(&handle));
}

#[test]
fn public_dde_advise_native_dispatch_requires_removal_and_retires_only_accepted_options() {
    let (mut runtime, mut host, far) = setup();
    assert_eq!(call(&mut runtime, &mut host, b"PeekMessage", far), 1);
    let msg = read_msg(&runtime, far);
    let handle = msg.l_param as u16;
    let operations = host.operations;
    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
    assert_eq!(host.operations, operations);
    assert_eq!(call(&mut runtime, &mut host, b"GetMessage", far), 1);
    let state = runtime.win16.as_mut().unwrap();
    let generation = state.global_handles[&handle];
    let selector = state.global_selectors[&handle].raw().0;
    assert_eq!(state.kernel_global_page_lock(selector).unwrap(), 1);
    let base = state.heap.info(generation).unwrap().base;
    use guest_core::GuestMemory;
    let operations = host.operations;
    for (offset, original) in [(1, 0x80), (5, 0x5a)] {
        let address = guest_core::PhysAddr(base.0 + offset);
        runtime.memory.write(address, &[!original]).unwrap();
        assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
        assert_eq!(host.operations, operations);
        assert!(host.dispatched.is_none());
        runtime.memory.write(address, &[original]).unwrap();
    }
    host.fail_next_ack = true;
    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
    let actual = host.dispatched.take().unwrap();
    assert_eq!(actual.l_param, host.message.l_param);
    assert_eq!(actual.w_param, 0);
    let state = runtime.win16.as_ref().unwrap();
    assert_eq!(state.global_handles[&handle], generation);
    assert!(
        state
            .public_dde_item_ack_post(msg.w_param, msg.hwnd, msg.l_param & 0xffff_0000)
            .is_some()
    );

    // The WndProc can genuinely return zero. Its confirmed transfer retires
    // the guest's reply right and shadow, even with an identical DX:AX result.
    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
    assert_eq!(
        host.dispatched.take().unwrap().l_param,
        host.message.l_param
    );
    let state = runtime.win16.as_mut().unwrap();
    assert!(!state.can_dispatch_received_dde_advise(&msg));
    assert!(
        state
            .public_dde_item_ack_post(msg.w_param, msg.hwnd, msg.l_param & 0xffff_0000)
            .is_none()
    );
    assert_eq!(state.global_handles[&handle], generation);
    assert_eq!(state.kernel_global_page_unlock(selector).unwrap(), 0);
    assert!(!state.global_handles.contains_key(&handle));
    let operations = host.operations;
    assert_eq!(call(&mut runtime, &mut host, b"DispatchMessage", far), 0);
    assert_eq!(host.operations, operations);
}
