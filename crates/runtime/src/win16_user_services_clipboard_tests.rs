use super::*;
use super::super::{FamilyCompletion, Win16UserFamilyPreparation};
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
    let prepared = state.prepare_clipboard_family(
        request, &runtime.memory, &mut NoHost, Win16ReturnKind::Word,
    ).unwrap();
    let Win16UserFamilyPreparation::WindowService { operation, continuation } = prepared else {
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
        Some(sequence) => ClipboardResult::Sequenced { sequence, result: Box::new(reply) },
        None => reply,
    };
    state.finish_clipboard(completion, reply, &mut runtime.memory, &mut NoHost).unwrap()
}

fn set_owned(runtime: &mut Runtime, sequence: Option<u32>, payload: &[u8]) -> u16 {
    let state = runtime.win16.as_mut().unwrap();
    let handle = state.allocate_clipboard_global(payload, &mut runtime.memory, &mut NoHost).unwrap();
    assert_ne!(handle, 0);
    assert_eq!(call(
        runtime, ClipboardRequest::SetData { format: FORMAT, handle },
        ClipboardOperation::SetData { format: FORMAT, data: Win16HostClipboardData::GlobalMemory(payload.to_vec()) },
        sequence, ClipboardResult::SetData(true),
    ), u32::from(handle));
    handle
}

fn get(runtime: &mut Runtime, sequence: Option<u32>, bytes: &[u8]) -> u16 {
    call(
        runtime, ClipboardRequest::GetData { format: FORMAT }, ClipboardOperation::GetData { format: FORMAT },
        sequence, ClipboardResult::Data(Some(Win16HostClipboardData::GlobalMemory(bytes.to_vec()))),
    ).try_into().unwrap()
}

#[test]
fn binary_get_preserves_the_transferred_global_when_the_native_allocator_zero_pads_it() {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], br"C:\CLIP.NE").unwrap();
    let original = set_owned(&mut runtime, Some(21), &[0x41, 0, 0x7f]);
    let original_identity = runtime.win16.as_ref().unwrap().global_handles[&original];
    assert_eq!(get(&mut runtime, Some(21), &[0x41, 0, 0x7f, 0, 0, 0, 0, 0]), original);
    let state = runtime.win16.as_mut().unwrap();
    assert_eq!(state.global_handles[&original], original_identity);
    assert_eq!(state.global_size(original).unwrap(), 3);
    assert_eq!(state.global_free(original).unwrap(), original);
    assert_eq!(call(&mut runtime, ClipboardRequest::Empty, ClipboardOperation::Empty,
        Some(22), ClipboardResult::Bool(true)), 1);
    let state = runtime.win16.as_ref().unwrap();
    assert!(!state.global_handles.contains_key(&original));
    assert!(state.clipboard_state.retired.is_empty());
}

#[test]
fn binary_get_requires_the_same_transfer_and_sequence_to_ignore_trailing_zeros() {
    for (set_sequence, get_sequence, bytes) in [
        (21, Some(22), [0x41, 0x7f, 0]), (21, None, [0x41, 0x7f, 0]),
        (0, Some(0), [0x41, 0x7f, 0]), (21, Some(21), [0x40, 0x7f, 0]),
        (21, Some(21), [0x41, 0x7f, 1]),
    ] {
        let mut runtime = Runtime::load(&tiny_ne_executable(), &[], br"C:\CLIP.NE").unwrap();
        let original = set_owned(&mut runtime, Some(set_sequence), &[0x41, 0x7f]);
        let original_identity = runtime.win16.as_ref().unwrap().global_handles[&original];
        let replacement = get(&mut runtime, get_sequence, &bytes);
        let state = runtime.win16.as_ref().unwrap();
        assert_ne!(replacement, 0);
        assert_eq!(state.global_size(replacement).unwrap(), 3);
        assert_eq!(state.clipboard_state.get(FORMAT).unwrap().ownership,
            GuestClipboardOwnership::BorrowedFromClipboard);
        assert_ne!(state.global_handles[&replacement], original_identity);
    }
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], br"C:\CLIP.NE").unwrap();
    get(&mut runtime, Some(21), &[0x41, 0x7f]);
    let replacement = get(&mut runtime, Some(21), &[0x41, 0x7f, 0]);
    assert_eq!(runtime.win16.as_ref().unwrap().global_size(replacement).unwrap(), 3);
}

#[test]
fn exact_readbacks_and_earlier_observations_cannot_establish_the_placement_sequence() {
    for placement in [None, Some(21)] {
        let mut runtime = Runtime::load(&tiny_ne_executable(), &[], br"C:\CLIP.NE").unwrap();
        // Seed 21 before Set, including when Set receives no sequence of its own.
        call(&mut runtime, ClipboardRequest::CountFormats, ClipboardOperation::CountFormats,
            Some(21), ClipboardResult::Count(0));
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
