use super::*;
use crate::WM_DDE_POKE;

fn poke(
    runtime: &mut Runtime,
    host: &mut SenderHost,
    to: u16,
    from: u16,
    item: u16,
    block: u16,
) -> u16 {
    try_poke(runtime, host, to, from, item, block).unwrap()
}

fn try_poke(
    runtime: &mut Runtime,
    host: &mut SenderHost,
    to: u16,
    from: u16,
    item: u16,
    block: u16,
) -> Result<u16, RuntimeError> {
    let mut args = Vec::new();
    for word in [block, item, from, WM_DDE_POKE, to] {
        args.extend_from_slice(&word.to_le_bytes());
    }
    try_call_with_args(runtime, host, b"PostMessage", &args)
}

#[test]
fn public_dde_poke_post_copies_text_padding_and_settles_only_the_exact_ack() {
    let (mut runtime, client, server) = setup();
    let mut host = SenderHost::default();
    for (index, (release, positive)) in [(true, true), (false, true), (true, false), (false, false)]
        .into_iter()
        .enumerate()
    {
        let mut bytes = vec![0x35, if release { 0x60 } else { 0x40 }, 1, 0];
        bytes.extend_from_slice(b"A\0B\0\x81");
        let h = alloc(&mut runtime, GMEM_DDESHARE | GMEM_MOVEABLE, &bytes);
        let id = Transfer(index as u64 + 1);
        host.reply = None;
        assert_eq!(poke(&mut runtime, &mut host, server, client, ITEM, h), 0);
        assert_eq!(
            runtime
                .win16
                .as_mut()
                .unwrap()
                .copy_global_bytes(h, &runtime.memory)
                .unwrap(),
            Some(bytes.clone())
        );
        assert!(
            !runtime
                .win16
                .as_ref()
                .unwrap()
                .posted_dde_poke_route_pending(CLIENT, SERVER, ITEM)
        );
        host.reply = Some(id);
        assert_eq!(poke(&mut runtime, &mut host, server, client, ITEM, h), 1);
        assert_eq!(host.poke_calls.last(), Some(&(SERVER, CLIENT, ITEM, bytes)));
        assert_eq!(poke(&mut runtime, &mut host, server, client, ITEM, h), 0);
        let state = runtime.win16.as_mut().unwrap();
        assert!(state.posted_dde_poke_route_pending(CLIENT, SERVER, ITEM));
        assert!(
            !state
                .acknowledge_posted_dde_data(CLIENT, SERVER, ITEM, id, true)
                .unwrap()
        );
        for (src, dst, item, t) in [
            (SERVER, CLIENT, ITEM, id),
            (CLIENT, SERVER, ITEM + 1, id),
            (CLIENT, SERVER, ITEM, Transfer(1234)),
        ] {
            assert!(
                !state
                    .acknowledge_posted_dde_poke(src, dst, item, t, true)
                    .unwrap()
            );
        }
        assert!(state.global_handles.contains_key(&h));
        assert!(
            state
                .acknowledge_posted_dde_poke(CLIENT, SERVER, ITEM, id, positive)
                .unwrap()
        );
        assert!(
            !state
                .acknowledge_posted_dde_poke(CLIENT, SERVER, ITEM, id, positive)
                .unwrap()
        );
        assert_eq!(
            state.global_handles.contains_key(&h),
            !(release && positive)
        );
        if !(release && positive) {
            assert_eq!(state.global_free(h).unwrap(), 0);
        }
    }
    assert_eq!(host.poke_calls.len(), 8);
}

