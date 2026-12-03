//! Targeted DATA transfers between isolated hidden windows on a real USER thread.
use super::super::super::super::{
    win16_guest_notifications, win16_message_loop, win16_public_dde_advise as bridge,
    win16_public_dde_advise_ack as ack, win16_public_dde_data as data,
};
use super::*;
use crate::windows::win16_classic_dde_wire as wire;
use runtime::{
    WM_DDE_ACK, WM_DDE_ADVISE, WM_DDE_DATA, Win16DdeItemAck, Win16DdeItemAckKind as Kind,
    Win16MessageFilter, Win16MessageParam, Win16MessageSource, Win16MessageWindow,
};
use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL};
use windows_sys::Win32::UI::WindowsAndMessaging::{PM_NOREMOVE, PM_REMOVE, PeekMessageW};

fn read(hwnd: HWND, msg: u16, remove: bool) -> MSG {
    let mut native = MSG::default();
    let m = u32::from(msg);
    // SAFETY: The test owns this exact HWND and the writable MSG.
    assert_ne!(
        unsafe {
            PeekMessageW(
                &mut native,
                hwnd,
                m,
                m,
                if remove { PM_REMOVE } else { PM_NOREMOVE },
            )
        },
        0
    );
    native
}

fn text(flags: u16) -> Vec<u8> {
    let mut bytes = win16_abi::dde_abi::DdeData16 { flags, format: 1 }
        .encode()
        .to_vec();
    bytes.extend_from_slice(b"10:00\r\n\0padding");
    bytes
}

thread_local! { static NATIVE_DATA: RefCell<Vec<Option<Vec<u8>>>> = const {RefCell::new(Vec::new())}; }

