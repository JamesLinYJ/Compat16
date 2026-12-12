use super::*;
use crate::WM_DDE_DATA;

fn data_fixture() -> (Runtime, u16, u16) {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], b"DATA.NE").unwrap();
    let state = runtime.win16.as_mut().unwrap();
    let server = state.map_window_handle(SERVER, true).unwrap();
    let client = state.map_window_handle(CLIENT, false).unwrap();
    (runtime, server, client)
}

fn data_post(
    runtime: &mut Runtime,
    host: &mut SenderHost,
    client: u16,
    server: u16,
    item: u16,
    handle: u16,
) -> u16 {
    let mut args = Vec::from(handle.to_le_bytes());
    for word in [item, server, WM_DDE_DATA, client] {
        args.extend_from_slice(&word.to_le_bytes());
    }
    call_with_args(runtime, host, b"PostMessage", &args)
}

#[test]
fn public_dde_data_post_preserves_petzold_snapshot_and_settles_only_the_exact_ack() {
    let (mut r, server, client) = data_fixture();
    let bytes = b"\x00\xa0\x01\x003656056\r\n\x00";
    let h = alloc(&mut r, GMEM_DDESHARE | GMEM_MOVEABLE, bytes);
    let mut host = SenderHost::default();
    assert_eq!(data_post(&mut r, &mut host, client, server, ITEM, h), 0);
    let state = r.win16.as_mut().unwrap();
    assert_eq!(
        state.copy_global_bytes(h, &r.memory).unwrap().as_deref(),
        Some(bytes.as_slice())
    );
    assert!(!state.posted_dde_data_route_pending(SERVER, CLIENT, ITEM));
    host.reply = Some(Transfer(1));
    assert_eq!(data_post(&mut r, &mut host, client, server, ITEM, h), 1);
    assert_eq!(
        host.data_calls,
        vec![(CLIENT, SERVER, ITEM, Some(bytes.to_vec())); 2]
    );
    let state = r.win16.as_mut().unwrap();
    for (s, c, i, id) in [
        (CLIENT, SERVER, ITEM, Transfer(1)),
        (SERVER, CLIENT, ITEM + 1, Transfer(1)),
        (SERVER, CLIENT, ITEM, Transfer(2)),
    ] {
        assert!(
            !state
                .acknowledge_posted_dde_data(s, c, i, id, true)
                .unwrap()
        );
    }
    assert!(
        state
            .acknowledge_posted_dde_data(SERVER, CLIENT, ITEM, Transfer(1), false)
            .unwrap()
    );
    assert!(
        !state
            .acknowledge_posted_dde_data(SERVER, CLIENT, ITEM, Transfer(1), true)
            .unwrap()
    );
    assert!(state.global_handles.contains_key(&h));
    host.reply = Some(Transfer(2));
    assert_eq!(data_post(&mut r, &mut host, client, server, ITEM, h), 1);
    let state = r.win16.as_mut().unwrap();
    assert!(
        state
            .acknowledge_posted_dde_data(SERVER, CLIENT, ITEM, Transfer(2), true)
            .unwrap()
    );
    assert!(!state.global_handles.contains_key(&h));
}

#[test]
fn public_dde_data_post_warm_notification_without_subscription_and_invalid_envelopes() {
    let (mut r, server, client) = data_fixture();
    let mut host = SenderHost {
        reply: Some(Transfer(13)),
        ..Default::default()
    };
    assert_eq!(data_post(&mut r, &mut host, client, server, 42, 0), 1);
    assert_eq!(host.data_calls, [(CLIENT, SERVER, 42, None)]);
    assert!(
        !r.win16
            .as_ref()
            .unwrap()
            .posted_dde_data_route_pending(SERVER, CLIENT, 42)
    );
    let without_nul = alloc(
        &mut r,
        GMEM_DDESHARE | GMEM_MOVEABLE,
        b"\x00\xa0\x07\x00ABC",
    );
    let bitmap = alloc(
        &mut r,
        GMEM_DDESHARE | GMEM_MOVEABLE,
        &[0, 0xa0, 2, 0, 79, 0],
    );
    let short = alloc(&mut r, GMEM_DDESHARE | GMEM_MOVEABLE, &[0, 0, 1]);
    let private = alloc(&mut r, GMEM_MOVEABLE, &[0, 0, 1, 0, 0]);
    for (to, from, item, h) in [
        (client, server, ITEM, without_nul),
        (client, server, ITEM, bitmap),
        (client, server, ITEM, private),
        (client, server, ITEM, short),
        (client, server, ITEM, 0x6ffe),
        (client, client, ITEM, 0),
        (0, server, ITEM, 0),
        (0xffff, server, ITEM, 0),
        (client, server, 0, 0),
    ] {
        assert_eq!(data_post(&mut r, &mut host, to, from, item, h), 0);
    }
    assert_eq!(host.data_calls.len(), 1);
}