#[test]
fn public_dde_poke_post_preserves_inline_format_bytes_through_negative_ack() {
    let (mut runtime, client, server) = setup();
    let mut host = SenderHost::default();
    let cases: &[(u16, &[u8])] = &[
        (4, b"ID;P"),             // CF_SYLK
        (5, b"TABLE"),            // CF_DIF
        (6, &[0x49, 0x49, 0x2a]), // CF_TIFF
        (7, &[0x82, 0, 0xff]),    // CF_OEMTEXT with padding
        (11, b"RIFF"),            // CF_RIFF
        (12, b"WAVE"),            // CF_WAVE
    ];
    for &(format, value) in cases {
        let mut bytes = vec![0x53, 0x20]; // fRelease with unused bits set
        bytes.extend_from_slice(&format.to_le_bytes());
        bytes.extend_from_slice(value);
        let block = alloc(&mut runtime, GMEM_DDESHARE | GMEM_MOVEABLE, &bytes);
        let id = Transfer(u64::from(format));
        host.reply = Some(id);
        assert_eq!(
            poke(&mut runtime, &mut host, server, client, ITEM, block),
            1
        );
        assert_eq!(
            host.poke_calls.pop(),
            Some((SERVER, CLIENT, ITEM, bytes.clone()))
        );
        let state = runtime.win16.as_mut().unwrap();
        assert!(
            state
                .acknowledge_posted_dde_poke(CLIENT, SERVER, ITEM, id, false)
                .unwrap()
        );
        assert_eq!(
            state.copy_global_bytes(block, &runtime.memory).unwrap(),
            Some(bytes)
        );
        assert_eq!(state.global_free(block).unwrap(), 0);
    }
}

#[test]
fn public_dde_poke_post_rejects_untransportable_and_wrongly_owned_inputs() {
    let (mut runtime, client, server) = setup();
    let mut host = SenderHost {
        reply: Some(Transfer(20)),
        ..Default::default()
    };
    let good = alloc(&mut runtime, GMEM_DDESHARE, &[0, 0, 1, 0, 0]);
    let short = alloc(&mut runtime, GMEM_DDESHARE, &[0, 0, 1]);
    let no_nul = alloc(&mut runtime, GMEM_DDESHARE, &[0, 0, 1, 0, 65]);
    let oem_no_nul = alloc(&mut runtime, GMEM_DDESHARE, &[0, 0, 7, 0, 0x82]);
    let bitmap = alloc(&mut runtime, GMEM_DDESHARE, &[0, 0, 2, 0, 65, 0]);
    let private = alloc(&mut runtime, GMEM_MOVEABLE, &[0, 0, 1, 0, 0]);
    for (to, from, item, block) in [
        (server, client, ITEM, 0),
        (server, client, ITEM, 0x6ffe),
        (server, client, ITEM, short),
        (server, client, ITEM, no_nul),
        (server, client, ITEM, oem_no_nul),
        (server, client, ITEM, bitmap),
        (server, client, ITEM, private),
        (server, client, 0, good),
        (server, server, ITEM, good),
        (0xffff, client, ITEM, good),
    ] {
        assert_eq!(poke(&mut runtime, &mut host, to, from, item, block), 0);
    }
    assert!(host.poke_calls.is_empty());
    assert_eq!(poke(&mut runtime, &mut host, server, client, ITEM, good), 1);
}

#[test]
fn public_dde_poke_post_disallows_aliasing_a_transfer_that_can_free_the_guest_block() {
    let (mut runtime, client, server) = setup();
    let mut host = SenderHost {
        reply: Some(Transfer(7)),
        ..Default::default()
    };
    let h = alloc(
        &mut runtime,
        GMEM_DDESHARE | GMEM_MOVEABLE | GMEM_DISCARDABLE,
        &[0, 0x20, 1, 0, 65, 0],
    );
    let other = alloc(&mut runtime, GMEM_DDESHARE, &[0, 0, 1, 0, 0]);
    assert_eq!(poke(&mut runtime, &mut host, server, client, ITEM, h), 1);
    assert_eq!(
        poke(&mut runtime, &mut host, server, client, ITEM + 1, h),
        0
    );
    assert_eq!(
        post(&mut runtime, &mut host, server, client, ITEM, other),
        0
    );
    assert_eq!(
        post(&mut runtime, &mut host, server, client, ITEM + 1, h),
        0
    );
    let state = runtime.win16.as_mut().unwrap();
    let allocation = state.global_handles[&h];
    assert_ne!(state.global_lock(h, &runtime.memory).unwrap(), 0);
    assert_eq!(state.heap.info(allocation).unwrap().lock_count, 1);
    assert!(
        state
            .acknowledge_posted_dde_poke(CLIENT, SERVER, ITEM, Transfer(7), true)
            .unwrap()
    );
    assert_eq!(state.global_handles.get(&h), Some(&allocation));
    assert_eq!(state.global_unlock(h).unwrap(), 0);
    assert!(!state.global_handles.contains_key(&h));
    assert!(state.global_handles.contains_key(&other));
}

