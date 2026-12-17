//! Real service frames and checked RETF decisions over task-owned heap blocks.
use super::*;
use crate::Runtime;
use crate::win16_runtime::{
    ImportBinding,
    execute::Win16TaskExecutionEnded,
    test_support::{NoHost, tiny_ne_executable},
};
use guest_core::{GuestMemory, Selector, io::NoPorts};
use win16_abi::global::{GMEM_DISCARDABLE, GMEM_DISCARDED, GMEM_NOTIFY};
use win16_abi::{ExportLookupTarget, lookup_export};

fn fixture() -> (Runtime, u32) {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], br"C:\NOTIFY.NE").unwrap();
    let callback = (u32::from(runtime.cpu.regs.cs) << 16) | 0x80;
    let state = runtime.win16.as_mut().unwrap();
    let pointer = state.selectors.pointer_from_far(callback).unwrap();
    let physical = state
        .selectors
        .translate(pointer, Access::Execute, 3, &runtime.memory)
        .unwrap();
    runtime.memory.write(physical, &[0xca, 2, 0]).unwrap();
    (runtime, callback)
}

fn api(runtime: &mut Runtime, ordinal: u16, arguments: &[u8]) -> Result<(), RuntimeError> {
    let state = runtime.win16.as_mut().unwrap();
    let descriptor = lookup_export(b"KERNEL", ExportLookupTarget::Ordinal(ordinal)).unwrap();
    let mut bytes = runtime.cpu.regs.ip().to_le_bytes().to_vec();
    bytes.extend_from_slice(&runtime.cpu.regs.cs.to_le_bytes());
    bytes.extend_from_slice(arguments);
    let sp = runtime.cpu.regs.sp() - u16::try_from(bytes.len()).unwrap();
    let pointer = state
        .selectors
        .pointer_from_raw(Selector(runtime.cpu.regs.ss), sp)
        .unwrap();
    state
        .selectors
        .write(&mut runtime.memory, pointer, &bytes)
        .unwrap();
    let slot = state.bindings.len();
    state.bindings.push(ImportBinding::Supported(descriptor));
    runtime.cpu.regs.cs = state.gate_selector.0;
    runtime.cpu.regs.set_ip((slot * 2) as u16);
    runtime.cpu.regs.set_sp(sp);
    state
        .dispatch(
            &mut runtime.cpu,
            &mut runtime.memory,
            &mut runtime.dos,
            &mut NoHost,
            0,
        )
        .map(|_| ())
}

fn allocate(runtime: &mut Runtime, notify: bool) -> u16 {
    let flags = GMEM_MOVEABLE | GMEM_DISCARDABLE | if notify { GMEM_NOTIFY } else { 0 };
    let handle = runtime
        .win16
        .as_mut()
        .unwrap()
        .global_alloc(flags, 512, &mut runtime.memory, &mut NoHost)
        .unwrap();
    assert_ne!(handle, 0);
    handle
}

fn discarded(runtime: &Runtime, handle: u16) -> bool {
    runtime.win16.as_ref().unwrap().kernel_global_flags(handle) & u32::from(GMEM_DISCARDED) != 0
}

fn discard(runtime: &mut Runtime, handle: u16) {
    let mut args = GMEM_MOVEABLE.to_le_bytes().to_vec();
    args.extend_from_slice(&0_u32.to_le_bytes());
    args.extend_from_slice(&handle.to_le_bytes());
    api(runtime, 16, &args).unwrap();
}

fn main_data_fixture() -> Runtime {
    let mut image = tiny_ne_executable();
    // Movable automatic data and stack in the same segment. The logical
    // extent is 2 bytes of data + stack + heap + the loader's 2 bytes.
    for (offset, word) in [
        (0x50, 0x1000_u16),
        (0x52, 0x5000),
        (0x58, 0),
        (0x8c, 0x0011),
        (0x8e, 2),
    ] {
        image[offset..offset + 2].copy_from_slice(&word.to_le_bytes());
    }
    Runtime::load(&image, &[], br"C:\MAIN.NE").unwrap()
}

fn resize_main_data(runtime: &mut Runtime, handle: u16, size: u32, flags: u16) -> u16 {
    let mut args = flags.to_le_bytes().to_vec();
    args.extend_from_slice(&size.to_le_bytes());
    args.extend_from_slice(&handle.to_le_bytes());
    api(runtime, 16, &args).unwrap();
    runtime.cpu.regs.ax()
}

