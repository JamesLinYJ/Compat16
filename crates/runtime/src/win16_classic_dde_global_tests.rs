use crate::win16_runtime::test_support::{NoHost, tiny_ne_executable};
use crate::{
    DiagnosticKind, Runtime, Win16ClassicDdeAdviseOptions, Win16ClassicDdeDeliveryKind,
    Win16ClassicDdeEventId, Win16ClassicDdeGlobalBlock, Win16ClassicDdeMessage,
    Win16ClassicDdeTransferId, Win16HostClassicDdeEndpoint, Win16HostClassicDdeEvent,
    Win16HostClassicDdePeer, Win16HostWindow,
};
use win16_abi::global::GMEM_DDESHARE;

#[test]
fn classic_dde_advise_copy_owns_shared_guest_memory_and_preserves_the_full_block() {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], br"C:\DDE.EXE").unwrap();
    let state = runtime.win16.as_mut().unwrap();
    let owner = state.tasks.current().unwrap();
    let bytes = vec![0x25, 0xc0, 0xbc, 0xc1, 0xde, 0xad];
    let (options, format) = Win16ClassicDdeAdviseOptions::decode_block(&bytes).unwrap();
    let mut event = Win16HostClassicDdeEvent {
        owner,
        endpoint: Win16HostClassicDdeEndpoint(1),
        worker_generation: 1,
        event_id: Win16ClassicDdeEventId(2),
        peer: Win16HostClassicDdePeer::GuestWindow(Win16HostWindow(3)),
        conversation: None,
        transaction: None,
        delivery: Win16ClassicDdeDeliveryKind::Queued,
        message: Win16ClassicDdeMessage::Advise {
            item: None,
            format,
            options,
            global: Win16ClassicDdeGlobalBlock {
                transfer: Some(Win16ClassicDdeTransferId(4)),
                guest_global: None,
                bytes: bytes.clone(),
            },
        },
    };
    let token = state
        .materialize_classic_dde_event_global(&mut event, &mut runtime.memory, &mut NoHost)
        .unwrap()
        .unwrap();
    let handle = state.global_handles[&token.handle];
    let info = state.heap.info(handle).unwrap();
    assert_eq!(info.allocation_flags & GMEM_DDESHARE, GMEM_DDESHARE);
    assert_eq!(
        info.guest_owner.unwrap().raw(),
        state.modules.by_name(b"KERNEL").unwrap()
    );
    assert_eq!(info.lock_count, 0);
    assert_eq!(handle.generation(), token.generation);
    let far = state.global_lock(token.handle, &runtime.memory).unwrap();
    let pointer = state.selectors.pointer_from_far(far).unwrap();
    let mut copied = vec![0; bytes.len()];
    state
        .selectors
        .read(&runtime.memory, pointer, &mut copied)
        .unwrap();
    assert_eq!(copied, bytes);
    state.global_unlock(token.handle).unwrap();
    assert_eq!(
        state
            .materialize_classic_dde_event_global(&mut event, &mut runtime.memory, &mut NoHost)
            .unwrap(),
        Some(token)
    );
    // A DDE server can release its options and immediately allocate the
    // first DATA block with the same HGLOBAL16. Retiring the old event must
    // preserve that allocation.
    assert_eq!(state.global_free(token.handle).unwrap(), 0);
    let data = state
        .global_alloc(
            win16_abi::global::GMEM_MOVEABLE,
            32,
            &mut runtime.memory,
            &mut NoHost,
        )
        .unwrap();
    assert_eq!(data, token.handle);
    let replacement = state.global_handles[&data];
    assert_ne!(replacement.generation(), token.generation);
    state
        .retire_classic_dde_guest_global_for_event(&event, token)
        .unwrap();
    assert_eq!(state.global_handles[&data], replacement);
    assert_eq!(state.global_free(data).unwrap(), 0);
}

#[test]
fn classic_dde_advise_rejects_inconsistent_metadata_and_short_blocks() {
    let bytes = [0xff, 0xbf, 0x01, 0x00, 0xff];
    let (options, format) = Win16ClassicDdeAdviseOptions::decode_block(&bytes).unwrap();
    options.validate_block(format, &bytes).unwrap();
    for wrong in [
        Win16ClassicDdeAdviseOptions {
            defer_updates: true,
            ..options
        },
        Win16ClassicDdeAdviseOptions {
            acknowledge_each_update: false,
            ..options
        },
        Win16ClassicDdeAdviseOptions {
            unused_bits: 0,
            ..options
        },
        Win16ClassicDdeAdviseOptions {
            raw_flags: 0x8000,
            ..options
        },
    ] {
        assert_eq!(
            wrong.validate_block(format, &bytes).unwrap_err().kind(),
            DiagnosticKind::InvalidInput
        );
    }
    assert!(options.validate_block(0xc000, &bytes).is_err());
    assert!(options.validate_block(format, &bytes[..3]).is_err());
}
