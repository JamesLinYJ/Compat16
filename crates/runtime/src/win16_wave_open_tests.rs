use crate::invocation::{DeviceCallback, GuestIo};

use super::super::{WaveCallbackRoute, WaveTaskIdentity};
use super::*;
use crate::{Win16HostTaskQueue, Win16HostWaveEvent, Win16HostWaveEventKind};

fn open_output(runtime: &mut Runtime, selector: SelectorRef, host: &mut PlaybackHost) {
    write_bytes(runtime, 0x100, &pcm_format());
    assert_eq!(
        invoke(
            runtime,
            host,
            404,
            &[
                &dword(far(selector, 0)),
                &word(u16::MAX),
                &dword(far(selector, 0x100)),
                &dword(0),
                &dword(0),
                &dword(0),
            ]
        )
        .unwrap(),
        0
    );
}

#[test]
fn wave_open_rejects_duplicate_tokens_for_all_retained_owner_states() {
    use super::super::{CALLBACK_FUNCTION, Win16WaveDirection};

    for published in [false, true] {
        for closing in [false, true] {
            let (mut runtime, selector) = fixture();
            write_bytes(&mut runtime, 0x100, &pcm_format());
            let callback_far = u32::from(runtime.cpu.regs.cs) << 16;
            let mut host = PlaybackHost::default();
            let state = runtime.win16.as_mut().unwrap();
            let format = far(selector, 0x100);
            assert_eq!(
                state
                    .wave_open(
                        Win16WaveDirection::Output,
                        far(selector, 0),
                        0,
                        format,
                        crate::invocation::DeviceCallback {
                            callback_far,
                            instance: 7,
                            flags: CALLBACK_FUNCTION
                        },
                        crate::invocation::GuestIo {
                            memory: &mut runtime.memory,
                            host: &mut host
                        },
                    )
                    .unwrap(),
                0
            );
            // These are the four states of a retained native owner, including
            // writeback rollback before and after a confirmed native close.
            let owner = &mut state.wave_audio.devices[0];
            owner.published = published;
            owner.closing = closing;
            owner.close_result = closing.then_some(0);
            if !published {
                let callback = owner.callback.take();
                state.unregister_wave_callback(callback);
            }
            let original = state.wave_audio.devices[0];
            let registered = state.asynchronous_callback_code_references();
            host.wave_open_token_override = Some(original.host);
            for flags in [CALLBACK_FUNCTION, CALLBACK_FUNCTION | WAVE_FORMAT_QUERY] {
                for result in [0, u32::from(MMSYSERR_BADDEVICEID)] {
                    host.wave_open_result = result;
                    let error = state
                        .wave_open(
                            Win16WaveDirection::Input,
                            far(selector, 2),
                            0,
                            format,
                            DeviceCallback {
                                callback_far,
                                instance: 9,
                                flags,
                            },
                            GuestIo {
                                memory: &mut runtime.memory,
                                host: &mut host,
                            },
                        )
                        .unwrap_err();
                    assert_eq!(error.kind(), Kind::InternalInvariant);
                    assert!(error.to_string().contains("retained device token"));
                    assert_eq!(state.asynchronous_callback_code_references(), registered);
                    assert!(state.wave_audio.pending_callbacks.is_empty());
                    assert!(state.wave_audio.owner_barrier_required);
                    let [retained] = state.wave_audio.devices.as_slice() else {
                        panic!("a duplicate token changed the retained owner set")
                    };
                    assert_eq!(
                        (retained.host, retained.generation, retained.guest_handle),
                        (original.host, original.generation, original.guest_handle)
                    );
                    assert_eq!(
                        (
                            retained.published,
                            retained.closing,
                            retained.callback,
                            retained.close_result
                        ),
                        (published, closing, original.callback, original.close_result)
                    );
                }
            }
            // A distinct token remains usable after the rejected replies.
            host.wave_open_token_override = Some(Win16HostWaveDevice(2));
            host.wave_open_result = 0;
            assert_eq!(
                state
                    .wave_open(
                        Win16WaveDirection::Input,
                        far(selector, 4),
                        0,
                        format,
                        crate::invocation::DeviceCallback {
                            callback_far: 0,
                            instance: 0,
                            flags: 0
                        },
                        crate::invocation::GuestIo {
                            memory: &mut runtime.memory,
                            host: &mut host
                        },
                    )
                    .unwrap(),
                0
            );
            assert_eq!(state.wave_audio.devices.len(), 2);
            assert_eq!(state.wave_audio.devices[1].host, Win16HostWaveDevice(2));
            assert_eq!(host.calls, ["wave-open"; 6]);
            assert_eq!(read_bytes(&runtime, 2, 2), [SENTINEL; 2]);
        }
    }
}