#[test]
fn global_realloc_main_data_grows_without_moving_the_stack() {
    let mut runtime = main_data_fixture();
    let (ss, sp) = (runtime.cpu.regs.ss, runtime.cpu.regs.sp());
    assert_eq!(ss, runtime.cpu.regs.ds);
    api(&mut runtime, 21, &ss.to_le_bytes()).unwrap();
    let handle = runtime.cpu.regs.ax();
    assert_eq!((handle, runtime.cpu.regs.dx()), (ss - 1, ss));
    let state = runtime.win16.as_mut().unwrap();
    let primary = state.instance_selector;
    let base = state.selectors.describe(primary).unwrap().base;
    assert_eq!(state.global_size(handle).unwrap(), 0x6004);
    let short = state
        .selectors
        .alloc_block(
            base,
            64,
            win16_abi::AccessRights::read_write(),
            &runtime.memory,
        )
        .unwrap();
    runtime
        .memory
        .write(base, &0x7304_u16.to_le_bytes())
        .unwrap();

    assert_eq!(resize_main_data(&mut runtime, handle, 0x8304, 0), handle);
    assert_eq!(
        (
            runtime.cpu.regs.ss,
            runtime.cpu.regs.sp(),
            runtime.cpu.regs.ds
        ),
        (ss, sp, ss)
    );
    api(&mut runtime, 20, &handle.to_le_bytes()).unwrap();
    assert_eq!((runtime.cpu.regs.dx(), runtime.cpu.regs.ax()), (0, 0x8304));
    let state = runtime.win16.as_ref().unwrap();
    assert_eq!(state.selectors.reference(Selector(ss)).unwrap(), primary);
    let descriptor = state.selectors.describe(primary).unwrap();
    assert_eq!((descriptor.base, descriptor.limit), (base, 0x8303));
    assert_eq!(state.selectors.describe(short).unwrap().limit, 63);
    assert_eq!(state.global_size(ss).unwrap(), 0x8304);
    assert!(!state.global_handles.contains_key(&handle));
    let mut marker = [0; 2];
    runtime.memory.read_physical(base, &mut marker).unwrap();
    assert_eq!(marker, 0x7304_u16.to_le_bytes());
    // A second extension revalidates both copies of the loaded segment.
    assert_eq!(resize_main_data(&mut runtime, handle, 0x10000, 0), handle);
    assert_eq!(
        runtime.win16.as_ref().unwrap().global_size(handle).unwrap(),
        0x10000
    );
}

#[test]
fn global_realloc_main_data_rejects_wrong_identity_flags_extent_and_alias() {
    let mut runtime = main_data_fixture();
    let state = runtime.win16.as_ref().unwrap();
    let handle = state.instance_handle;
    let primary = state.instance_selector;
    let before = state.selectors.describe(primary).unwrap();
    let code = runtime.cpu.regs.cs;
    let module = state.modules.main;
    for (word, size, flags) in [
        (module, 0x8304, 0),
        (code, 0x8304, 0),
        (primary.raw().0, 0x8304, 0),
        (handle, 0x8304, GMEM_MODIFY),
        (handle, 0, GMEM_MOVEABLE),
        (handle, 0x6003, 0),
        (handle, 0x10001, 0),
    ] {
        assert_eq!(resize_main_data(&mut runtime, word, size, flags), 0);
    }
    let state = runtime.win16.as_mut().unwrap();
    let longer = state
        .selectors
        .alloc_block(
            before.base,
            0x6005,
            win16_abi::AccessRights::read_write(),
            &runtime.memory,
        )
        .unwrap();
    assert_eq!(resize_main_data(&mut runtime, handle, 0x8304, 0), 0);
    let state = runtime.win16.as_ref().unwrap();
    assert_eq!(state.selectors.describe(primary).unwrap(), before);
    assert_eq!(state.selectors.describe(longer).unwrap().limit, 0x6004);
    assert_eq!(state.global_size(handle).unwrap(), 0x6004);
    assert_eq!(state.automatic_data.as_ref().unwrap().size, 0x6004);
}

