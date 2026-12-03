use super::*;
use crate::{
    Win16HostWaveBuffer, Win16HostWaveCompletion, Win16HostWaveEvent, Win16HostWaveEventKind,
    Win16HostWaveSubmission,
};

fn header(
    result: u32,
    buffer: Option<u64>,
    submission: Option<u64>,
    flags: u32,
) -> Win16HostWaveResult {
    Win16HostWaveResult::Header {
        result,
        buffer: buffer.map(Win16HostWaveBuffer),
        submission: submission.map(Win16HostWaveSubmission),
        completion_pending: submission.is_some(),
        state: Some(Win16HostWaveHeaderState {
            flags,
            bytes_recorded: 0,
        }),
        input_bytes: None,
    }
}

fn open(runtime: &mut Runtime, selector: SelectorRef, host: &mut PlaybackHost, token: u64) -> u16 {
    write_bytes(runtime, 0x100, &pcm_format());
    host.wave_open_token_override = Some(Win16HostWaveDevice(token));
    assert_eq!(
        invoke(
            runtime,
            host,
            404,
            &[
                &dword(far(selector, 0)),
                &word(0),
                &dword(far(selector, 0x100)),
                &dword(0),
                &dword(0),
                &dword(0)
            ]
        )
        .unwrap(),
        0
    );
    u16::from_le_bytes(read_bytes(runtime, 0, 2).try_into().unwrap())
}

fn call(
    runtime: &mut Runtime,
    host: &mut PlaybackHost,
    selector: SelectorRef,
    ord: u16,
    guest: u16,
    offset: u16,
) -> Result<u16, RuntimeError> {
    invoke(
        runtime,
        host,
        ord,
        &[&word(guest), &dword(far(selector, offset)), &word(32)],
    )
}

fn complete(
    runtime: &mut Runtime,
    host: &mut PlaybackHost,
    device: u64,
    buffer: u64,
    submission: u64,
    sequence: u64,
) -> Result<bool, RuntimeError> {
    let state = runtime.win16.as_mut().unwrap();
    state
        .wave_audio
        .pending_host_events
        .push_back(Win16HostWaveEvent {
            device: Win16HostWaveDevice(device),
            sequence,
            kind: Win16HostWaveEventKind::Completed(Win16HostWaveCompletion {
                buffer: Win16HostWaveBuffer(buffer),
                submission: Win16HostWaveSubmission(submission),
                header: Win16HostWaveHeaderState {
                    flags: 3,
                    bytes_recorded: 0,
                },
                input_bytes: vec![],
            }),
        });
    state.poll_wave_events(&mut runtime.memory, host, true)
}

#[test]
fn repeated_buffer_on_one_device_preserves_both_headers_and_original_owner() {
    let (mut runtime, selector) = fixture();
    let mut host = PlaybackHost::default();
    let guest = open(&mut runtime, selector, &mut host, 71);
    for offset in [0x120, 0x160] {
        write_bytes(&mut runtime, offset, &wave_header(0, 0));
    }
    host.wave_header_replies
        .push_back((71, None, header(0, Some(5), None, 2)));
    assert_eq!(
        call(&mut runtime, &mut host, selector, 406, guest, 0x120).unwrap(),
        0
    );
    host.wave_header_replies
        .push_back((71, None, header(0, Some(5), None, 3)));
    assert!(
        call(&mut runtime, &mut host, selector, 406, guest, 0x160)
            .unwrap_err()
            .to_string()
            .contains("reused a live")
    );
    assert_eq!(read_bytes(&runtime, 0x130, 4), 2_u32.to_le_bytes());
    assert_eq!(read_bytes(&runtime, 0x170, 4), 0_u32.to_le_bytes());
    assert_eq!(runtime.win16.as_ref().unwrap().wave_audio.headers.len(), 1);
    assert!(!host.calls.contains(&"wave-unprepare"));
}

