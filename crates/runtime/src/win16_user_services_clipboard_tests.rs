use super::super::{FamilyCompletion, Win16UserFamilyPreparation};
use super::*;
use crate::Runtime;
use crate::win16_runtime::test_support::{NoHost, tiny_ne_executable};

const FORMAT: u16 = 0xc123;

fn call(
    runtime: &mut Runtime,
    request: ClipboardRequest,
    expected: ClipboardOperation,
    sequence: Option<u32>,
    reply: ClipboardResult,
) -> u32 {
    let state = runtime.win16.as_mut().unwrap();
    let prepared = state
        .prepare_clipboard_family(request, &runtime.memory, &mut NoHost, Win16ReturnKind::Word)
        .unwrap();
    let Win16UserFamilyPreparation::WindowService {
        operation,
        continuation,
    } = prepared
    else {
        panic!("expected clipboard worker operation");
    };
    let Win16HostUserServiceOperation::Clipboard(operation) = operation else {
        panic!("expected clipboard operation");
    };
    assert_eq!(operation, expected);
    let FamilyCompletion::Clipboard(completion) = continuation.completion else {
        panic!("expected clipboard continuation");
    };
    let reply = match sequence {
        Some(sequence) => ClipboardResult::Sequenced {
            sequence,
            result: Box::new(reply),
        },
        None => reply,
    };
    state
        .finish_clipboard(completion, reply, &mut runtime.memory, &mut NoHost)
        .unwrap()
}

fn set_owned(runtime: &mut Runtime, sequence: Option<u32>, payload: &[u8]) -> u16 {
    let state = runtime.win16.as_mut().unwrap();
    let handle = state
        .allocate_clipboard_global(payload, &mut runtime.memory, &mut NoHost)
        .unwrap();
    assert_ne!(handle, 0);
    assert_eq!(
        call(
            runtime,
            ClipboardRequest::SetData {
                format: FORMAT,
                handle
            },
            ClipboardOperation::SetData {
                format: FORMAT,
                data: Win16HostClipboardData::GlobalMemory(payload.to_vec())
            },
            sequence,
            ClipboardResult::SetData(true),
        ),
        u32::from(handle)
    );
    handle
}

fn get(runtime: &mut Runtime, sequence: Option<u32>, bytes: &[u8]) -> u16 {
    call(
        runtime,
        ClipboardRequest::GetData { format: FORMAT },
        ClipboardOperation::GetData { format: FORMAT },
        sequence,
        ClipboardResult::Data(Some(Win16HostClipboardData::GlobalMemory(bytes.to_vec()))),
    )
    .try_into()
    .unwrap()
}

#[test]
fn binary_get_preserves_the_transferred_global_when_the_native_allocator_zero_pads_it() {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], br"C:\CLIP.NE").unwrap();
    let original = set_owned(&mut runtime, Some(21), &[0x41, 0, 0x7f]);
    let original_identity = runtime.win16.as_ref().unwrap().global_handles[&original];
    assert_eq!(
        get(&mut runtime, Some(21), &[0x41, 0, 0x7f, 0, 0, 0, 0, 0]),
        original
    );
    let state = runtime.win16.as_mut().unwrap();
    assert_eq!(state.global_handles[&original], original_identity);
    assert_eq!(state.global_size(original).unwrap(), 3);
    assert_eq!(state.global_free(original).unwrap(), original);
    assert_eq!(
        call(
            &mut runtime,
            ClipboardRequest::Empty,
            ClipboardOperation::Empty,
            Some(22),
            ClipboardResult::Bool(true)
        ),
        1
    );
    let state = runtime.win16.as_ref().unwrap();
    assert!(!state.global_handles.contains_key(&original));
    assert!(state.clipboard_state.retired.is_empty());
}

