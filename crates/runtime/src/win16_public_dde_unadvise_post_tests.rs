use super::*;
use crate::win16_host_message_calls::DdeScalarPost;
use crate::win16_runtime::windows::WindowReturn;
use win16_abi::dde_abi::DdeItemFormat16;

fn unadvise(
    runtime: &mut Runtime,
    host: &mut SenderHost,
    receiver: u16,
    sender: u16,
    item: u16,
    format: u16,
) -> u16 {
    let mut args = Vec::new();
    for word in [format, item, sender, crate::WM_DDE_UNADVISE, receiver] {
        args.extend_from_slice(&word.to_le_bytes());
    }
    call_with_args(runtime, host, b"PostMessage", &args)
}

#[test]
fn public_dde_unadvise_post_preserves_both_words_including_independent_wildcards() {
    let (mut r, client, server) = setup();
    let mut host = SenderHost::default();
    for (n, (item, format)) in [(42, 0xc579), (42, 0), (0, 0xffff), (0, 0)]
        .into_iter()
        .enumerate()
    {
        let transfer = Transfer(n as u64 + 1);
        host.reply = Some(transfer);
        assert_eq!(unadvise(&mut r, &mut host, server, client, item, format), 1);
        let s = r.win16.as_mut().unwrap();
        assert!(!s.posted_dde_request_data_matches(CLIENT, SERVER, item, format, transfer));
        assert!(s.settle_posted_dde_unadvise(CLIENT, SERVER, item, transfer));
        assert!(!s.settle_posted_dde_unadvise(CLIENT, SERVER, item, transfer));
    }
    assert_eq!(
        host.unadvise_calls,
        [
            (SERVER, CLIENT, 42, 0xc579),
            (SERVER, CLIENT, 42, 0),
            (SERVER, CLIENT, 0, 0xffff),
            (SERVER, CLIENT, 0, 0),
        ]
    );
}

#[test]
fn public_dde_unadvise_post_failure_retry_and_window_identity_control_the_receipt() {
    let (mut r, client, server) = setup();
    let mut host = SenderHost::default();
    for (to, from) in [(server, server), (server, 0), (0, client), (0xffff, client)] {
        assert_eq!(unadvise(&mut r, &mut host, to, from, 0, 0), 0);
    }
    assert!(host.unadvise_calls.is_empty());
    assert_eq!(unadvise(&mut r, &mut host, server, client, ITEM, 7), 0);
    assert!(
        !r.win16
            .as_ref()
            .unwrap()
            .posted_dde_unadvise_route_pending(CLIENT, SERVER, ITEM)
    );
    host.reply = Some(Transfer(9));
    assert_eq!(unadvise(&mut r, &mut host, server, client, ITEM, 7), 1);
    let s = r.win16.as_mut().unwrap();
    assert!(!s.settle_posted_dde_unadvise(SERVER, CLIENT, ITEM, Transfer(9)));
    assert!(!s.settle_posted_dde_unadvise(CLIENT, SERVER, 0, Transfer(9)));
    assert!(!s.settle_posted_dde_unadvise(CLIENT, SERVER, ITEM, Transfer(10)));
    s.retire_window_handle(server).unwrap();
    assert!(s.posted_dde_unadvise_matches(CLIENT, SERVER, ITEM, Transfer(9)));
    s.retire_window_handle(client).unwrap();
    assert!(!s.posted_dde_unadvise_route_pending(CLIENT, SERVER, ITEM));
}

