use super::*;
use std::sync::atomic::Ordering;

#[test]
fn wave_device_and_event_counters_keep_their_terminal_values() {
    let identity = Arc::new(AtomicU64::new(0));
    let host = Win16WaveHost::new(
        Arc::clone(&identity),
        Err(RuntimeError::new(
            Kind::HostFailure,
            "no wake channel in counter test",
        )),
        GuestTextCodec::new(1252).unwrap(),
    );
    let events = AtomicU64::new(0);
    check_boundaries(&identity, || host.allocate_identity());
    check_boundaries(&events, || allocate_event_sequence(&events));
}

fn check_boundaries(source: &AtomicU64, allocate: impl Fn() -> Result<u64, RuntimeError>) {
    assert_eq!(allocate().unwrap_err().kind(), Kind::ResourceExhausted);
    assert_eq!(source.load(Ordering::Relaxed), 0);
    source.store(u64::MAX - 1, Ordering::Relaxed);
    assert_eq!(allocate().unwrap(), u64::MAX - 1);
    for _ in 0..2 {
        assert_eq!(allocate().unwrap_err().kind(), Kind::ResourceExhausted);
        assert_eq!(source.load(Ordering::Relaxed), u64::MAX);
    }
}

#[test]
fn a_poll_leaves_callbacks_allocated_during_its_scan_for_the_next_poll() {
    // The scanner already passed A. The producer then publishes A(10) and
    // B(11) before the scanner reaches B. Accepting B here would strand A.
    let mut selected = None;
    select_signal(
        &mut selected,
        11,
        0,
        SignalKind::Completed(1),
        Some(Win16HostWaveSubmission(5)),
        10,
    );
    assert!(selected.is_none());

    // With both publications visible, accept A first, even if B is scanned first.
    select_signal(
        &mut selected,
        11,
        0,
        SignalKind::Completed(1),
        Some(Win16HostWaveSubmission(5)),
        12,
    );
    select_signal(
        &mut selected,
        10,
        0,
        SignalKind::Completed(0),
        Some(Win16HostWaveSubmission(3)),
        12,
    );
    assert!(matches!(
        selected,
        Some((
            10,
            0,
            SignalKind::Completed(0),
            Some(Win16HostWaveSubmission(3))
        ))
    ));
}