#[test]
fn global_alloc_import_initializes_resident_and_empty_movable_descriptors() {
    let (mut runtime, _) = fixture();
    for (flags, size, expected_access) in [
        (GMEM_MOVEABLE, 16_u32, 0x00f3),
        (GMEM_MOVEABLE | GMEM_DISCARDABLE, 0x10010, 0x01f3),
        (GMEM_MOVEABLE, 0, 0x0073),
        (GMEM_MOVEABLE | GMEM_DISCARDABLE, 0, 0x0173),
    ] {
        let mut args = size.to_le_bytes().to_vec();
        args.extend_from_slice(&flags.to_le_bytes());
        api(&mut runtime, 15, &args).unwrap();
        let handle = runtime.cpu.regs.ax();
        assert_ne!(handle, 0);
        let state = runtime.win16.as_ref().unwrap();
        let primary = state.global_selectors[&handle];
        assert_eq!(
            state.selectors.selector_access_rights(primary),
            Ok(expected_access)
        );
        let descriptor = state.selectors.describe(primary).unwrap();
        assert_eq!(descriptor.present, size != 0);
        if size == 0 {
            assert_eq!(
                descriptor.limit,
                u32::from(state.current_task_handle().unwrap())
            );
            for access in [Access::Read, Access::Write, Access::Execute] {
                assert!(
                    state
                        .selectors
                        .translate(
                            win16_abi::SegmentedPointer::new(primary, 0),
                            access,
                            1,
                            &runtime.memory
                        )
                        .is_err()
                );
            }
            let mut resize = GMEM_MOVEABLE.to_le_bytes().to_vec();
            resize.extend_from_slice(&8_u32.to_le_bytes());
            resize.extend_from_slice(&handle.to_le_bytes());
            api(&mut runtime, 16, &resize).unwrap();
            assert_eq!(runtime.cpu.regs.ax(), handle);
            let state = runtime.win16.as_ref().unwrap();
            let rebound = state.global_selectors[&handle];
            assert_eq!(
                state.selectors.selector_access_rights(rebound),
                Ok(expected_access | 0x80)
            );
            assert_eq!(state.selectors.describe(rebound).unwrap().limit, 7);
        } else {
            assert_eq!(descriptor.limit, (size - 1).min(0xffff));
            if size > 0x10000 {
                let tail = state
                    .selectors
                    .reference(Selector(primary.raw().0 + 8))
                    .unwrap();
                assert_eq!(
                    state.selectors.selector_access_rights(tail),
                    Ok(expected_access)
                );
                assert_eq!(state.selectors.describe(tail).unwrap().limit, 15);
            }
        }
        api(&mut runtime, 17, &handle.to_le_bytes()).unwrap();
        assert_eq!(runtime.cpu.regs.ax(), 0);
    }
    api(&mut runtime, 175, &0_u16.to_le_bytes()).unwrap();
    let state = runtime.win16.as_ref().unwrap();
    let empty = state
        .selectors
        .reference_including_unbacked(Selector(runtime.cpu.regs.ax()))
        .unwrap();
    assert_eq!(state.selectors.selector_access_rights(empty), Ok(0));
    assert!(!state.selectors.describe(empty).unwrap().present);
}