#[test]
fn public_dde_unadvise_post_only_excludes_transactions_sharing_the_ack_item() {
    let (mut r, client, server) = setup();
    let mut host = SenderHost {
        reply: Some(Transfer(8)),
        ..Default::default()
    };
    assert_eq!(unadvise(&mut r, &mut host, server, client, ITEM, 0), 1);
    assert_eq!(unadvise(&mut r, &mut host, server, client, ITEM, 1), 0);
    assert_eq!(
        request::request(&mut r, &mut host, server, client, ITEM, 1),
        0
    );
    let options = alloc(&mut r, GMEM_DDESHARE | GMEM_MOVEABLE, &[0, 0, 1, 0]);
    assert_eq!(post(&mut r, &mut host, server, client, ITEM, options), 0);
    host.reply = Some(Transfer(9));
    assert_eq!(
        request::request(&mut r, &mut host, server, client, 42, 7),
        1
    );
    assert_eq!(unadvise(&mut r, &mut host, server, client, 42, 1), 0);
    host.reply = Some(Transfer(10));
    assert_eq!(unadvise(&mut r, &mut host, server, client, 0, 1), 1);
    let s = r.win16.as_mut().unwrap();
    assert!(s.settle_posted_dde_unadvise(CLIENT, SERVER, ITEM, Transfer(8)));
    assert!(s.settle_posted_dde_unadvise(CLIENT, SERVER, 0, Transfer(10)));
    assert!(s.reject_posted_dde_request(CLIENT, SERVER, 42, Transfer(9)));
    assert_eq!(host.unadvise_calls.len(), 2);
    assert!(host.calls.is_empty());
}

#[test]
fn public_dde_unadvise_post_reserves_original_ack_identity_during_reentry() {
    let (mut r, client, server) = setup();
    let state = r.win16.as_mut().unwrap();
    let args = DdeItemFormat16 {
        item: ITEM,
        format: 0,
    }
    .to_lparam();
    let (_, continuation) = state
        .prepare_public_dde_scalar_post(DdeScalarPost::Unadvise, server, client, args)
        .unwrap();
    state.window_dispatch_context = Some(r.cpu.capture_context());
    state
        .push_window_operation(
            r.cpu.regs.clone(),
            (r.cpu.regs.cs, 0x12, 0x80),
            WindowReturn::MessageCall(continuation),
        )
        .unwrap();
    // The host has not returned a transfer identity. Nested guest posting must
    // still see the reservation, but the placeholder cannot authorize an ACK.
    assert!(state.posted_dde_unadvise_route_pending(CLIENT, SERVER, ITEM));
    assert!(!state.posted_dde_unadvise_matches(CLIENT, SERVER, ITEM, Transfer(1)));
    let mut host = SenderHost::default();
    assert_eq!(unadvise(&mut r, &mut host, server, client, ITEM, 7), 0);
    assert_eq!(
        request::request(&mut r, &mut host, server, client, ITEM, 7),
        0
    );
    assert!(host.request_calls.is_empty());
    assert!(host.unadvise_calls.is_empty());
}

#[test]
fn public_dde_unadvise_post_cannot_take_another_tasks_owned_window_on_reschedule() {
    let (mut r, client, server) = setup();
    let state = r.win16.as_mut().unwrap();
    let first = state.tasks.current().unwrap();
    let second = guest_core::OwnerId(0x111);
    let task = state.current_task_handle().unwrap();
    let generation = state
        .selectors
        .reference(guest_core::Selector(task))
        .unwrap()
        .generation();
    state.tasks.create(second, Some(first)).unwrap();
    let raw = DdeItemFormat16 { item: 0, format: 0 }.to_lparam();
    // Two unbound tasks cannot establish which one owns the USER worker.
    assert!(
        state
            .prepare_public_dde_scalar_post(DdeScalarPost::Unadvise, server, client, raw)
            .is_none()
    );
    state.user_task_queue = Some((first, task, generation, crate::Win16HostTaskQueue(61)));
    state.tasks.dispatch(second).unwrap();
    let mut host = SenderHost {
        reply: Some(Transfer(71)),
        ..Default::default()
    };
    assert_eq!(unadvise(&mut r, &mut host, server, client, 0, 0), 0);
    assert!(host.unadvise_calls.is_empty());
    r.win16.as_mut().unwrap().tasks.dispatch(first).unwrap();
    assert_eq!(unadvise(&mut r, &mut host, server, client, 0, 0), 1);
}