#[test]
fn binary_get_requires_the_same_transfer_and_sequence_to_ignore_trailing_zeros() {
    for (set_sequence, get_sequence, bytes) in [
        (21, Some(22), [0x41, 0x7f, 0]),
        (21, None, [0x41, 0x7f, 0]),
        (0, Some(0), [0x41, 0x7f, 0]),
        (21, Some(21), [0x40, 0x7f, 0]),
        (21, Some(21), [0x41, 0x7f, 1]),
    ] {
        let mut runtime = Runtime::load(&tiny_ne_executable(), &[], br"C:\CLIP.NE").unwrap();
        let original = set_owned(&mut runtime, Some(set_sequence), &[0x41, 0x7f]);
        let original_identity = runtime.win16.as_ref().unwrap().global_handles[&original];
        let replacement = get(&mut runtime, get_sequence, &bytes);
        let state = runtime.win16.as_ref().unwrap();
        assert_ne!(replacement, 0);
        assert_eq!(state.global_size(replacement).unwrap(), 3);
        assert_eq!(
            state.clipboard_state.get(FORMAT).unwrap().ownership,
            GuestClipboardOwnership::BorrowedFromClipboard
        );
        assert_ne!(state.global_handles[&replacement], original_identity);
    }
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], br"C:\CLIP.NE").unwrap();
    get(&mut runtime, Some(21), &[0x41, 0x7f]);
    let replacement = get(&mut runtime, Some(21), &[0x41, 0x7f, 0]);
    assert_eq!(
        runtime
            .win16
            .as_ref()
            .unwrap()
            .global_size(replacement)
            .unwrap(),
        3
    );
}

#[test]
fn exact_readbacks_and_earlier_observations_cannot_establish_the_placement_sequence() {
    for placement in [None, Some(21)] {
        let mut runtime = Runtime::load(&tiny_ne_executable(), &[], br"C:\CLIP.NE").unwrap();
        // Seed 21 before Set, including when Set receives no sequence of its own.
        call(
            &mut runtime,
            ClipboardRequest::CountFormats,
            ClipboardOperation::CountFormats,
            Some(21),
            ClipboardResult::Count(0),
        );
        let original = set_owned(&mut runtime, placement, &[0x41, 0x7f]);
        let original_identity = runtime.win16.as_ref().unwrap().global_handles[&original];
        let observed = if placement.is_some() { 22 } else { 21 };
        // Unchanged bytes keep their existing handle, including across sequence changes.
        assert_eq!(get(&mut runtime, Some(observed), &[0x41, 0x7f]), original);
        let state = runtime.win16.as_ref().unwrap();
        assert_eq!(state.global_handles[&original], original_identity);

        let replacement = get(&mut runtime, Some(observed), &[0x41, 0x7f, 0]);
        let state = runtime.win16.as_ref().unwrap();
        assert_eq!(state.global_size(replacement).unwrap(), 3);
        assert_ne!(state.global_handles[&replacement], original_identity);
    }
}

fn place_text(runtime: &mut Runtime, format: u16, bytes: &[u8], sequence: u32) -> u16 {
    let state = runtime.win16.as_mut().unwrap();
    let handle = state
        .allocate_clipboard_global(bytes, &mut runtime.memory, &mut NoHost)
        .unwrap();
    assert_ne!(handle, 0);
    assert_eq!(
        call(
            runtime,
            ClipboardRequest::SetData { format, handle },
            ClipboardOperation::SetData {
                format,
                data: Win16HostClipboardData::GlobalMemory(bytes.to_vec())
            },
            Some(sequence),
            ClipboardResult::SetData(true)
        ),
        u32::from(handle)
    );
    handle
}

#[test]
fn clipboard_text_preserves_the_exact_padded_transfer_after_native_synthesis() {
    for format in [1, 7] {
        let mut runtime = fixture();
        let block = b"A\0padxxx";
        let handle = place_text(&mut runtime, format, block, 21);
        let identity = runtime.win16.as_ref().unwrap().global_handles[&handle];
        assert_eq!(
            call(
                &mut runtime,
                ClipboardRequest::Close,
                ClipboardOperation::Close,
                Some(22),
                ClipboardResult::Bool(true)
            ),
            1
        );
        for sequence in [22, 23] {
            let result = ClipboardResult::PlacedText {
                format,
                placement_sequence: NonZeroU32::new(21).unwrap(),
                bytes: b"A\0".to_vec(),
            };
            assert_eq!(
                call(
                    &mut runtime,
                    ClipboardRequest::GetData { format },
                    ClipboardOperation::GetData { format },
                    Some(sequence),
                    result
                ),
                u32::from(handle)
            );
        }
        let state = runtime.win16.as_mut().unwrap();
        assert_eq!(
            state
                .clipboard_global_bytes(handle, &runtime.memory)
                .unwrap(),
            Some((identity, block.to_vec()))
        );
        assert_eq!(state.global_free(handle).unwrap(), handle);
        assert_eq!(
            call(
                &mut runtime,
                ClipboardRequest::Empty,
                ClipboardOperation::Empty,
                Some(24),
                ClipboardResult::Bool(true)
            ),
            1
        );
        assert!(
            !runtime
                .win16
                .as_ref()
                .unwrap()
                .global_handles
                .contains_key(&handle)
        );
    }
}