#[test]
fn public_dde_data_post_noack_and_borrowed_payloads_preserve_allocation_and_release_rules() {
    let (mut r, server, client) = data_fixture();
    let mut host = SenderHost::default();
    for (id, flags, ack, retain) in [
        (1, 0x3000u16, false, false),
        (2, 0x1000, false, true),
        (3, 0x9000, true, true),
    ] {
        let mut bytes = Vec::from(flags.to_le_bytes());
        bytes.extend_from_slice(&[7, 0, 0, 0xab, 0x01]);
        let h = alloc(&mut r, GMEM_DDESHARE, &bytes);
        host.reply = Some(Transfer(id));
        assert_eq!(data_post(&mut r, &mut host, client, server, ITEM, h), 1);
        assert_eq!(
            host.data_calls.last(),
            Some(&(CLIENT, SERVER, ITEM, Some(bytes.clone())))
        );
        let state = r.win16.as_mut().unwrap();
        assert_eq!(
            state.posted_dde_data_route_pending(SERVER, CLIENT, ITEM),
            ack
        );
        if ack {
            assert!(
                state
                    .acknowledge_posted_dde_data(SERVER, CLIENT, ITEM, Transfer(id), true)
                    .unwrap()
            );
        }
        assert_eq!(state.global_handles.contains_key(&h), retain);
        if retain {
            assert_eq!(state.global_free(h).unwrap(), 0);
        }
    }
}

#[test]
fn public_dde_data_post_deferred_release_does_not_free_a_reused_handle() {
    let (mut r, server, client) = data_fixture();
    let bytes = [0, 0xa0, 4, 0, 0xde, 0xad];
    let mut host = SenderHost {
        reply: Some(Transfer(5)),
        ..Default::default()
    };
    let h = alloc(
        &mut r,
        GMEM_DDESHARE | GMEM_MOVEABLE | GMEM_DISCARDABLE,
        &bytes,
    );
    let state = r.win16.as_mut().unwrap();
    assert_ne!(state.global_lock(h, &r.memory).unwrap(), 0);
    assert_eq!(data_post(&mut r, &mut host, client, server, 42, h), 1);
    assert_eq!(data_post(&mut r, &mut host, client, server, 43, h), 0);
    let state = r.win16.as_mut().unwrap();
    assert!(
        state
            .acknowledge_posted_dde_data(SERVER, CLIENT, 42, Transfer(5), true)
            .unwrap()
    );
    assert!(state.global_handles.contains_key(&h));
    assert_eq!(state.global_unlock(h).unwrap(), 0);
    assert!(!state.global_handles.contains_key(&h));
    let h = alloc(&mut r, GMEM_DDESHARE | GMEM_MOVEABLE, &bytes);
    host.reply = Some(Transfer(6));
    assert_eq!(data_post(&mut r, &mut host, client, server, 42, h), 1);
    let state = r.win16.as_mut().unwrap();
    let old = state.global_handles[&h];
    assert_eq!(state.global_free(h).unwrap(), 0);
    let replacement = alloc(&mut r, GMEM_DDESHARE | GMEM_MOVEABLE, b"replacement");
    let state = r.win16.as_mut().unwrap();
    assert_eq!(h, replacement);
    assert_ne!(old, state.global_handles[&h]);
    assert!(
        state
            .acknowledge_posted_dde_data(SERVER, CLIENT, 42, Transfer(6), true)
            .unwrap()
    );
    assert_eq!(
        state.copy_global_bytes(h, &r.memory).unwrap().as_deref(),
        Some(b"replacement".as_slice())
    );
}

#[test]
fn public_dde_data_post_confirmed_warm_ack_is_bound_to_recipient_item_and_task() {
    let (mut r, server, client) = data_fixture();
    let mut host = SenderHost {
        warm_ack: true,
        reply: Some(Transfer(41)),
        ..Default::default()
    };
    assert_eq!(data_post(&mut r, &mut host, client, server, 42, 0), 1);
    assert_eq!(host.data_calls, [(CLIENT, SERVER, 42, None)]);
    let state = r.win16.as_mut().unwrap();
    assert!(state.posted_dde_data_route_pending(SERVER, CLIENT, 42));
    assert!(
        !state
            .acknowledge_posted_dde_data(SERVER, CLIENT, 43, Transfer(41), true)
            .unwrap()
    );
    assert!(
        state
            .acknowledge_posted_dde_data(SERVER, CLIENT, 42, Transfer(41), true)
            .unwrap()
    );
    assert!(
        !state
            .acknowledge_posted_dde_data(SERVER, CLIENT, 42, Transfer(41), true)
            .unwrap()
    );
}