#[test]
fn public_dde_poke_post_detects_zero_or_reissued_live_transfer_id() {
    for duplicate in [false, true] {
        let (mut runtime, client, server) = setup();
        let first = alloc(&mut runtime, GMEM_DDESHARE, &[0, 0x20, 1, 0, b'A', 0]);
        let second = alloc(&mut runtime, GMEM_DDESHARE, &[0, 0x20, 1, 0, b'B', 0]);
        let id = Transfer(if duplicate { 17 } else { 0 });
        let mut host = SenderHost {
            reply: Some(id),
            ..Default::default()
        };
        if duplicate {
            assert_eq!(
                poke(&mut runtime, &mut host, server, client, ITEM, first),
                1
            );
        }
        let error =
            try_poke(&mut runtime, &mut host, server, client, ITEM + 1, second).unwrap_err();
        assert_eq!(error.kind(), crate::DiagnosticKind::InternalInvariant);
        let state = runtime.win16.as_mut().unwrap();
        assert!(!state.posted_dde_poke_matches(CLIENT, SERVER, ITEM + 1, id));
        assert!(state.global_handles.contains_key(&second));
        if duplicate {
            assert!(
                state
                    .acknowledge_posted_dde_poke(CLIENT, SERVER, ITEM, id, true)
                    .unwrap()
            );
            assert!(!state.global_handles.contains_key(&first));
        }
    }
}

#[test]
fn public_dde_poke_post_does_not_free_a_reissued_guest_handle_on_late_ack() {
    let (mut runtime, client, server) = setup();
    let id = Transfer(3);
    let mut host = SenderHost {
        reply: Some(id),
        ..Default::default()
    };
    let flags = GMEM_DDESHARE | GMEM_MOVEABLE;
    let h = alloc(&mut runtime, flags, &[0, 0x20, 1, 0, b'X', 0]);
    assert_eq!(poke(&mut runtime, &mut host, server, client, ITEM, h), 1);
    let state = runtime.win16.as_mut().unwrap();
    let original = state.global_handles[&h];
    assert_eq!(state.global_free(h).unwrap(), 0);
    let replacement = alloc(&mut runtime, flags, b"new owner");
    assert_eq!(replacement, h);
    let state = runtime.win16.as_mut().unwrap();
    assert_ne!(original, state.global_handles[&replacement]);
    assert!(
        state
            .acknowledge_posted_dde_poke(CLIENT, SERVER, ITEM, id, true)
            .unwrap()
    );
    assert_eq!(
        state
            .copy_global_bytes(replacement, &runtime.memory)
            .unwrap()
            .as_deref(),
        Some(&b"new owner"[..])
    );
}

#[test]
fn public_dde_poke_post_allows_two_borrows_and_keeps_their_receipts_bound_to_the_task() {
    let (mut runtime, client, server) = setup();
    let h = alloc(&mut runtime, GMEM_DDESHARE, &[0, 0, 1, 0, 0]);
    let mut host = SenderHost {
        reply: Some(Transfer(11)),
        ..Default::default()
    };
    assert_eq!(poke(&mut runtime, &mut host, server, client, ITEM, h), 1);
    host.reply = Some(Transfer(12));
    assert_eq!(
        poke(&mut runtime, &mut host, server, client, ITEM + 1, h),
        1
    );
    let state = runtime.win16.as_mut().unwrap();
    let first = state.tasks.current().unwrap();
    let second = guest_core::OwnerId(0x111);
    let task = state.current_task_handle().unwrap();
    let generation = state
        .selectors
        .reference(guest_core::Selector(task))
        .unwrap()
        .generation();
    state.user_task_queue = Some((first, task, generation, crate::Win16HostTaskQueue(61)));
    state.tasks.create(second, Some(first)).unwrap();
    state.tasks.dispatch(second).unwrap();
    assert!(
        !state
            .acknowledge_posted_dde_poke(CLIENT, SERVER, ITEM, Transfer(11), true)
            .unwrap()
    );
    assert_eq!(
        poke(&mut runtime, &mut host, server, client, ITEM + 2, h),
        0
    );
    let state = runtime.win16.as_mut().unwrap();
    state.tasks.dispatch(first).unwrap();
    for (item, id) in [(ITEM + 1, Transfer(12)), (ITEM, Transfer(11))] {
        assert!(
            state
                .acknowledge_posted_dde_poke(CLIENT, SERVER, item, id, true)
                .unwrap()
        );
    }
    assert_eq!(state.global_free(h).unwrap(), 0);
    assert_eq!(host.poke_calls.len(), 2);
}