fn fixture() -> Runtime {
    Runtime::load(&tiny_ne_executable(), &[], br"C:\CLIP.NE").unwrap()
}

#[test]
fn clipboard_text_cross_sequence_reuse_requires_the_original_transfer_and_terminated_bytes() {
    for (placed, proof, before, after) in [
        (21, None, b"A\0xx", b"A\0"),
        (21, Some(20), b"A\0xx", b"A\0"),
        (0, Some(21), b"A\0xx", b"A\0"),
        (21, Some(21), b"A\0xx", b"B\0"),
        (21, Some(21), b"Axxx", b"A\0"),
        (21, Some(21), b"A\0xx", b"Ax"),
    ] {
        let mut runtime = fixture();
        let handle = place_text(&mut runtime, 1, before, placed);
        let identity = runtime.win16.as_ref().unwrap().global_handles[&handle];
        let data = match proof {
            Some(id) => ClipboardResult::PlacedText {
                format: 1,
                placement_sequence: NonZeroU32::new(id).unwrap(),
                bytes: after.to_vec(),
            },
            None => {
                ClipboardResult::Data(Some(Win16HostClipboardData::GlobalMemory(after.to_vec())))
            }
        };
        let replacement = call(
            &mut runtime,
            ClipboardRequest::GetData { format: 1 },
            ClipboardOperation::GetData { format: 1 },
            Some(22),
            data,
        ) as u16;
        let state = runtime.win16.as_ref().unwrap();
        assert_ne!(state.global_handles[&replacement], identity);
        assert_eq!(state.global_size(replacement).unwrap(), 2);
        assert_eq!(state.clipboard_state.reserved_retired, 0);
    }
}

#[test]
fn clipboard_text_rejects_mismatched_format_and_missing_sequence_receipts() {
    let mut runtime = fixture();
    let handle = place_text(&mut runtime, 1, b"A\0xx", 21);
    let state = runtime.win16.as_mut().unwrap();
    let identity = state.global_handles[&handle];
    for (requested, format, sequence) in [
        (1, 7, Some(22)),
        (FORMAT, FORMAT, Some(22)),
        (1, 1, None),
        (1, 1, Some(0)),
    ] {
        let request = ClipboardRequest::GetData { format: requested };
        let Win16UserFamilyPreparation::WindowService { continuation, .. } = state
            .prepare_clipboard_family(request, &runtime.memory, &mut NoHost, Win16ReturnKind::Word)
            .unwrap()
        else {
            panic!()
        };
        let FamilyCompletion::Clipboard(completion) = continuation.completion else {
            panic!()
        };
        let result = ClipboardResult::PlacedText {
            format,
            placement_sequence: NonZeroU32::new(21).unwrap(),
            bytes: b"A\0".to_vec(),
        };
        let result = match sequence {
            Some(sequence) => ClipboardResult::Sequenced {
                sequence,
                result: Box::new(result),
            },
            None => result,
        };
        let error = state
            .finish_clipboard(completion, result, &mut runtime.memory, &mut NoHost)
            .unwrap_err();
        assert_eq!(error.kind(), Kind::InternalInvariant);
        assert_eq!(state.global_handles[&handle], identity);
        assert_eq!(state.clipboard_state.reserved_retired, 0);
    }
}

