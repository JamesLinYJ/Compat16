//! Inject one failed release per real, locally allocated Windows object.
use super::*;
use std::cell::Cell;
use windows_sys::Win32::System::Memory::GlobalSize;

thread_local! {
    static FAILED_OPTIONS: Cell<Option<usize>> = const { Cell::new(None) };
    static FAILED_PARAMETER: Cell<Option<(u16, LPARAM)>> = const { Cell::new(None) };
}

pub(super) fn fail_options(handle: HGLOBAL) -> bool {
    if FAILED_OPTIONS.get() != Some(handle as usize) {
        return false;
    }
    FAILED_OPTIONS.set(None);
    true
}

pub(super) fn fail_parameter(message: u16, value: LPARAM) -> bool {
    if FAILED_PARAMETER.get() != Some((message, value)) {
        return false;
    }
    FAILED_PARAMETER.set(None);
    true
}

#[test]
fn rollback_keeps_the_exact_options_and_both_message_specific_envelopes_until_retry() {
    let mut ledger = AdviseState::default();
    ledger.reserve_packed_rollback().unwrap();
    let mut options = wire::NativeGlobalBlockLease::copy_from(&[0, 0, 1, 0]).unwrap();
    let handle = options.handle();
    // Prepare both guards before injecting faults so no later preparation retries the first one.
    let mut advise = wire::PackedDdeLParam::new(WM_DDE_ADVISE, handle as usize, 42).unwrap();
    let mut ack = wire::PackedDdeLParam::new(runtime::WM_DDE_ACK, 0x8000, 42).unwrap();
    let envelopes = [
        (WM_DDE_ADVISE, advise.value()),
        (runtime::WM_DDE_ACK, ack.value()),
    ];
    for ((message, value), guard) in envelopes.into_iter().zip([&mut advise, &mut ack]) {
        FAILED_PARAMETER.set(Some((message, value)));
        ledger.rollback_packed(message, guard);
        assert!(wire::unpack_without_free(message, value).is_ok());
    }
    FAILED_OPTIONS.set(Some(handle as usize));
    ledger.release_discarded(options.transfer_to_ledger());
    drop((options, advise, ack));
    assert_eq!(ledger.unposted_parameters, envelopes);
    assert_eq!(ledger.discarded_options, [handle]);
    // SAFETY: Both guards have handed the allocation to the live rollback ledger.
    assert!(unsafe { GlobalSize(handle) } >= 4);
    assert!(ledger.outgoing.is_empty());
    ledger.retry_releases();
    assert!(ledger.unposted_parameters.is_empty());
    assert!(ledger.discarded_options.is_empty());
    // SAFETY: GlobalSize only checks a handle, and no new allocation has reused it.
    assert_eq!(unsafe { GlobalSize(handle) }, 0);
    ledger.retry_releases();
}
