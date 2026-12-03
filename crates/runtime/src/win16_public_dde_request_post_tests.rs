use super::*;

pub(super) fn request(
    r: &mut Runtime,
    host: &mut SenderHost,
    server: u16,
    client: u16,
    item: u16,
    format: u16,
) -> u16 {
    let mut words = Vec::new();
    for value in [format, item, client, crate::WM_DDE_REQUEST, server] {
        words.extend_from_slice(&value.to_le_bytes());
    }
    call_with_args(r, host, b"PostMessage", &words)
}

#[test]
fn public_dde_request_post_null_result_is_retryable_and_nack_matches_the_original_item() {
    let (mut r, client, server) = setup();
    let mut host = SenderHost::default();
    // A registered format, even though the opaque DATA representation is not bridged.
    let format = 0xc572;
    assert_eq!(request(&mut r, &mut host, server, client, ITEM, format), 0);
    let state = r.win16.as_mut().unwrap();
    assert!(!state.posted_dde_request_route_pending(CLIENT, SERVER, ITEM));
    host.reply = Some(Transfer(8));
    assert_eq!(request(&mut r, &mut host, server, client, ITEM, format), 1);
    assert_eq!(host.request_calls, [(SERVER, CLIENT, ITEM, format); 2]);
    let state = r.win16.as_mut().unwrap();
    assert!(!state.reject_posted_dde_request(SERVER, CLIENT, ITEM, Transfer(8)));
    assert!(!state.reject_posted_dde_request(CLIENT, SERVER, ITEM + 1, Transfer(8)));
    assert!(!state.reject_posted_dde_request(CLIENT, SERVER, ITEM, Transfer(7)));
    assert!(!state.settle_posted_dde_request_data(CLIENT, SERVER, ITEM, format - 1, Transfer(8)));
    assert!(state.reject_posted_dde_request(CLIENT, SERVER, ITEM, Transfer(8)));
    assert!(!state.reject_posted_dde_request(CLIENT, SERVER, ITEM, Transfer(8)));
    assert!(!state.posted_dde_request_route_pending(CLIENT, SERVER, ITEM));
}

#[test]
fn public_dde_request_post_same_item_formats_require_one_candidate_for_an_ack() {
    let (mut r, client, server) = setup();
    let mut host = SenderHost {
        reply: Some(Transfer(2)),
        ..Default::default()
    };
    assert_eq!(request(&mut r, &mut host, server, client, 42, 1), 1);
    // Sending a duplicate would give neither a DATA nor an ACK a unique meaning.
    assert_eq!(request(&mut r, &mut host, server, client, 42, 1), 0);
    host.reply = Some(Transfer(3));
    assert_eq!(request(&mut r, &mut host, server, client, 42, 7), 1);
    assert_eq!(
        host.request_calls,
        [(SERVER, CLIENT, 42, 1), (SERVER, CLIENT, 42, 7)]
    );
    let state = r.win16.as_mut().unwrap();
    assert!(!state.reject_posted_dde_request(CLIENT, SERVER, 42, Transfer(2)));
    assert!(!state.reject_posted_dde_request(CLIENT, SERVER, 42, Transfer(3)));
    assert!(!state.settle_posted_dde_request_data(CLIENT, SERVER, 42, 1, Transfer(3)));
    assert!(state.settle_posted_dde_request_data(CLIENT, SERVER, 42, 7, Transfer(3)));
    assert!(state.reject_posted_dde_request(CLIENT, SERVER, 42, Transfer(2)));
}

#[test]
fn public_dde_request_post_accepts_scalar_formats_and_rejects_unowned_senders_or_empty_words() {
    let (mut r, client, server) = setup();
    let mut host = SenderHost {
        reply: Some(Transfer(11)),
        ..Default::default()
    };
    for (to, from, item, format) in [
        (0, client, 42, 1),
        (0xffff, client, 42, 1),
        (server, server, 42, 1),
        (server, 0, 42, 1),
        (server, client, 0, 1),
        (server, client, 42, 0),
    ] {
        assert_eq!(request(&mut r, &mut host, to, from, item, format), 0);
    }
    assert!(host.request_calls.is_empty());
    // CF_BITMAP and a high-bit registered format fit in the two transmitted WORDs.
    assert_eq!(request(&mut r, &mut host, server, client, 42, 2), 1);
    host.reply = Some(Transfer(12));
    assert_eq!(
        request(&mut r, &mut host, server, client, 0xffff, 0xffff),
        1
    );
    assert_eq!(
        host.request_calls,
        [(SERVER, CLIENT, 42, 2), (SERVER, CLIENT, 0xffff, 0xffff)]
    );
}

#[test]
fn public_dde_request_post_peer_may_retire_before_reply_but_a_new_client_never_inherits_pending() {
    let (mut r, client, server) = setup();
    let mut host = SenderHost {
        reply: Some(Transfer(31)),
        ..Default::default()
    };
    assert_eq!(request(&mut r, &mut host, server, client, ITEM, 1), 1);
    let state = r.win16.as_mut().unwrap();
    state.retire_window_handle(server).unwrap();
    assert!(state.posted_dde_request_data_matches(CLIENT, SERVER, ITEM, 1, Transfer(31)));
    state.retire_window_handle(client).unwrap();
    assert!(!state.reject_posted_dde_request(CLIENT, SERVER, ITEM, Transfer(31)));
    let next = state
        .map_window_handle(Win16HostWindow(0x1234_0101), true)
        .unwrap();
    let dst = state
        .map_window_handle(Win16HostWindow(0x5678_0201), false)
        .unwrap();
    host.reply = Some(Transfer(32));
    assert_eq!(request(&mut r, &mut host, dst, next, ITEM, 1), 1);
    assert!(!r.win16.as_ref().unwrap().posted_dde_request_matches(
        CLIENT,
        SERVER,
        ITEM,
        Transfer(32)
    ));
}