#[test]
fn clipboard_text_native_storage_ids_and_enumeration_sentinel_are_not_guest_globals() {
    let mut runtime = fixture();
    let state = runtime.win16.as_mut().unwrap();
    let handle = state
        .allocate_clipboard_global(b"xyz", &mut runtime.memory, &mut NoHost)
        .unwrap();
    for format in [0, 13, 16] {
        for request in [
            ClipboardRequest::SetData { format, handle },
            ClipboardRequest::GetData { format },
        ] {
            let prepared = state
                .prepare_clipboard_family(
                    request,
                    &runtime.memory,
                    &mut NoHost,
                    Win16ReturnKind::Word,
                )
                .unwrap();
            assert!(matches!(
                prepared,
                Win16UserFamilyPreparation::Immediate { value: 0, .. }
            ));
        }
    }
    assert_eq!(state.global_free(handle).unwrap(), 0);
}

#[test]
fn private_formats_round_trip_as_caller_owned_memory() {
    assert!(is_global_clipboard_format(0x0200));
    assert!(is_global_clipboard_format(0x02ff));
    assert!(caller_retains_clipboard_memory(0x0200));
    assert!(caller_retains_clipboard_memory(0x02ff));
    assert!(!caller_retains_clipboard_memory(0x01ff));
    assert!(!caller_retains_clipboard_memory(0x0300));
}

#[test]
fn gdi_object_range_remains_excluded_from_global_clipboard_formats() {
    assert!(!is_global_clipboard_format(0x0300));
    assert!(!is_global_clipboard_format(0x03ff));
    assert!(!caller_retains_clipboard_memory(0x0300));
    assert!(!caller_retains_clipboard_memory(1));
    for format in [0, 2, 3, 9, 13, 14, 16, 0x80, 0x82, 0x83, 0x8e] {
        assert!(!is_global_clipboard_format(format));
    }
}

#[test]
fn negative_priority_count_is_an_empty_list() {
    assert_eq!(priority_query_formats(vec![1, 7], -1), Some(Vec::new()));
    assert_eq!(priority_query_formats(vec![1], i16::MIN), Some(Vec::new()));
    assert_eq!(priority_query_formats(Vec::new(), 0), Some(Vec::new()));
    assert_eq!(priority_query_formats(vec![1, 8], 2), Some(vec![1, 8]));
    assert_eq!(priority_query_formats(vec![1], 2), None);
}

#[test]
fn private_format_preserves_padded_handle_allows_owner_free_and_forgets_on_empty() {
    let mut runtime = fixture();
    let payload = [0x41, 0, 0x7f];
    let handle = {
        let state = runtime.win16.as_mut().unwrap();
        state
            .allocate_clipboard_global(&payload, &mut runtime.memory, &mut NoHost)
            .unwrap()
    };
    assert_ne!(handle, 0);
    let identity = runtime.win16.as_ref().unwrap().global_handles[&handle];
    assert_eq!(
        call(
            &mut runtime,
            ClipboardRequest::SetData {
                format: 0x0200,
                handle
            },
            ClipboardOperation::SetData {
                format: 0x0200,
                data: Win16HostClipboardData::GlobalMemory(payload.to_vec()),
            },
            Some(31),
            ClipboardResult::SetData(true),
        ),
        u32::from(handle)
    );
    // Same-sequence readback with GMEM_ZEROINIT padding preserves the caller's HGLOBAL.
    assert_eq!(
        call(
            &mut runtime,
            ClipboardRequest::GetData { format: 0x0200 },
            ClipboardOperation::GetData { format: 0x0200 },
            Some(31),
            ClipboardResult::Data(Some(Win16HostClipboardData::GlobalMemory(vec![
                0x41, 0, 0x7f, 0, 0, 0
            ]))),
        ),
        u32::from(handle)
    );
    // Caller-retained private handles are freeable by the owner (e.g. WM_DESTROYCLIPBOARD).
    {
        let state = runtime.win16.as_mut().unwrap();
        assert!(!state.clipboard_state.owns_identity(handle, Some(identity)));
        assert_eq!(state.global_free(handle).unwrap(), 0);
        assert!(!state.global_handles.contains_key(&handle));
    }
    // EmptyClipboard forgets the caller-retained entry cleanly without double-freeing.
    assert_eq!(
        call(
            &mut runtime,
            ClipboardRequest::Empty,
            ClipboardOperation::Empty,
            Some(32),
            ClipboardResult::Bool(true),
        ),
        1
    );
    let state = runtime.win16.as_ref().unwrap();
    assert!(state.clipboard_state.retired.is_empty());
    assert_eq!(state.clipboard_state.reserved_retired, 0);
}