#[test]
fn same_opaque_buffer_on_two_devices_projects_and_retires_the_selected_header() {
    let (mut runtime, selector) = fixture();
    let mut host = PlaybackHost::default();
    for (device, offset) in [(71, 0x120u16), (72, 0x160u16)] {
        let guest = open(&mut runtime, selector, &mut host, device);
        write_bytes(&mut runtime, usize::from(offset), &wave_header(0, 0));
        host.wave_header_replies
            .push_back((device, None, header(0, Some(0), None, 2)));
        assert_eq!(
            call(&mut runtime, &mut host, selector, 406, guest, offset).unwrap(),
            0
        );
        assert_eq!(
            read_bytes(&runtime, usize::from(offset) + 16, 4),
            2_u32.to_le_bytes()
        );
        host.wave_header_replies
            .push_back((device, Some(0), header(0, Some(0), Some(7), 18)));
        assert_eq!(
            call(&mut runtime, &mut host, selector, 408, guest, offset).unwrap(),
            0
        );
    }
    complete(&mut runtime, &mut host, 72, 0, 7, 1).unwrap();
    assert_eq!(read_bytes(&runtime, 0x130, 4), 18_u32.to_le_bytes());
    assert_eq!(read_bytes(&runtime, 0x170, 4), 3_u32.to_le_bytes());
    let state = runtime.win16.as_mut().unwrap();
    let second = state.wave_audio.headers[1].clone();
    host.wave_header_replies
        .push_back((72, Some(0), header(0, Some(0), None, 1)));
    assert_eq!(
        super::super::cleanup::unprepare_for_cleanup(
            state,
            &second,
            &mut runtime.memory,
            &mut host
        )
        .unwrap(),
        0
    );
    assert!(state.wave_audio.headers[0].native_prepared);
    assert!(!state.wave_audio.headers[1].native_prepared);
}

#[test]
fn successive_submissions_allow_distinct_decreasing_ids_and_reject_stale_completions() {
    for next in [9, 2] {
        let (mut runtime, selector) = fixture();
        let mut host = PlaybackHost::default();
        let guest = open(&mut runtime, selector, &mut host, 71);
        write_bytes(&mut runtime, 0x120, &wave_header(0, 0));
        host.wave_header_replies
            .push_back((71, None, header(0, Some(8), None, 2)));
        call(&mut runtime, &mut host, selector, 406, guest, 0x120).unwrap();
        host.wave_header_replies
            .push_back((71, Some(8), header(0, Some(8), Some(9), 18)));
        call(&mut runtime, &mut host, selector, 408, guest, 0x120).unwrap();
        complete(&mut runtime, &mut host, 71, 8, 9, 1).unwrap();
        host.wave_header_replies
            .push_back((71, Some(8), header(0, Some(8), Some(next), 18)));
        let result = call(&mut runtime, &mut host, selector, 408, guest, 0x120);
        if next == 9 {
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("repeated the previous")
            );
            assert_eq!(read_bytes(&runtime, 0x130, 4), 3_u32.to_le_bytes());
        } else {
            assert_eq!(result.unwrap(), 0);
            assert!(complete(&mut runtime, &mut host, 71, 8, 9, 2).is_err());
            assert_eq!(read_bytes(&runtime, 0x130, 4), 18_u32.to_le_bytes());
        }
    }
}

#[test]
fn failed_prepare_with_new_buffer_rolls_back_or_retains_only_the_native_owner() {
    for rollback_result in [0, 33] {
        let (mut runtime, selector) = fixture();
        let mut host = PlaybackHost::default();
        let guest = open(&mut runtime, selector, &mut host, 71);
        write_bytes(&mut runtime, 0x120, &wave_header(4, 0));
        host.wave_header_replies
            .push_back((71, None, header(2, Some(19), None, 2)));
        host.wave_header_replies.push_back((
            71,
            Some(19),
            header(rollback_result, Some(19), None, 0),
        ));
        assert!(call(&mut runtime, &mut host, selector, 406, guest, 0x120).is_err());
        assert_eq!(read_bytes(&runtime, 0x130, 4), 4_u32.to_le_bytes());
        let state = runtime.win16.as_mut().unwrap();
        if rollback_result != 0 {
            let record = state.wave_audio.headers[0].clone();
            assert!(
                record.native_prepared && !record.guest_prepared && record.submission.is_none()
            );
            host.wave_header_replies
                .push_back((71, Some(19), header(0, Some(19), None, 0)));
            assert_eq!(
                super::super::cleanup::unprepare_for_cleanup(
                    state,
                    &record,
                    &mut runtime.memory,
                    &mut host
                )
                .unwrap(),
                0
            );
        }
        assert!(state.wave_audio.headers.is_empty());
        assert!(host.wave_header_replies.is_empty());
    }
}