unsafe extern "system" fn receive_native(hwnd: HWND, msg: u32, w: usize, l: isize) -> isize {
    if msg == u32::from(WM_DDE_DATA) {
        let Ok((raw, _)) = wire::unpack_and_free(WM_DDE_DATA, l) else {
            return 0;
        };
        let bytes = if raw == 0 {
            None
        } else {
            let handle = raw as HGLOBAL;
            let Ok(bytes) = wire::snapshot_global_block(handle) else {
                return 0;
            };
            let Some(header) = win16_abi::dde_abi::DdeData16::decode_prefix(&bytes) else {
                return 0;
            };
            if header.release_after_receive() {
                if header.format == 8 {
                    let Some(encoded) = bytes
                        .get(4..4 + size_of::<usize>())
                        .and_then(|s| s.try_into().ok())
                    else {
                        return 0;
                    };
                    let nested = usize::from_ne_bytes(encoded) as HGLOBAL;
                    let Ok(dib) = wire::snapshot_global_block(nested) else {
                        return 0;
                    };
                    // SAFETY: This native CF_DIB receiver accepts the actual nested HGLOBAL.
                    unsafe { GlobalFree(nested) };
                    NATIVE_DATA.with_borrow_mut(|items| items.push(Some(dib)));
                }
                // SAFETY: The original fRelease=1 envelope was transferred to this native receiver.
                unsafe { GlobalFree(handle) };
            }
            Some(bytes)
        };
        NATIVE_DATA.with_borrow_mut(|items| items.push(bytes));
        return 23;
    }
    // SAFETY: Forward the unchanged invocation to the native default procedure.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

#[test]
#[ignore = "requires Windows USER; all DATA and ACK posts are directed to hidden test windows"]
fn hot_data_preserves_header_and_payload_and_selects_the_sdk_release_owner_on_ack() {
    on_worker(|state| {
        let class = RegisteredClass::new(Some(receive_native));
        let mut windows = HiddenWindows::new(state);
        let (sender, source) = windows.create(class.0.as_ptr());
        let (receiver, destination) = windows.create(class.0.as_ptr());
        let item = 37;
        for (flags, status) in [
            (0xb117, 0x8110),
            (0xa000, 0x4003),
            (0x9000, 0x8105),
            (0x8000, 0x4071),
        ] {
            let bytes = text(flags);
            let (outgoing, warm) = data::post(state, receiver, sender, item, Some(&bytes))
                .unwrap()
                .unwrap();
            assert!(!warm);
            assert!(
                bridge::post(state, receiver, sender, item, &[0, 0, 1, 0])
                    .unwrap()
                    .is_none()
            );
            let peek = bridge::queued(state, &read(destination, WM_DDE_DATA, false), false)
                .unwrap()
                .unwrap();
            let preview = peek.dde_data.unwrap();
            assert!(preview.bytes.as_ref().unwrap().starts_with(&bytes));
            assert!(!preview.native_removed && !preview.acknowledge_notification);
            let delivery = bridge::queued(state, &read(destination, WM_DDE_DATA, true), true)
                .unwrap()
                .unwrap();
            let data = delivery.dde_data.unwrap();
            assert_eq!(data.receipt, preview.receipt);
            assert_eq!(data.bytes, preview.bytes);
            assert!(data.native_removed);
            let reply = Win16DdeItemAck {
                kind: Kind::Data,
                peer: receiver,
                item,
                status,
                transfer: data.receipt,
            };
            assert!(ack::post_item(state, sender, reply).unwrap());
            let answer = ack::queued(state, &read(source, WM_DDE_ACK, true), true)
                .unwrap()
                .unwrap();
            assert_eq!(
                answer.l_param,
                Win16MessageParam::DdeDataAck {
                    peer: receiver,
                    item,
                    status,
                    transfer: outgoing
                }
            );
        }
        assert!(
            data::post(state, receiver, sender, item, Some(&text(0)))
                .unwrap()
                .is_none()
        );
        for bad in [&[0, 0x20, 1, 0, b'X'][..], &[0, 0x20, 8, 0, 0, 0][..]] {
            assert!(
                data::post(state, receiver, sender, item, Some(bad))
                    .unwrap()
                    .is_none()
            );
        }
    });
}

#[test]
#[ignore = "requires Windows USER; replays the original DATA only to its hidden native WndProc"]
fn one_native_dispatch_receives_unacknowledged_inline_data_and_unknown_warm_notifications() {
    on_worker(|state| {
        let class = RegisteredClass::new(Some(receive_native));
        let mut windows = HiddenWindows::new(state);
        let (sender, _) = windows.create(class.0.as_ptr());
        let (receiver, destination) = windows.create(class.0.as_ptr());
        let item = 41;
        let bytes = text(0x2000);
        for input in [Some(bytes.as_slice()), None] {
            let (_, ack_warm) = data::post(state, receiver, sender, item, input)
                .unwrap()
                .unwrap();
            assert!(!ack_warm);
            let source = bridge::queued(state, &read(destination, WM_DDE_DATA, true), true)
                .unwrap()
                .unwrap();
            let copy = source.dde_data.unwrap();
            assert_eq!(copy.bytes.is_some(), input.is_some());
            assert!(
                state
                    .borrow()
                    .public_dde_data
                    .incoming_id(receiver, sender, item)
                    .is_none()
            );
            let original = source.message.unwrap();
            let origin = runtime::Win16HostQueuedMessage {
                source: Win16MessageSource::GuestMessage,
                point: runtime::Win16HostPoint {
                    x: i32::from(original.point.x as i16),
                    y: i32::from(original.point.y as i16),
                },
                ..original
            };
            assert_eq!(bridge::dispatch(state, origin), 23);
            assert_eq!(bridge::dispatch(state, origin), 0);
        }
        let seen = NATIVE_DATA.take();
        assert_eq!(seen.len(), 2);
        assert!(seen[0].as_ref().unwrap().starts_with(&bytes));
        assert_eq!(seen[1], None);
    });
}

#[test]
#[ignore = "requires Windows USER; confirms a warm link and terminates only the test conversation"]
fn accepted_warm_subscription_can_require_an_ack_even_when_the_data_handle_is_null() {
    on_worker(|state| {
        let class = RegisteredClass::new(Some(receive_native));
        let mut windows = HiddenWindows::new(state);
        let (client, c) = windows.create(class.0.as_ptr());
        let (server, s) = windows.create(class.0.as_ptr());
        let item = 52;
        let initial = bridge::post(state, server, client, item, &[0, 0xc0, 1, 0])
            .unwrap()
            .unwrap();
        let advise = bridge::queued(state, &read(s, WM_DDE_ADVISE, true), true)
            .unwrap()
            .unwrap()
            .dde_advise
            .unwrap();
        assert!(
            ack::post_item(
                state,
                client,
                Win16DdeItemAck {
                    kind: Kind::Advise,
                    peer: server,
                    item,
                    status: 0x8000,
                    transfer: advise.receipt
                }
            )
            .unwrap()
        );
        let setup = ack::queued(state, &read(c, WM_DDE_ACK, true), true)
            .unwrap()
            .unwrap();
        assert!(
            matches!(setup.l_param,Win16MessageParam::DdeAdviseAck{transfer,..} if transfer==initial)
        );
        let (update, expects_ack) = data::post(state, client, server, item, None)
            .unwrap()
            .unwrap();
        assert!(expects_ack);
        let first = bridge::queued(state, &read(c, WM_DDE_DATA, false), false)
            .unwrap()
            .unwrap()
            .dde_data
            .unwrap();
        assert!(first.acknowledge_notification);
        assert_eq!(first.bytes, None);
        let removed = bridge::queued(state, &read(c, WM_DDE_DATA, true), true)
            .unwrap()
            .unwrap()
            .dde_data
            .unwrap();
        assert_eq!(first.receipt, removed.receipt);
        assert!(
            ack::post_item(
                state,
                server,
                Win16DdeItemAck {
                    kind: Kind::Data,
                    peer: client,
                    item,
                    status: 0x8000,
                    transfer: removed.receipt
                }
            )
            .unwrap()
        );
        let reply = ack::queued(state, &read(s, WM_DDE_ACK, true), true)
            .unwrap()
            .unwrap();
        assert!(
            matches!(reply.l_param,Win16MessageParam::DdeDataAck{transfer,..} if transfer==update)
        );
        assert!(win16_public_dde::post_terminate(state, server, client));
        assert_eq!(
            state
                .borrow()
                .public_dde_advise
                .links
                .warm_ack(server, client, item),
            None
        );
    });
}

#[test]
#[ignore = "requires Windows USER; a hidden native-only receiver owns both CF_DIB objects"]
fn native_only_window_receives_the_original_nested_dib_without_guest_handle_projection() {
    on_worker(|state| {
        let class = RegisteredClass::new(Some(receive_native));
        let mut windows = HiddenWindows::new(state);
        let (_, from) = windows.create(class.0.as_ptr());
        let (receiver, to) = windows.create(class.0.as_ptr());
        let mut bitmap = [0u8; 44];
        bitmap[..4].copy_from_slice(&40u32.to_le_bytes());
        bitmap[4..8].copy_from_slice(&1i32.to_le_bytes());
        bitmap[8..12].copy_from_slice(&1i32.to_le_bytes());
        bitmap[12..14].copy_from_slice(&1u16.to_le_bytes());
        bitmap[14..16].copy_from_slice(&24u16.to_le_bytes());
        bitmap[40..43].copy_from_slice(&[1, 2, 3]);
        let mut inner = wire::NativeGlobalBlockLease::copy_from(&bitmap).unwrap();
        let mut outside = vec![0, 0x20, 8, 0];
        outside.extend_from_slice(&(inner.handle() as usize).to_ne_bytes());
        let mut outer = wire::NativeGlobalBlockLease::copy_from(&outside).unwrap();
        let mut packet =
            wire::PackedDdeLParam::new(WM_DDE_DATA, outer.handle() as usize, 1).unwrap();
        // SAFETY: Both genuine native HGLOBALs belong to this hidden recipient on success.
        assert_ne!(
            unsafe { PostMessageW(to, u32::from(WM_DDE_DATA), from as usize, packet.value()) },
            0
        );
        packet.transfer_to_receiver();
        inner.transfer_to_receiver();
        outer.transfer_to_receiver();
        let queue = win16_guest_notifications::bind_task_queue(guest_core::OwnerId(1), 0x80, 1)
            .unwrap()
            .unwrap();
        let filter = Win16MessageFilter {
            window: Win16MessageWindow::Window(receiver),
            min_message: WM_DDE_DATA,
            max_message: WM_DDE_DATA,
            task_queue: Some(queue),
        };
        assert!(matches!(
            win16_message_loop::peek_message(state, filter, 0).unwrap(),
            win16_message_loop::MessagePoll::Empty
        ));
        let captures = NATIVE_DATA.take();
        assert_eq!(captures.len(), 2);
        assert!(captures[0].as_ref().unwrap().starts_with(&bitmap));
    });
}

#[test]
#[ignore = "requires Windows USER; checks POKE and ACK only between two hidden test windows"]
fn poke_peeks_preserve_tail_and_the_sdk_selects_one_global_free_owner() {
    use runtime::WM_DDE_POKE;
    use windows_sys::Win32::System::Memory::GlobalSize;

    on_worker(|state| {
        let class = RegisteredClass::new(Some(receive_native));
        let mut windows = HiddenWindows::new(state);
        let (sender, source) = windows.create(class.0.as_ptr());
        let (receiver, destination) = windows.create(class.0.as_ptr());
        let item = 51;
        for release in [false, true] {
            for status in [0x8115u16, 0x4017] {
                let positive = status & 0x8000 != 0;
                let bytes = [0x5a, if release { 0x20 } else { 0 }, 1, 0, 0xe9, 0, 0xaa];
                let (sent, _) = bridge::post_payload(
                    state,
                    receiver,
                    sender,
                    item,
                    Some(&bytes),
                    bridge::Family::Poke,
                )
                .unwrap()
                .unwrap();
                let native = read(destination, WM_DDE_POKE, false);
                let (block, atom) = wire::unpack_without_free(WM_DDE_POKE, native.lParam).unwrap();
                assert_eq!(atom, usize::from(item));
                let first = bridge::queued(state, &native, false)
                    .unwrap()
                    .unwrap()
                    .dde_poke
                    .unwrap();
                assert!(first.bytes.starts_with(&bytes));
                assert!(!first.native_removed);
                let preview = bridge::queued(state, &read(destination, WM_DDE_POKE, false), false)
                    .unwrap()
                    .unwrap()
                    .dde_poke
                    .unwrap();
                assert_eq!(preview, first);
                let received = bridge::queued(state, &read(destination, WM_DDE_POKE, true), true)
                    .unwrap()
                    .unwrap()
                    .dde_poke
                    .unwrap();
                assert!(received.native_removed);
                assert_eq!(received.bytes, first.bytes);
                assert_eq!(received.receipt, first.receipt);
                let reply = Win16DdeItemAck {
                    peer: receiver,
                    item,
                    status,
                    transfer: received.receipt,
                    kind: Kind::Poke {
                        original_item: item,
                    },
                };
                assert!(ack::post_item(state, sender, reply).unwrap());
                // SAFETY: GlobalSize returns zero for an invalid global memory object.
                assert_eq!(
                    unsafe { GlobalSize(block as HGLOBAL) } == 0,
                    release && positive
                );
                for remove in [false, true] {
                    let got = ack::queued(state, &read(source, WM_DDE_ACK, remove), remove)
                        .unwrap()
                        .unwrap();
                    assert_eq!(
                        got.l_param,
                        Win16MessageParam::DdePokeAck {
                            peer: receiver,
                            original_item: item,
                            item,
                            status,
                            transfer: sent
                        }
                    );
                }
                // SAFETY: No new HGLOBAL is allocated after removal in this test.
                assert_eq!(unsafe { GlobalSize(block as HGLOBAL) }, 0);
            }
        }
    });
}

#[test]
#[ignore = "requires Windows USER; discards unread POKEs between two hidden test windows"]
fn unread_poke_releases_only_a_supported_inline_format_with_frelease() {
    use super::super::super::super::win16_public_dde_advise_retirement;
    use runtime::WM_DDE_POKE;
    use windows_sys::Win32::System::Memory::GlobalSize;

    on_worker(|state| {
        let class = RegisteredClass::new(Some(receive_native));
        let mut windows = HiddenWindows::new(state);
        let (_, source) = windows.create(class.0.as_ptr());
        let (_, destination) = windows.create(class.0.as_ptr());
        for (format, inline) in [
            (1u16, true),
            (4, true),
            (5, true),
            (6, true),
            (7, true),
            (11, true),
            (12, true),
            (0x0201, false),
        ] {
            for release in [false, true] {
                let [lo, hi] = format.to_le_bytes();
                let bytes = [0, if release { 0x20 } else { 0 }, lo, hi, 0x82, 0, 0xed];
                let mut block = wire::NativeGlobalBlockLease::copy_from(&bytes).unwrap();
                let raw = block.handle();
                let mut packet = wire::PackedDdeLParam::new(WM_DDE_POKE, raw as usize, 51).unwrap();
                // SAFETY: Both HWNDs belong to this test. Only the outer block is transferred.
                assert_ne!(
                    unsafe {
                        PostMessageW(
                            destination,
                            u32::from(WM_DDE_POKE),
                            source as usize,
                            packet.value(),
                        )
                    },
                    0
                );
                packet.transfer_to_receiver();
                block.transfer_to_receiver();
                let native = read(destination, WM_DDE_POKE, true);
                win16_public_dde_advise_retirement::discard(state, &native);
                // SAFETY: No HGLOBAL has been allocated since removal of the test's packet.
                assert_eq!(unsafe { GlobalSize(raw) } == 0, inline && release);
                if !(inline && release) {
                    // SAFETY: The unfreed outer block is still under test control.
                    assert!(unsafe { GlobalFree(raw) }.is_null());
                }
            }
        }
    });
}

#[test]
#[ignore = "requires Windows USER; exercises independent POKE and warm DATA in a hidden window queue"]
fn same_route_warm_data_requires_an_uncontested_ack_only_when_the_subscription_requests_one() {
    use runtime::WM_DDE_POKE;
    on_worker(|state| {
        let class = RegisteredClass::new(Some(receive_native));
        let mut windows = HiddenWindows::new(state);
        let (sender, source) = windows.create(class.0.as_ptr());
        let (receiver, destination) = windows.create(class.0.as_ptr());
        // Separate items avoid an ambiguity with an older subscription on the same item.
        for (item, wants_ack) in [(71, false), (72, true)] {
            let options = [0, if wants_ack { 0xc0 } else { 0x40 }, 1, 0];
            let subscription = bridge::post(state, sender, receiver, item, &options)
                .unwrap()
                .unwrap();
            let incoming = bridge::queued(state, &read(source, WM_DDE_ADVISE, true), true)
                .unwrap()
                .unwrap()
                .dde_advise
                .unwrap();
            assert!(ack::post(state, receiver, sender, item, 0x8000, incoming.receipt).unwrap());
            let setup = ack::queued(state, &read(destination, WM_DDE_ACK, true), true)
                .unwrap()
                .unwrap();
            assert!(
                matches!(setup.l_param, Win16MessageParam::DdeAdviseAck {transfer,..} if transfer == subscription)
            );
            assert_eq!(
                state
                    .borrow()
                    .public_dde_advise
                    .links
                    .warm_ack(sender, receiver, item),
                Some(wants_ack)
            );

            let (pending, _) = bridge::post_payload(
                state,
                receiver,
                sender,
                item,
                Some(&[0, 0x20, 1, 0, 0]),
                bridge::Family::Poke,
            )
            .unwrap()
            .unwrap();
            let data = data::post(state, receiver, sender, item, None).unwrap();
            assert_eq!(
                state
                    .borrow()
                    .public_dde_poke
                    .outgoing_id(sender, receiver, item),
                Some(pending)
            );
            if wants_ack {
                assert_eq!(data, None);
                let mut scratch = MSG::default();
                // SAFETY: Exact test-owned HWND and valid MSG; leave any discovered message intact.
                assert_eq!(
                    unsafe {
                        PeekMessageW(
                            &mut scratch,
                            destination,
                            u32::from(WM_DDE_DATA),
                            u32::from(WM_DDE_DATA),
                            PM_NOREMOVE,
                        )
                    },
                    0
                );
            } else {
                assert!(data.is_some_and(|(_, inherited)| !inherited));
                let warm = bridge::queued(state, &read(destination, WM_DDE_DATA, true), true)
                    .unwrap()
                    .unwrap();
                assert!(!warm.dde_data.unwrap().acknowledge_notification);
                let original = warm.message.unwrap();
                let replay = runtime::Win16HostQueuedMessage {
                    source: Win16MessageSource::GuestMessage,
                    point: runtime::Win16HostPoint {
                        x: i32::from(original.point.x as i16),
                        y: i32::from(original.point.y as i16),
                    },
                    ..original
                };
                assert_eq!(bridge::dispatch_original(state, replay), Some(23));
                assert_eq!(NATIVE_DATA.take(), vec![None]);
            }
            let content = bridge::queued(state, &read(destination, WM_DDE_POKE, true), true)
                .unwrap()
                .unwrap()
                .dde_poke
                .unwrap();
            assert!(
                ack::post_item(
                    state,
                    sender,
                    Win16DdeItemAck {
                        kind: Kind::Poke {
                            original_item: item
                        },
                        peer: receiver,
                        item,
                        status: 0x8000,
                        transfer: content.receipt
                    }
                )
                .unwrap()
            );
            let settled = ack::queued(state, &read(source, WM_DDE_ACK, true), true)
                .unwrap()
                .unwrap();
            assert!(
                matches!(settled.l_param,Win16MessageParam::DdePokeAck{transfer,..} if transfer==pending)
            );
        }
    });
}