#[test]
fn global_realloc_modify_changes_only_resident_primary_avl_then_restores_the_saved_type() {
    use win16_abi::global::{GMEM_DDESHARE, GMEM_MODIFY};

    let (mut runtime, _) = fixture();
    let mut alloc = 0x10010_u32.to_le_bytes().to_vec();
    alloc.extend_from_slice(&GMEM_MOVEABLE.to_le_bytes());
    api(&mut runtime, 15, &alloc).unwrap();
    let handle = runtime.cpu.regs.ax();
    assert_ne!(handle, 0);
    let owner = 0xbca5_u16;
    let mut set_owner = owner.to_le_bytes().to_vec();
    set_owner.extend_from_slice(&handle.to_le_bytes());
    api(&mut runtime, 403, &set_owner).unwrap();
    assert_eq!(
        runtime.win16.as_ref().unwrap().kernel_far_get_owner(handle),
        owner
    );
    let realloc = |runtime: &mut Runtime, size: u32, flags: u16| {
        let mut args = flags.to_le_bytes().to_vec();
        args.extend_from_slice(&size.to_le_bytes());
        args.extend_from_slice(&handle.to_le_bytes());
        api(runtime, 16, &args).unwrap();
        assert_eq!(runtime.cpu.regs.ax(), handle);
    };
    let observed = |runtime: &Runtime| {
        let state = runtime.win16.as_ref().unwrap();
        let primary = state.global_selectors[&handle];
        (
            primary,
            state.selectors.selector_access_rights(primary).unwrap(),
            state.selectors.describe(primary).unwrap().limit,
            state.kernel_global_flags(handle) as u16,
        )
    };
    let (primary, initial, _, _) = observed(&runtime);
    assert_eq!(initial, 0x00f3);
    let tail = runtime
        .win16
        .as_ref()
        .unwrap()
        .selectors
        .reference(Selector(primary.raw().0 + 8))
        .unwrap();
    for (flags, avl) in [
        (GMEM_DISCARDABLE, 0x0100),
        (0, 0),
        (GMEM_DISCARDABLE, 0x0100),
    ] {
        realloc(&mut runtime, 48, GMEM_MODIFY | flags);
        assert_eq!(observed(&runtime), (primary, 0xf3 | avl, 0xffff, flags));
        assert_eq!(
            runtime
                .win16
                .as_ref()
                .unwrap()
                .selectors
                .selector_access_rights(tail),
            Ok(0x00f3)
        );
    }
    realloc(&mut runtime, 0, GMEM_MOVEABLE);
    let (absent, access, limit, flags) = observed(&runtime);
    assert_eq!(
        (access, limit, flags),
        (0x0173, u32::from(owner), GMEM_DISCARDED | GMEM_DISCARDABLE)
    );
    // With no arena grealloc dispatches on size before GMEM_MODIFY.
    realloc(&mut runtime, 0, GMEM_MODIFY | GMEM_DDESHARE);
    assert_eq!(observed(&runtime), (absent, access, limit, flags));
    realloc(&mut runtime, 16, GMEM_MODIFY | GMEM_DDESHARE);
    let (rebound, access, limit, flags) = observed(&runtime);
    assert_eq!((access, limit, flags), (0x01f3, 15, GMEM_DISCARDABLE));
    assert_eq!(
        runtime.win16.as_ref().unwrap().kernel_far_get_owner(handle),
        owner
    );
    realloc(&mut runtime, 0, GMEM_MODIFY);
    assert_eq!(observed(&runtime), (rebound, 0x00f3, 15, 0));
}

#[test]
fn global_flags_reports_discard_state_and_locks_for_dde_shared_data() {
    use win16_abi::global::{GMEM_DDESHARE, GMEM_INVALID_HANDLE, GMEM_ZEROINIT};

    let (mut runtime, _) = fixture();
    for discardable in [0, GMEM_DISCARDABLE] {
        let flags = GMEM_MOVEABLE | GMEM_ZEROINIT | GMEM_DDESHARE | discardable;
        let mut arguments = 4_u32.to_le_bytes().to_vec();
        arguments.extend_from_slice(&flags.to_le_bytes());
        api(&mut runtime, 15, &arguments).unwrap();
        let handle = runtime.cpu.regs.ax();
        assert_ne!(handle, 0);
        let argument = handle.to_le_bytes();
        let state = runtime.win16.as_ref().unwrap();
        let block = state.heap.info(state.global_handles[&handle]).unwrap();
        assert_eq!(block.allocation_flags & GMEM_DDESHARE, GMEM_DDESHARE);

        // UINT occupies AX. The runtime preserves DX for a word return.
        runtime.cpu.regs.set_dx(0x5aa5);
        api(&mut runtime, 22, &argument).unwrap();
        assert_eq!(runtime.cpu.regs.ax(), discardable);
        assert_eq!(runtime.cpu.regs.dx(), 0x5aa5);
        api(&mut runtime, 18, &argument).unwrap();
        assert_ne!(runtime.cpu.regs.dx(), 0);
        api(&mut runtime, 22, &argument).unwrap();
        assert_eq!(
            runtime.cpu.regs.ax(),
            discardable | u16::from(discardable != 0)
        );
        api(&mut runtime, 19, &argument).unwrap();
        assert_eq!(runtime.cpu.regs.ax(), 0);

        if discardable != 0 {
            discard(&mut runtime, handle);
            assert_eq!(runtime.cpu.regs.ax(), handle);
            api(&mut runtime, 22, &argument).unwrap();
            assert_eq!(runtime.cpu.regs.ax(), GMEM_DISCARDABLE | GMEM_DISCARDED);
        }
        api(&mut runtime, 17, &argument).unwrap();
        assert_eq!(runtime.cpu.regs.ax(), 0);
        api(&mut runtime, 22, &argument).unwrap();
        assert_eq!(runtime.cpu.regs.ax(), GMEM_INVALID_HANDLE);
    }
}