#[test]
fn failed_submit_with_conflicting_completion_keeps_prepared_owner_and_rejects_stale_cleanup() {
    let (mut runtime, selector) = fixture();
    let mut host = PlaybackHost::default();
    let guest = open(&mut runtime, selector, &mut host, 71);
    write_bytes(&mut runtime, 0x120, &wave_header(0, 0));
    host.wave_header_replies
        .push_back((71, None, header(0, Some(8), None, 2)));
    call(&mut runtime, &mut host, selector, 406, guest, 0x120).unwrap();
    host.wave_header_replies
        .push_back((71, Some(8), header(2, Some(8), Some(6), 18)));
    assert!(call(&mut runtime, &mut host, selector, 408, guest, 0x120).is_err());
    assert_eq!(read_bytes(&runtime, 0x130, 4), 2_u32.to_le_bytes());
    let state = runtime.win16.as_mut().unwrap();
    let record = state.wave_audio.headers[0].clone();
    assert!(record.native_prepared && !record.native_queued && record.submission.is_none());
    let mut ambiguous = header(33, Some(8), Some(6), 2);
    if let Win16HostWaveResult::Header {
        completion_pending, ..
    } = &mut ambiguous
    {
        *completion_pending = false;
    }
    host.wave_header_replies.push_back((71, Some(8), ambiguous));
    assert!(
        super::super::cleanup::unprepare_for_cleanup(
            state,
            &record,
            &mut runtime.memory,
            &mut host
        )
        .is_err()
    );
    assert!(state.wave_audio.headers[0].native_prepared);
    host.wave_header_replies
        .push_back((71, Some(8), header(0, Some(8), None, 0)));
    assert_eq!(
        super::super::cleanup::unprepare_for_cleanup(
            state,
            &record,
            &mut runtime.memory,
            &mut host
        )
        .unwrap(),
        0
    );
    assert!(!state.wave_audio.headers[0].native_prepared);
}

#[test]
fn idle_release_waits_for_retryable_unprepare_projection() {
    let (mut runtime, selector) = fixture();
    let mut host = PlaybackHost::default();
    let guest = open(&mut runtime, selector, &mut host, 71);
    write_bytes(&mut runtime, 0x120, &wave_header(0, 0));
    host.wave_header_replies
        .push_back((71, None, header(0, Some(8), None, 2)));
    call(&mut runtime, &mut host, selector, 406, guest, 0x120).unwrap();
    let state = runtime.win16.as_mut().unwrap();
    let device = state.wave_audio.devices[0];
    let record = &mut state.wave_audio.headers[0];
    // Interpose at the state already captured after native Unprepare and before
    // guest writeback. The last callback can release its FAR lease here.
    record.native_prepared = false;
    record.guest_prepared = false;
    record.unprepare_state = Some(Win16HostWaveHeaderState {
        flags: 0,
        bytes_recorded: 0,
    });
    state.retire_unprepared_wave_header_if_idle(
        device.host,
        device.generation,
        guest,
        far(selector, 0x120),
    );
    assert_eq!(state.wave_audio.headers.len(), 1);
    assert_eq!(
        call(&mut runtime, &mut host, selector, 407, guest, 0x120).unwrap(),
        0
    );
    assert!(
        runtime
            .win16
            .as_ref()
            .unwrap()
            .wave_audio
            .headers
            .is_empty()
    );
    assert!(!host.calls.contains(&"wave-unprepare"));
    assert_eq!(read_bytes(&runtime, 0x130, 4), 0u32.to_le_bytes());
}

#[test]
fn contradictory_prepare_and_still_prepared_rollback_keep_only_a_native_owner() {
    let (mut runtime, selector) = fixture();
    let mut host = PlaybackHost::default();
    let guest = open(&mut runtime, selector, &mut host, 71);
    write_bytes(&mut runtime, 0x120, &wave_header(4, 0));
    host.wave_header_replies
        .push_back((71, None, header(0, Some(7), None, 0)));
    host.wave_header_replies
        .push_back((71, Some(7), header(0, Some(7), None, 18)));
    assert!(call(&mut runtime, &mut host, selector, 406, guest, 0x120).is_err());
    let record = &runtime.win16.as_ref().unwrap().wave_audio.headers[0];
    assert!(record.native_prepared && !record.guest_prepared);
    assert_eq!(read_bytes(&runtime, 0x130, 4), 4u32.to_le_bytes());
}