#[test]
fn wave_zero_device_token_is_rejected_before_any_publication_or_close() {
    use super::super::{CALLBACK_FUNCTION, Win16WaveDirection};
    let (mut runtime, selector) = fixture();
    write_bytes(&mut runtime, 0x100, &pcm_format());
    let callback = u32::from(runtime.cpu.regs.cs) << 16;
    let mut host = PlaybackHost {
        wave_open_token_override: Some(Win16HostWaveDevice(0)),
        ..PlaybackHost::default()
    };
    let state = runtime.win16.as_mut().unwrap();
    let registered = state.asynchronous_callback_code_references();
    for direction in [Win16WaveDirection::Input, Win16WaveDirection::Output] {
        for flags in [CALLBACK_FUNCTION, CALLBACK_FUNCTION | WAVE_FORMAT_QUERY] {
            for result in [0, u32::from(MMSYSERR_BADDEVICEID)] {
                host.wave_open_result = result;
                let error = state
                    .wave_open(
                        direction,
                        far(selector, 0),
                        0,
                        far(selector, 0x100),
                        DeviceCallback {
                            callback_far: callback,
                            instance: 0,
                            flags,
                        },
                        GuestIo {
                            memory: &mut runtime.memory,
                            host: &mut host,
                        },
                    )
                    .unwrap_err();
                assert!(error.to_string().contains("zero device token"));
                assert!(state.wave_audio.devices.is_empty());
                assert_eq!(state.asynchronous_callback_code_references(), registered);
                assert!(state.wave_audio.pending_callbacks.is_empty());
                assert!(state.wave_audio.owner_barrier_required);
            }
        }
    }
    assert_eq!(host.calls, ["wave-open"; 8]);
    assert_eq!(read_bytes(&runtime, 0, 2), [SENTINEL; 2]);
}

#[test]
fn wave_malformed_reply_with_unclaimed_token_keeps_the_host_inventory_barrier() {
    use super::super::{CALLBACK_FUNCTION, Win16WaveDirection};
    let (mut runtime, selector) = fixture();
    write_bytes(&mut runtime, 0x100, &pcm_format());
    let callback = u32::from(runtime.cpu.regs.cs) << 16;
    let mut host = PlaybackHost {
        wave_open_token_override: Some(Win16HostWaveDevice(42)),
        ..PlaybackHost::default()
    };
    let state = runtime.win16.as_mut().unwrap();
    let registered = state.asynchronous_callback_code_references();
    for (flags, result, output) in [
        (WAVE_FORMAT_QUERY, 0, 0),
        (WAVE_FORMAT_QUERY, 2, far(selector, 0)),
        (CALLBACK_FUNCTION, 2, far(selector, 0)),
        (CALLBACK_FUNCTION, 0, 0),
    ] {
        host.wave_open_result = result;
        let error = state
            .wave_open(
                Win16WaveDirection::Output,
                output,
                0,
                far(selector, 0x100),
                DeviceCallback {
                    callback_far: callback,
                    instance: 0,
                    flags,
                },
                GuestIo {
                    memory: &mut runtime.memory,
                    host: &mut host,
                },
            )
            .unwrap_err();
        assert_eq!(error.kind(), Kind::InternalInvariant);
        assert!(state.wave_audio.devices.is_empty());
        assert_eq!(state.asynchronous_callback_code_references(), registered);
        assert!(state.wave_audio.owner_barrier_required);
    }
    assert_eq!(host.calls, ["wave-open"; 4]);
    assert_eq!(read_bytes(&runtime, 0, 2), [SENTINEL; 2]);
}

#[test]
fn wave_rejected_event_retries_leave_callback_count_and_identity_unchanged() {
    let (mut runtime, selector) = fixture();
    let mut host = PlaybackHost::default();
    open_output(&mut runtime, selector, &mut host);
    let state = runtime.win16.as_mut().unwrap();
    let owner = state.tasks.current().unwrap();
    let task = WaveTaskIdentity {
        owner,
        guest_htask: state.task_handles[&owner],
        task_selector_generation: 1,
    };
    let device = &mut state.wave_audio.devices[0];
    device.callback = Some(WaveCallbackRoute::Task {
        task,
        queue: Win16HostTaskQueue(1),
    });
    let token = device.host;
    for _ in 0..2 {
        state
            .wave_audio
            .pending_host_events
            .push_back(Win16HostWaveEvent {
                device: token,
                sequence: 1,
                kind: Win16HostWaveEventKind::Open,
            });
    }
    for _ in 0..2 {
        assert!(
            state
                .poll_wave_events(&mut runtime.memory, &mut host, true)
                .is_err()
        );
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
    let output = state
        .capture_wave_output(&runtime.memory, far(selector, 2), 2)
        .unwrap();
    state.selectors.free_block(selector).unwrap();
    assert_eq!(
        state
            .publish_wave_open(record, output, &mut runtime.memory, &mut host)
            .unwrap(),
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
    assert!(
        state
            .wave_audio
            .device(record.guest_handle, record.direction)
            .is_none()
    );
    assert_eq!(read_bytes(&runtime, 2, 2), [SENTINEL; 2]);
}