fn parameter(runtime: &Runtime) -> u16 {
    let state = runtime.win16.as_ref().unwrap();
    let pointer = state
        .selectors
        .pointer_from_raw(Selector(runtime.cpu.regs.ss), runtime.cpu.regs.sp() + 4)
        .unwrap();
    let mut bytes = [0; 2];
    state
        .selectors
        .read(&runtime.memory, pointer, &mut bytes)
        .unwrap();
    u16::from_le_bytes(bytes)
}

fn vote(runtime: &mut Runtime, allowed: bool) {
    runtime.cpu.regs.set_ax(u16::from(allowed));
    let state = runtime.win16.as_mut().unwrap();
    let segments = crate::win16_loader::Win16Segments {
        selectors: &state.selectors,
        memory_len: runtime.memory.len(),
    };
    runtime
        .cpu
        .step_with_context(&mut runtime.memory.bus(), &mut NoPorts, &segments)
        .unwrap();
    state
        .finish_callback(
            &mut runtime.cpu,
            &mut runtime.memory,
            &mut runtime.dos,
            &mut NoHost,
        )
        .unwrap();
}

fn clean(runtime: &Runtime) {
    let state = runtime.win16.as_ref().unwrap();
    assert!(!state.global_notify.has_active_frames());
    assert!(state.callback_kinds.is_empty());
    assert!(state.legacy_cpu_frames.is_empty());
}

#[test]
fn global_notify_registration_is_void_checked_replaceable_and_clearable() {
    let (mut runtime, callback) = fixture();
    runtime.cpu.regs.set_ax(0xa55a);
    runtime.cpu.regs.set_dx(0x5aa5);
    let saved = runtime.cpu.regs.clone();
    api(&mut runtime, 154, &callback.to_le_bytes()).unwrap();
    assert_eq!(runtime.cpu.regs, saved);
    let state = runtime.win16.as_mut().unwrap();
    let owner = state.current_task_owner().unwrap();
    let pointer = state.global_notify.registrations[&owner];
    let bad = (u32::from(runtime.cpu.regs.ds) << 16) | 1;
    assert!(state.kernel_global_notify(bad, &runtime.memory).is_err());
    assert_eq!(state.global_notify.registrations[&owner], pointer);
    state
        .kernel_global_notify(callback + 1, &runtime.memory)
        .unwrap();
    assert_eq!(
        state.global_notify.registrations[&owner].far_value(),
        callback + 1
    );
    state.kernel_global_notify(0, &runtime.memory).unwrap();
    assert!(state.global_notify.registrations.is_empty());
    clean(&runtime);
}

#[test]
fn global_notify_input_policy_is_distinct_from_returned_discarded_state() {
    let (mut runtime, _) = fixture();
    let handle = allocate(&mut runtime, true);
    let state = runtime.win16.as_mut().unwrap();
    let identity = state.global_handles[&handle];
    assert!(state.heap.info(identity).unwrap().notify_on_discard);
    assert_eq!(
        state.kernel_global_flags(handle) & u32::from(GMEM_DISCARDED),
        0
    );
    state
        .kernel_global_realloc(handle, 256, GMEM_MOVEABLE, &mut runtime.memory, &mut NoHost)
        .unwrap();
    assert!(state.heap.info(identity).unwrap().notify_on_discard);
    discard(&mut runtime, handle); // No registered callback: ordinary discard.
    assert!(discarded(&runtime, handle));
    clean(&runtime);
}

#[test]
fn global_notify_discard_uses_one_word_pascal_argument_and_honors_veto() {
    for allowed in [false, true] {
        let (mut runtime, callback) = fixture();
        let handle = allocate(&mut runtime, true);
        api(&mut runtime, 154, &callback.to_le_bytes()).unwrap();
        let saved = runtime.cpu.regs.clone();
        discard(&mut runtime, handle);
        assert_eq!(runtime.cpu.regs.cs, (callback >> 16) as u16);
        assert_eq!(runtime.cpu.regs.ip(), callback as u16);
        assert_eq!(runtime.cpu.regs.ax(), runtime.cpu.regs.ss);
        assert_eq!(
            (runtime.cpu.regs.ds, runtime.cpu.regs.es),
            (runtime.cpu.regs.ss, runtime.cpu.regs.ss)
        );
        assert_eq!(parameter(&runtime), handle);
        assert!(!discarded(&runtime, handle));
        vote(&mut runtime, allowed);
        assert_eq!(discarded(&runtime, handle), allowed);
        assert_eq!(runtime.cpu.regs.ax(), if allowed { handle } else { 0 });
        assert_eq!(
            (
                runtime.cpu.regs.cs,
                runtime.cpu.regs.ip(),
                runtime.cpu.regs.sp(),
                runtime.cpu.regs.ds
            ),
            (saved.cs, saved.ip(), saved.sp(), saved.ds)
        );
        clean(&runtime);
    }
}

