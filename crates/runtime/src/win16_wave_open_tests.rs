use super::*;
use super::super::{WaveCallbackRoute, WaveTaskIdentity};
use crate::{Win16HostTaskQueue, Win16HostWaveEvent, Win16HostWaveEventKind};

fn open_output(runtime: &mut Runtime, selector: SelectorRef, host: &mut PlaybackHost) {
    write_bytes(runtime, 0x100, &pcm_format());
    assert_eq!(invoke(runtime, host, 404, &[
        &dword(far(selector, 0)), &word(u16::MAX), &dword(far(selector, 0x100)),
        &dword(0), &dword(0), &dword(0),
    ]).unwrap(), 0);
}

#[test]
fn wave_rejected_event_retries_leave_callback_count_and_identity_unchanged() {
    let (mut runtime, selector) = fixture();
    let mut host = PlaybackHost::default();
    open_output(&mut runtime, selector, &mut host);
    let state = runtime.win16.as_mut().unwrap();
    let owner = state.tasks.current().unwrap();
    let task = WaveTaskIdentity {
        owner, guest_htask: state.task_handles[&owner], task_selector_generation: 1,
    };
    let device = &mut state.wave_audio.devices[0];
    device.callback = Some(WaveCallbackRoute::Task { task, queue: Win16HostTaskQueue(1) });
    let token = device.host;
    for _ in 0..2 {
        state.wave_audio.pending_host_events.push_back(Win16HostWaveEvent {
            device: token, sequence: 1, kind: Win16HostWaveEventKind::Open,
        });
    }
    for _ in 0..2 {
        assert!(state.poll_wave_events(&mut runtime.memory, &mut host, true).is_err());
        assert_eq!(state.wave_audio.devices[0].last_received_sequence, 1);
        assert_eq!(state.wave_audio.pending_callbacks.len(), 1);
        assert_eq!(state.wave_audio.pending_callbacks[0].notification_id, 1);
        assert_eq!(state.wave_audio.next_notification_id, 2);
        assert_eq!(state.wave_audio.pending_host_events.len(), 1);
    }
}

#[test]
fn wave_failed_handle_publication_keeps_only_a_native_rollback_owner() {
    let (mut runtime, selector) = fixture();
    let mut host = PlaybackHost::default();
    open_output(&mut runtime, selector, &mut host);
    let state = runtime.win16.as_mut().unwrap();
    let mut record = state.wave_audio.devices.pop().unwrap();
    record.published = false;
    let output = state.capture_wave_output(&runtime.memory, far(selector, 2), 2).unwrap();
    state.selectors.free_block(selector).unwrap();
    assert_eq!(
        state.publish_wave_open(record, output, &mut runtime.memory, &mut host).unwrap(),
        super::super::MMSYSERR_INVALPARAM,
    );
    assert_eq!(host.calls, ["wave-open", "wave-control"]);
    let retained = &state.wave_audio.devices[0];
    assert!(!retained.published);
    assert!(retained.callback.is_none());
    assert!(retained.closing);
    assert_eq!(retained.close_result, Some(0));
    assert_eq!(retained.generation, record.generation);
    assert_eq!(retained.host, record.host);
    assert!(state.wave_audio.device(record.guest_handle, record.direction).is_none());
    assert_eq!(read_bytes(&runtime, 2, 2), [SENTINEL; 2]);
}