#[test]
fn public_dde_poke_post_and_data_can_each_have_the_first_native_transfer_id() {
    for poke_first in [false, true] {
        let (mut runtime, client, server) = setup();
        let id = Transfer(1);
        let mut host = SenderHost {
            reply: Some(id),
            ..Default::default()
        };
        let poke_block = alloc(&mut runtime, GMEM_DDESHARE, &[0, 0x20, 1, 0, b'P', 0]);
        let data_block = alloc(&mut runtime, GMEM_DDESHARE, &[0, 0xa0, 1, 0, b'D', 0]);
        let data_item = ITEM + 1;
        let data_args = [data_block, data_item, client, crate::WM_DDE_DATA, server]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        for send_poke in [poke_first, !poke_first] {
            let result = if send_poke {
                poke(&mut runtime, &mut host, server, client, ITEM, poke_block)
            } else {
                call_with_args(&mut runtime, &mut host, b"PostMessage", &data_args)
            };
            assert_eq!(result, 1);
        }
        let state = runtime.win16.as_mut().unwrap();
        for ack_poke in [poke_first, !poke_first] {
            if ack_poke {
                assert!(
                    state
                        .acknowledge_posted_dde_poke(CLIENT, SERVER, ITEM, id, true)
                        .unwrap()
                );
                assert!(!state.global_handles.contains_key(&poke_block));
                assert_eq!(
                    state.posted_dde_data_matches(CLIENT, SERVER, data_item, id),
                    poke_first
                );
                assert_eq!(state.global_handles.contains_key(&data_block), poke_first);
            } else {
                assert!(
                    state
                        .acknowledge_posted_dde_data(CLIENT, SERVER, data_item, id, true)
                        .unwrap()
                );
                assert!(!state.global_handles.contains_key(&data_block));
                assert_eq!(
                    state.posted_dde_poke_matches(CLIENT, SERVER, ITEM, id),
                    !poke_first
                );
                assert_eq!(state.global_handles.contains_key(&poke_block), !poke_first);
            }
        }
    }
}

#[test]
fn public_dde_poke_post_allows_overlapping_warm_data_that_needs_no_ack() {
    for (warm_ack, reply) in [
        (false, Some(Transfer(1))),
        (false, None),
        (true, Some(Transfer(1))),
    ] {
        let (mut runtime, client, server) = setup();
        let id = Transfer(1);
        let mut host = SenderHost {
            reply: Some(id),
            ..Default::default()
        };
        let h = alloc(&mut runtime, GMEM_DDESHARE, &[0, 0x20, 1, 0, b'P', 0]);
        assert_eq!(poke(&mut runtime, &mut host, server, client, ITEM, h), 1);
        let args = [0, ITEM, client, crate::WM_DDE_DATA, server]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        host.reply = reply;
        host.warm_ack = warm_ack;
        let data = try_call_with_args(&mut runtime, &mut host, b"PostMessage", &args);
        if warm_ack {
            // This deliberately faulty host claims it posted a second indistinguishable ACK.
            assert_eq!(
                data.unwrap_err().kind(),
                crate::DiagnosticKind::InternalInvariant
            );
        } else {
            assert_eq!(data.unwrap(), u16::from(reply.is_some()));
        }
        assert_eq!(host.data_calls, [(SERVER, CLIENT, ITEM, None)]);
        let state = runtime.win16.as_mut().unwrap();
        assert!(!state.posted_dde_data_route_pending(CLIENT, SERVER, ITEM));
        assert!(
            state
                .acknowledge_posted_dde_poke(CLIENT, SERVER, ITEM, id, true)
                .unwrap()
        );
        assert!(!state.global_handles.contains_key(&h));
    }
}