#[test]
fn global_notify_compaction_continues_past_a_veto_and_ignores_unmarked_blocks() {
    let (mut runtime, callback) = fixture();
    let vetoed = allocate(&mut runtime, true);
    let unmarked = allocate(&mut runtime, false);
    let accepted = allocate(&mut runtime, true);
    api(&mut runtime, 154, &callback.to_le_bytes()).unwrap();
    api(&mut runtime, 25, &u32::MAX.to_le_bytes()).unwrap();
    assert_eq!(parameter(&runtime), vetoed);
    vote(&mut runtime, false);
    assert_eq!(parameter(&runtime), accepted);
    assert!(discarded(&runtime, unmarked));
    vote(&mut runtime, true);
    assert!(!discarded(&runtime, vetoed));
    assert!(discarded(&runtime, accepted));
    clean(&runtime);
}

#[test]
fn global_notify_freed_candidate_cannot_discard_a_reused_guest_word() {
    let (mut runtime, callback) = fixture();
    let handle = allocate(&mut runtime, true);
    api(&mut runtime, 154, &callback.to_le_bytes()).unwrap();
    discard(&mut runtime, handle);
    let state = runtime.win16.as_mut().unwrap();
    let old = state.global_handles[&handle];
    assert_eq!(state.global_free(handle).unwrap(), 0);
    let replacement = allocate(&mut runtime, true);
    let state = runtime.win16.as_mut().unwrap();
    let next = state.global_handles[&replacement];
    assert_ne!(old, next);
    // Force WORD-table reuse independently of the selector allocator's cursor.
    // The old callback must reject this new allocation identity before any API.
    state.global_handles.insert(handle, next);
    vote(&mut runtime, true);
    assert_eq!(runtime.cpu.regs.ax(), 0);
    assert!(
        !runtime
            .win16
            .as_ref()
            .unwrap()
            .heap
            .info(next)
            .unwrap()
            .discarded
    );
    clean(&runtime);
}

#[test]
fn global_notify_memory_freed_is_word_arithmetic_and_stops_the_discard_pass() {
    let (mut runtime, callback) = fixture();
    api(&mut runtime, 126, &7_u16.to_le_bytes()).unwrap();
    assert_eq!((runtime.cpu.regs.ax(), runtime.cpu.regs.dx()), (0, 0));
    let first = allocate(&mut runtime, true);
    let second = allocate(&mut runtime, true);
    api(&mut runtime, 154, &callback.to_le_bytes()).unwrap();
    let minimum = runtime
        .win16
        .as_ref()
        .unwrap()
        .heap
        .maximum_available()
        .unwrap()
        + 16;
    api(&mut runtime, 25, &minimum.to_le_bytes()).unwrap();
    assert_eq!(parameter(&runtime), first);
    api(&mut runtime, 126, &0_u16.to_le_bytes()).unwrap();
    let needed = runtime.cpu.regs.ax();
    assert_ne!(needed, 0);
    api(&mut runtime, 126, &u16::MAX.to_le_bytes()).unwrap();
    assert_eq!(
        (runtime.cpu.regs.ax(), runtime.cpu.regs.dx()),
        (needed.wrapping_sub(u16::MAX), 0)
    );
    vote(&mut runtime, false);
    assert!(!discarded(&runtime, first));
    assert!(!discarded(&runtime, second));
    clean(&runtime);
}

#[test]
fn global_notify_nested_discard_decisions_restore_the_exact_outer_owner() {
    let (mut runtime, callback) = fixture();
    let first = allocate(&mut runtime, true);
    let second = allocate(&mut runtime, true);
    api(&mut runtime, 154, &callback.to_le_bytes()).unwrap();
    discard(&mut runtime, first);
    let outer_sp = runtime.cpu.regs.sp();
    discard(&mut runtime, second);
    assert_eq!(
        runtime.win16.as_ref().unwrap().global_notify.frames.len(),
        2
    );
    vote(&mut runtime, true);
    assert_eq!(runtime.cpu.regs.sp(), outer_sp);
    assert_eq!(parameter(&runtime), first);
    vote(&mut runtime, false);
    assert!(!discarded(&runtime, first));
    assert!(discarded(&runtime, second));
    clean(&runtime);
}

#[test]
fn global_notify_terminal_abort_never_commits_an_unreturned_vote() {
    let (mut runtime, callback) = fixture();
    let handle = allocate(&mut runtime, true);
    api(&mut runtime, 154, &callback.to_le_bytes()).unwrap();
    discard(&mut runtime, handle);
    let state = runtime.win16.as_mut().unwrap();
    state
        .cancel_global_notify_for_teardown(
            &Win16TaskExecutionEnded::for_test(),
            &mut runtime.cpu,
            &mut runtime.dos,
            &mut runtime.memory,
        )
        .unwrap();
    let owner = state.current_task_owner().unwrap();
    state.global_notify.retire_task(owner).unwrap();
    assert!(!discarded(&runtime, handle));
    clean(&runtime);
}

#[test]
fn global_notify_allocation_pressure_retries_after_the_real_callback() {
    let (mut runtime, callback) = fixture();
    let handle = allocate(&mut runtime, true);
    api(&mut runtime, 154, &callback.to_le_bytes()).unwrap();
    let requested = runtime
        .win16
        .as_ref()
        .unwrap()
        .heap
        .maximum_available()
        .unwrap()
        + 16;
    let mut args = requested.to_le_bytes().to_vec();
    args.extend_from_slice(&GMEM_MOVEABLE.to_le_bytes());
    api(&mut runtime, 15, &args).unwrap();
    assert_eq!(parameter(&runtime), handle);
    vote(&mut runtime, true);
    assert!(discarded(&runtime, handle));
    let result = runtime.cpu.regs.ax();
    assert_ne!(result, 0);
    assert_eq!(
        (
            runtime.cpu.regs.bx(),
            runtime.cpu.regs.cx(),
            runtime.cpu.regs.es
        ),
        (result, result, 0)
    );
    assert_eq!(
        runtime.win16.as_ref().unwrap().global_size(result).unwrap(),
        requested
    );
    clean(&runtime);
}

#[test]
fn discarded_reallocation_with_modify_retries_allocation_after_global_notify() {
    use win16_abi::global::GMEM_MODIFY;

    let (mut runtime, callback) = fixture();
    let largest = runtime
        .win16
        .as_ref()
        .unwrap()
        .heap
        .maximum_available()
        .unwrap();
    let state = runtime.win16.as_mut().unwrap();
    let padding = state
        .global_alloc(0, largest - 0x2000, &mut runtime.memory, &mut NoHost)
        .unwrap();
    assert_ne!(padding, 0);
    let empty = state
        .global_alloc(GMEM_MOVEABLE, 0, &mut runtime.memory, &mut NoHost)
        .unwrap();
    assert_ne!(empty, 0);
    let owner = state.kernel_far_get_owner(empty);
    let victim = allocate(&mut runtime, true);
    api(&mut runtime, 154, &callback.to_le_bytes()).unwrap();
    let size = runtime
        .win16
        .as_ref()
        .unwrap()
        .heap
        .maximum_available()
        .unwrap()
        + 16;
    let mut args = GMEM_MODIFY.to_le_bytes().to_vec();
    args.extend_from_slice(&size.to_le_bytes());
    args.extend_from_slice(&empty.to_le_bytes());
    api(&mut runtime, 16, &args).unwrap();
    assert_eq!(parameter(&runtime), victim);
    assert!(discarded(&runtime, empty));
    vote(&mut runtime, true);
    assert_eq!(runtime.cpu.regs.ax(), empty);
    assert!(!discarded(&runtime, empty));
    assert!(discarded(&runtime, victim));
    let state = runtime.win16.as_ref().unwrap();
    assert_eq!(state.global_size(empty).unwrap(), size);
    assert_eq!(state.kernel_far_get_owner(empty), owner);
    assert_eq!(
        state
            .selectors
            .selector_access_rights(state.global_selectors[&empty]),
        Ok(0x00f3)
    );
    clean(&runtime);
}

#[test]
fn global_notify_reallocation_pressure_retains_the_original_allocation_identity() {
    let (mut runtime, callback) = fixture();
    // Keep this growth below 64 KiB. Expanding a huge selector run next to
    // another stable HGLOBAL is a separate allocator constraint, tested below.
    let largest = runtime
        .win16
        .as_ref()
        .unwrap()
        .heap
        .maximum_available()
        .unwrap();
    let padding = runtime
        .win16
        .as_mut()
        .unwrap()
        .global_alloc(0, largest - 0x2000, &mut runtime.memory, &mut NoHost)
        .unwrap();
    assert_ne!(padding, 0);
    let growing = allocate(&mut runtime, true);
    let victim = allocate(&mut runtime, true);
    api(&mut runtime, 154, &callback.to_le_bytes()).unwrap();
    let requested = runtime
        .win16
        .as_ref()
        .unwrap()
        .heap
        .maximum_available()
        .unwrap()
        + 16;
    let mut args = GMEM_MOVEABLE.to_le_bytes().to_vec();
    args.extend_from_slice(&requested.to_le_bytes());
    args.extend_from_slice(&growing.to_le_bytes());
    api(&mut runtime, 16, &args).unwrap();
    assert_eq!(parameter(&runtime), victim);
    vote(&mut runtime, true);
    assert_eq!(runtime.cpu.regs.ax(), growing);
    assert_eq!(
        runtime
            .win16
            .as_ref()
            .unwrap()
            .global_size(growing)
            .unwrap(),
        requested
    );
    clean(&runtime);
}

#[test]
fn global_notify_immediate_resize_does_not_pin_the_callers_data_selector() {
    let (mut runtime, callback) = fixture();
    api(&mut runtime, 154, &callback.to_le_bytes()).unwrap();
    let state = runtime.win16.as_mut().unwrap();
    let handle = state
        .global_alloc(GMEM_MOVEABLE, 512, &mut runtime.memory, &mut NoHost)
        .unwrap();
    let far = state.global_lock(handle, &runtime.memory).unwrap();
    runtime.cpu.regs.ds = (far >> 16) as u16;
    let mut args = GMEM_MOVEABLE.to_le_bytes().to_vec();
    args.extend_from_slice(&1024_u32.to_le_bytes());
    args.extend_from_slice(&handle.to_le_bytes());
    api(&mut runtime, 16, &args).unwrap();
    assert_eq!(runtime.cpu.regs.ax(), handle);
    assert_eq!(
        runtime.win16.as_ref().unwrap().global_size(handle).unwrap(),
        1024
    );
    clean(&runtime);
}

#[test]
fn global_notify_huge_selector_growth_failure_keeps_the_original_data() {
    let (mut runtime, callback) = fixture();
    let growing = allocate(&mut runtime, true);
    let victim = allocate(&mut runtime, true);
    let state = runtime.win16.as_mut().unwrap();
    let far = state.global_lock(growing, &runtime.memory).unwrap();
    let pointer = state.selectors.pointer_from_far(far).unwrap();
    state
        .selectors
        .write(&mut runtime.memory, pointer, b"kept")
        .unwrap();
    state.global_unlock(growing).unwrap();
    api(&mut runtime, 154, &callback.to_le_bytes()).unwrap();
    let requested = runtime
        .win16
        .as_ref()
        .unwrap()
        .heap
        .maximum_available()
        .unwrap()
        + 16;
    let mut args = GMEM_MOVEABLE.to_le_bytes().to_vec();
    args.extend_from_slice(&requested.to_le_bytes());
    args.extend_from_slice(&growing.to_le_bytes());
    api(&mut runtime, 16, &args).unwrap();
    assert_eq!(parameter(&runtime), victim);
    vote(&mut runtime, true);
    assert_eq!(runtime.cpu.regs.ax(), 0); // Stable adjacent selectors cannot be replaced.
    assert!(discarded(&runtime, victim));
    let state = runtime.win16.as_mut().unwrap();
    assert_eq!(state.global_size(growing).unwrap(), 512);
    let far = state.global_lock(growing, &runtime.memory).unwrap();
    let pointer = state.selectors.pointer_from_far(far).unwrap();
    let mut bytes = [0; 4];
    state
        .selectors
        .read(&runtime.memory, pointer, &mut bytes)
        .unwrap();
    assert_eq!(&bytes, b"kept");
    state.global_unlock(growing).unwrap();
    clean(&runtime);
}
