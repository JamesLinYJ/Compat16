//! GlobalFix/GlobalUnfix void service returns preserve independent heap effects.
use super::super::{
    ImportBinding,
    test_support::{NoHost, tiny_ne_executable},
};
use super::*;
use crate::Runtime;
use dos_kernel::{
    DosDirectoryEntry, DosFileAccess, DosFileSharing, DosHost, DosHostError, DosHostFile,
    DosHostSearch, DosIoctlObjectInfo, DosIoctlStream, DosSeekOrigin,
};
use win16_abi::{ExportLookupTarget, lookup_export};

// Only the real INT21 resize's read-only system-table queries are allowed.
// Keep NoHost strict for every Win16 call and all other fixture operations.
#[derive(Default)]
struct DosResizeHost {
    drive_queries: std::cell::Cell<usize>,
    stream_queries: std::cell::RefCell<Vec<DosIoctlStream>>,
}

impl DosHost for DosResizeHost {
    fn read_stdin(&mut self, _output: &mut [u8]) -> Result<usize, DosHostError> {
        panic!("unexpected host call")
    }
    fn try_read_stdin(&mut self) -> Result<Option<u8>, DosHostError> {
        panic!("unexpected host call")
    }
    fn write_stdout(&mut self, _input: &[u8]) -> Result<usize, DosHostError> {
        panic!("unexpected host call")
    }
    fn write_stderr(&mut self, _input: &[u8]) -> Result<usize, DosHostError> {
        panic!("unexpected host call")
    }
    fn flush_stdin(&mut self) -> Result<(), DosHostError> {
        panic!("unexpected host call")
    }
    fn file_create(&mut self, _path: &[u8], _attributes: u8) -> Result<DosHostFile, DosHostError> {
        panic!("unexpected host call")
    }
    fn file_open(
        &mut self,
        _path: &[u8],
        _access: DosFileAccess,
    ) -> Result<DosHostFile, DosHostError> {
        panic!("unexpected host call")
    }
    fn file_open_with_sharing(
        &mut self,
        _path: &[u8],
        _access: DosFileAccess,
        _sharing: DosFileSharing,
    ) -> Result<DosHostFile, DosHostError> {
        panic!("unexpected host call")
    }
    fn file_duplicate(&mut self, _file: DosHostFile) -> Result<DosHostFile, DosHostError> {
        panic!("unexpected host call")
    }
    fn file_close(&mut self, _file: DosHostFile) -> Result<(), DosHostError> {
        panic!("unexpected host call")
    }
    fn file_read(&mut self, _file: DosHostFile, _output: &mut [u8]) -> Result<usize, DosHostError> {
        panic!("unexpected host call")
    }
    fn file_write(&mut self, _file: DosHostFile, _input: &[u8]) -> Result<usize, DosHostError> {
        panic!("unexpected host call")
    }
    fn file_seek(
        &mut self,
        _file: DosHostFile,
        _offset: i32,
        _origin: DosSeekOrigin,
    ) -> Result<u32, DosHostError> {
        panic!("unexpected host call")
    }
    fn file_set_len(&mut self, _file: DosHostFile, _length: u32) -> Result<(), DosHostError> {
        panic!("unexpected host call")
    }
    fn file_delete(&mut self, _path: &[u8]) -> Result<(), DosHostError> {
        panic!("unexpected host call")
    }
    fn directory_create(&mut self, _path: &[u8]) -> Result<(), DosHostError> {
        panic!("unexpected host call")
    }
    fn directory_remove(&mut self, _path: &[u8]) -> Result<(), DosHostError> {
        panic!("unexpected host call")
    }
    fn directory_set_current(&mut self, _path: &[u8]) -> Result<(), DosHostError> {
        panic!("unexpected host call")
    }
    fn directory_get_current(
        &mut self,
        _drive: u8,
        _output: &mut [u8],
    ) -> Result<usize, DosHostError> {
        panic!("unexpected host call")
    }
    fn file_rename(&mut self, _old_path: &[u8], _new_path: &[u8]) -> Result<(), DosHostError> {
        panic!("unexpected host call")
    }
    fn file_get_attributes(&mut self, _path: &[u8]) -> Result<u8, DosHostError> {
        panic!("unexpected host call")
    }
    fn file_set_attributes(&mut self, _path: &[u8], _attributes: u8) -> Result<(), DosHostError> {
        panic!("unexpected host call")
    }
    fn directory_search_open(&mut self, _directory: &[u8]) -> Result<DosHostSearch, DosHostError> {
        panic!("unexpected host call")
    }
    fn directory_search_next(
        &mut self,
        _search: DosHostSearch,
    ) -> Result<Option<DosDirectoryEntry>, DosHostError> {
        panic!("unexpected host call")
    }
    fn directory_search_close(&mut self, _search: DosHostSearch) -> Result<(), DosHostError> {
        panic!("unexpected host call")
    }
    fn guest_code_page(&self) -> text_codec::CodePage {
        panic!("unexpected host call")
    }
    fn current_drive(&self) -> u8 {
        panic!("unexpected host call")
    }
    fn select_drive(&mut self, _drive: u8) -> Result<(), DosHostError> {
        panic!("unexpected host call")
    }
    fn logical_drive_count(&self) -> u8 {
        self.drive_queries.set(self.drive_queries.get() + 1);
        3
    }
    fn standard_ioctl_info(
        &self,
        stream: DosIoctlStream,
    ) -> Result<DosIoctlObjectInfo, DosHostError> {
        self.stream_queries.borrow_mut().push(stream);
        // This mock GUI process has no native standard streams. DOS refresh
        // explicitly accepts this classification without inventing CON devices.
        Err(DosHostError::new(dos_kernel::DosErrorCode::InvalidHandle))
    }
}

fn fixture() -> Runtime {
    Runtime::load(&tiny_ne_executable(), &[], br"C:\GLOBALFIX.NE").unwrap()
}

fn call(runtime: &mut Runtime, ordinal: u16, handle: u16, expected_cx: u16) {
    invoke_heap_gate(runtime, ordinal, handle);
    // Project Void policy; CX is a separate, existing compatibility result.
    assert_eq!(
        (runtime.cpu.regs.ax(), runtime.cpu.regs.dx()),
        (0xa55a, 0x5aa5)
    );
    assert_eq!(runtime.cpu.regs.cx(), expected_cx);
}

fn invoke_heap_gate(runtime: &mut Runtime, ordinal: u16, handle: u16) {
    invoke_heap_words(runtime, ordinal, &[handle]);
}

fn invoke_heap_words(runtime: &mut Runtime, ordinal: u16, stack_words: &[u16]) {
    // Reuse the fixture's bounded stack frame for every service call.
    runtime.cpu.regs.set_sp(0x80);
    let return_to = (
        runtime.cpu.regs.cs,
        runtime.cpu.regs.ip(),
        0x84 + 2 * stack_words.len() as u16,
    );
    let state = runtime.win16.as_mut().unwrap();
    let mut bytes = Vec::from(return_to.1.to_le_bytes());
    bytes.extend_from_slice(&return_to.0.to_le_bytes());
    for word in stack_words {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes.extend_from_slice(&[0x12, 0x34]);
    let pointer = state
        .selectors
        .pointer_from_raw(Selector(runtime.cpu.regs.ss), 0x80)
        .unwrap();
    state
        .selectors
        .write(&mut runtime.memory, pointer, &bytes)
        .unwrap();
    let slot = state.bindings.len();
    state.bindings.push(ImportBinding::Supported(
        lookup_export(b"KERNEL", ExportLookupTarget::Ordinal(ordinal)).unwrap(),
    ));
    runtime.cpu.regs.cs = state.gate_selector.0;
    runtime.cpu.regs.set_ip((slot * 2) as u16);
    runtime.cpu.regs.set_ax(0xa55a);
    runtime.cpu.regs.set_dx(0x5aa5);
    runtime.cpu.regs.set_cx(0x9876);
    state
        .dispatch(
            &mut runtime.cpu,
            &mut runtime.memory,
            &mut runtime.dos,
            &mut NoHost,
            0,
        )
        .unwrap();
    assert_eq!(
        (
            runtime.cpu.regs.cs,
            runtime.cpu.regs.ip(),
            runtime.cpu.regs.sp()
        ),
        return_to
    );
    let mut after = vec![0; bytes.len()];
    state
        .selectors
        .read(&runtime.memory, pointer, &mut after)
        .unwrap();
    assert_eq!(after, bytes);
}

fn allocate(runtime: &mut Runtime, flags: u16) -> u16 {
    let handle = runtime
        .win16
        .as_mut()
        .unwrap()
        .global_alloc(flags, 32, &mut runtime.memory, &mut NoHost)
        .unwrap();
    assert_ne!(handle, 0);
    handle
}
fn locks(runtime: &Runtime, handle: u16) -> u16 {
    let state = runtime.win16.as_ref().unwrap();
    state
        .heap
        .info(state.global_handles[&handle])
        .unwrap()
        .lock_count
}

#[test]
fn global_page_locks_resolve_movable_handles_before_selector_flags() {
    for (lock, unlock) in [(191, 192), (230, 231)] {
        let mut runtime = fixture();
        let first = allocate(&mut runtime, 0);
        let second = allocate(&mut runtime, GMEM_MOVEABLE);
        let primary = runtime.win16.as_ref().unwrap().global_selectors[&second]
            .raw()
            .0;
        assert_eq!(primary, first + 8);
        assert_eq!(second, primary - 1);

        for (api, word, expected) in [
            (lock, second, 1),
            (lock, first, 1),
            (lock, primary | 3, 2),
            (unlock, second, 1),
            (unlock, first, 0),
            (unlock, primary, 0),
        ] {
            invoke_heap_gate(&mut runtime, api, word);
            assert_eq!(runtime.cpu.regs.ax(), expected, "KERNEL.{api}({word:#06x})");
        }
        let state = runtime.win16.as_mut().unwrap();
        assert_eq!(state.global_free(first).unwrap(), 0);
        assert_eq!(state.global_free(second).unwrap(), 0);
    }
}

#[test]
fn global_page_locks_on_discarded_handles_leave_the_previous_slot_pinned() {
    let mut runtime = fixture();
    let first = allocate(&mut runtime, 0);
    let discarded = runtime
        .win16
        .as_mut()
        .unwrap()
        .global_alloc(GMEM_MOVEABLE, 0, &mut runtime.memory, &mut NoHost)
        .unwrap();
    assert_eq!(discarded, first + 7);
    for (api, word, expected) in [
        (191, first, 1),
        (192, discarded, 0),
        (191, discarded, 0),
        (191, first, 2),
        (192, first, 1),
        (192, first, 0),
    ] {
        invoke_heap_gate(&mut runtime, api, word);
        assert_eq!(runtime.cpu.regs.ax(), expected, "KERNEL.{api}({word:#06x})");
    }
}

#[test]
fn global_fix_unfix_void_preserve_counts_cx_and_independent_global_lock() {
    for flags in [0, GMEM_MOVEABLE, GMEM_MOVEABLE | GMEM_DISCARDABLE] {
        let mut runtime = fixture();
        let allocations = runtime.win16.as_ref().unwrap().heap.allocation_count();
        let handle = allocate(&mut runtime, flags);
        let discardable = flags & GMEM_DISCARDABLE != 0;
        let global_count = u16::from(discardable);
        assert_ne!(
            runtime
                .win16
                .as_mut()
                .unwrap()
                .global_lock(handle, &runtime.memory)
                .unwrap(),
            0
        );
        assert_eq!(locks(&runtime, handle), global_count);
        call(&mut runtime, 197, handle, 0x9876);
        call(&mut runtime, 197, handle, 0x9876);
        assert_eq!(locks(&runtime, handle), global_count + 2);
        assert_eq!(
            runtime.win16.as_mut().unwrap().global_free(handle).unwrap(),
            handle
        );
        call(&mut runtime, 198, handle, global_count + 1);
        assert_eq!(locks(&runtime, handle), global_count + 1);
        call(&mut runtime, 198, handle, global_count);
        assert_eq!(locks(&runtime, handle), global_count);
        // Underflow never consumes a remaining GlobalLock reference.
        call(&mut runtime, 198, handle, 0);
        assert_eq!(locks(&runtime, handle), global_count);
        if discardable {
            assert_eq!(
                runtime.win16.as_mut().unwrap().global_free(handle).unwrap(),
                handle
            );
        }
        // Fixed memory is not movable, so GlobalUnlock returns nonzero and
        // does not change the lock count. Movable objects here are fully unlocked.
        let expected_unlock = u16::from(flags & GMEM_MOVEABLE == 0);
        assert_eq!(
            runtime
                .win16
                .as_mut()
                .unwrap()
                .global_unlock(handle)
                .unwrap(),
            expected_unlock
        );
        assert_eq!(
            runtime.win16.as_mut().unwrap().global_free(handle).unwrap(),
            0
        );
        assert_eq!(
            runtime.win16.as_ref().unwrap().heap.allocation_count(),
            allocations
        );
    }
}

#[test]
fn global_fix_unfix_void_invalid_handles_and_overflow_do_not_invent_results() {
    let mut runtime = fixture();
    let allocations = runtime.win16.as_ref().unwrap().heap.allocation_count();
    for handle in [0, 0xffff] {
        call(&mut runtime, 197, handle, 0x9876);
        call(&mut runtime, 198, handle, 0);
    }
    assert_eq!(
        runtime.win16.as_ref().unwrap().heap.allocation_count(),
        allocations
    );
    let handle = allocate(&mut runtime, GMEM_MOVEABLE | GMEM_DISCARDABLE);
    let state = runtime.win16.as_mut().unwrap();
    let identity = state.global_handles[&handle];
    state.global_lock(handle, &runtime.memory).unwrap();
    for _ in 1..u16::MAX {
        state.heap.fix(identity).unwrap();
    }
    assert_eq!(locks(&runtime, handle), u16::MAX);
    call(&mut runtime, 197, handle, 0x9876);
    assert_eq!(locks(&runtime, handle), u16::MAX);
    call(&mut runtime, 198, handle, u16::MAX - 1);
    assert_eq!(locks(&runtime, handle), u16::MAX - 1);
    let state = runtime.win16.as_mut().unwrap();
    for _ in 0..u16::MAX - 2 {
        state.heap.unfix(identity).unwrap();
    }
    assert_eq!(state.heap.info(identity).unwrap().lock_count, 1);
    state.global_unlock(handle).unwrap();
    assert_eq!(state.global_free(handle).unwrap(), 0);
}

#[test]
fn global_fix_unfix_void_dos_blocks_retain_pins_and_handle_count_saturation() {
    for protected_overlap in [true, false] {
        let mut runtime = fixture();
        if !protected_overlap {
            // Free conventional RAM above the canonical PSP through DOS's real
            // resize operation. A 64KiB request cannot fit in the low free gap,
            // so first-fit places it outside the bootstrap __0000H selector.
            let mut regs = guest_core::Registers {
                es: runtime.dos.psp_segment(),
                ..Default::default()
            };
            regs.set_ax(0x4a00);
            regs.set_bx(0x100);
            let mut host = DosResizeHost::default();
            assert_eq!(
                runtime
                    .dos
                    .interrupt(0x21, &mut regs, &mut runtime.memory.bus(), &mut host)
                    .unwrap(),
                dos_kernel::DosAction::Continue
            );
            assert!(!regs.carry());
            assert_eq!(host.drive_queries.get(), 1);
            assert_eq!(
                *host.stream_queries.borrow(),
                [
                    DosIoctlStream::Input,
                    DosIoctlStream::Output,
                    DosIoctlStream::Error
                ]
            );
        }
        let handle = runtime
            .win16
            .as_mut()
            .unwrap()
            .kernel_global_dos_alloc(
                if protected_overlap { 32 } else { 0x10000 },
                &mut runtime.dos,
                &mut runtime.memory,
            )
            .unwrap() as u16;
        assert_ne!(handle, 0);
        call(&mut runtime, 197, handle, 0x9876);
        call(&mut runtime, 197, handle, 0x9876);
        let state = runtime.win16.as_mut().unwrap();
        assert_eq!(state.dos_global_blocks[&handle].fix_count, 2);
        assert_eq!(
            state
                .kernel_global_dos_free(handle, &mut runtime.dos, &mut runtime.memory)
                .unwrap(),
            handle
        );
        call(&mut runtime, 198, handle, 1);
        assert_eq!(
            runtime.win16.as_ref().unwrap().dos_global_blocks[&handle].fix_count,
            1
        );
        runtime
            .win16
            .as_mut()
            .unwrap()
            .dos_global_blocks
            .get_mut(&handle)
            .unwrap()
            .fix_count = u16::MAX;
        call(&mut runtime, 197, handle, 0x9876);
        assert_eq!(
            runtime.win16.as_ref().unwrap().dos_global_blocks[&handle].fix_count,
            u16::MAX
        );
        call(&mut runtime, 198, handle, u16::MAX - 1);
        runtime
            .win16
            .as_mut()
            .unwrap()
            .dos_global_blocks
            .get_mut(&handle)
            .unwrap()
            .fix_count = 1;
        call(&mut runtime, 198, handle, 0);
        call(&mut runtime, 198, handle, 0);
        let state = runtime.win16.as_mut().unwrap();
        assert_eq!(state.dos_global_blocks[&handle].fix_count, 0);
        let block = &state.dos_global_blocks[&handle];
        let extent = block.extent;
        let base = extent.guest_base().unwrap();
        let size = block.size;
        let selector = state.global_selectors[&handle];
        // No hidden lease is responsible for a busy result here.
        assert!(
            runtime
                .dos
                .block_lease_is_last_pin(&mut runtime.memory, &block.lease)
                .unwrap()
        );
        if protected_overlap {
            assert!(base.0 < 0x10000);
            assert!(matches!(
                state.selectors.suspend_allocation_views(base, size),
                Err(Win16Error::SelectorBlockInterior)
            ));
            assert_eq!(
                state
                    .kernel_global_dos_free(handle, &mut runtime.dos, &mut runtime.memory)
                    .unwrap(),
                handle
            );
            let retained = &state.dos_global_blocks[&handle];
            assert_eq!(retained.fix_count, 0);
            assert!(!retained.mcb_released);
            assert!(retained.suspended_views.is_none());
            assert!(state.selectors.describe(selector).unwrap().present);
            assert!(
                runtime
                    .dos
                    .block_lease_is_last_pin(&mut runtime.memory, &retained.lease)
                    .unwrap()
            );
        } else {
            assert!(base.0 >= 0x10000);
            assert_eq!(
                state
                    .kernel_global_dos_free(handle, &mut runtime.dos, &mut runtime.memory)
                    .unwrap(),
                0
            );
            assert!(!state.dos_global_blocks.contains_key(&handle));
            assert!(!state.global_selectors.contains_key(&handle));
            assert!(state.selectors.describe(selector).is_err());
            assert_eq!(
                runtime
                    .dos
                    .owned_block_containing_range(&mut runtime.memory, base, size as usize)
                    .unwrap(),
                None
            );
        }
    }
}

#[test]
fn global_unfix_void_does_not_release_page_pins_or_let_global_unlock_consume_fixes() {
    let mut runtime = fixture();
    let handle = allocate(&mut runtime, GMEM_MOVEABLE | GMEM_DISCARDABLE);
    let identity = runtime.win16.as_ref().unwrap().global_handles[&handle];
    call(&mut runtime, 197, handle, 0x9876);
    let state = runtime.win16.as_mut().unwrap();
    assert_eq!(state.heap.page_lock(identity).unwrap(), 1);
    assert_eq!(state.global_unlock(handle).unwrap(), 1);
    assert_eq!(state.heap.info(identity).unwrap().lock_count, 1);
    call(&mut runtime, 198, handle, 0);
    let state = runtime.win16.as_mut().unwrap();
    assert_eq!(state.heap.info(identity).unwrap().lock_count, 0);
    assert_eq!(state.heap.info(identity).unwrap().page_lock_count, 1);
    assert_eq!(state.global_free(handle).unwrap(), handle);
    assert_eq!(state.heap.page_unlock(identity).unwrap(), 0);
    assert_eq!(state.global_free(handle).unwrap(), 0);
}

#[test]
fn global_size_accepts_the_live_primary_selector_and_current_ds() {
    let mut runtime = fixture();
    let movable = runtime
        .win16
        .as_mut()
        .unwrap()
        .global_alloc(GMEM_MOVEABLE, 65_553, &mut runtime.memory, &mut NoHost)
        .unwrap();
    let state = runtime.win16.as_mut().unwrap();
    assert_ne!(movable, 0);
    let pointer = state.global_lock(movable, &runtime.memory).unwrap();
    let primary = (pointer >> 16) as u16;
    assert_eq!(primary, movable + 1);
    let fixed = allocate(&mut runtime, 0);
    runtime.cpu.regs.ds = primary;
    for (input, expected) in [
        (movable, 65_553),
        (primary, 65_553),
        (u16::MAX, 65_553),
        (fixed, 32),
        (primary + 8, 0),
        (primary + 1, 0),
        (0, 0),
    ] {
        invoke_heap_gate(&mut runtime, 20, input);
        let size = u32::from(runtime.cpu.regs.ax()) | (u32::from(runtime.cpu.regs.dx()) << 16);
        assert_eq!(size, expected, "GlobalSize({input:#06x})");
    }
    let state = runtime.win16.as_mut().unwrap();
    assert_eq!(state.global_free(movable).unwrap(), 0);
    assert_eq!(state.global_size(primary).unwrap(), 0);
}

#[test]
fn global_flags_reads_the_same_live_lock_count_through_the_primary_selector() {
    let mut runtime = fixture();
    let handle = allocate(&mut runtime, GMEM_MOVEABLE | GMEM_DISCARDABLE);
    let state = runtime.win16.as_mut().unwrap();
    let primary = (state.global_lock(handle, &runtime.memory).unwrap() >> 16) as u16;
    runtime.cpu.regs.ds = primary;
    for spelling in [handle, primary, u16::MAX] {
        invoke_heap_gate(&mut runtime, 22, spelling);
        assert_eq!(runtime.cpu.regs.ax(), GMEM_DISCARDABLE | 1);
    }
    let state = runtime.win16.as_mut().unwrap();
    assert_eq!(state.global_unlock(handle).unwrap(), 0);
    assert_eq!(state.global_free(handle).unwrap(), 0);
    for spelling in [handle, primary, u16::MAX] {
        invoke_heap_gate(&mut runtime, 22, spelling);
        assert_eq!(runtime.cpu.regs.ax(), GMEM_INVALID_HANDLE);
    }
}

#[test]
fn local_init_global_size_round_trip_through_kernel_gates() {
    let mut runtime = fixture();
    let caller_ds = runtime.cpu.regs.ds;
    // VBRUN200 constructs a separate local heap in a zeroed movable segment.
    invoke_heap_words(&mut runtime, 15, &[0x810, 0, GMEM_MOVEABLE | GMEM_ZEROINIT]);
    let global = runtime.cpu.regs.ax();
    assert_ne!(global, 0);
    invoke_heap_gate(&mut runtime, 18, global);
    let segment = runtime.cpu.regs.dx();
    assert_eq!((segment, runtime.cpu.regs.ax()), (global + 1, 0));
    invoke_heap_gate(&mut runtime, 21, segment);
    assert_eq!(runtime.cpu.regs.ax(), global);
    invoke_heap_gate(&mut runtime, 20, global);
    let len = runtime.cpu.regs.ax();
    assert_eq!((runtime.cpu.regs.dx(), len), (0, 0x810));

    invoke_heap_words(&mut runtime, 4, &[len, 0x10, segment]);
    assert_eq!((runtime.cpu.regs.ax(), runtime.cpu.regs.cx()), (1, 1));
    assert_eq!(runtime.cpu.regs.ds, caller_ds);
    runtime.cpu.regs.ds = segment;
    invoke_heap_words(&mut runtime, 5, &[256, 0]);
    let local = runtime.cpu.regs.ax();
    assert!((0x10..=len - 256).contains(&local));
    // Going even one byte past GlobalSize must leave that live block intact.
    invoke_heap_words(&mut runtime, 4, &[len + 1, 0x10, 0]);
    assert_eq!((runtime.cpu.regs.ax(), runtime.cpu.regs.cx()), (0, 0));
    invoke_heap_gate(&mut runtime, 10, local);
    assert!(runtime.cpu.regs.ax() >= 256);
    invoke_heap_gate(&mut runtime, 7, local);
    assert_eq!(runtime.cpu.regs.ax(), 0);
    runtime.cpu.regs.ds = caller_ds;
    let state = runtime.win16.as_mut().unwrap();
    state.global_unlock(global).unwrap();
    assert_eq!(state.global_free(global).unwrap(), 0);
}

fn heap_spaces(runtime: &mut Runtime, module: u16) -> (u16, u16) {
    invoke_heap_gate(runtime, 138, module);
    (runtime.cpu.regs.dx(), runtime.cpu.regs.ax())
}

#[test]
fn get_heap_spaces_builtin_user_and_gdi_support_byte_and_kib_ratios() {
    let mut runtime = fixture();
    for name in [b"USER".as_slice(), b"GDI"] {
        let module = runtime
            .win16
            .as_ref()
            .unwrap()
            .modules
            .by_name(name)
            .unwrap();
        let (size, free) = heap_spaces(&mut runtime, module);
        assert!(size >= 1024 && free < size);
        // G_WINFO divides the full 32-bit product by the high return word.
        assert_eq!(100 * u32::from(free) / u32::from(size), 90);
        // Microsoft Q61803 converts both words to KiB before calling MulDiv.
        let kib = u32::from(size / 1024);
        assert_eq!((100 * u32::from(free / 1024) + kib / 2) / kib, 90);
        assert_eq!(heap_spaces(&mut runtime, module), (size, free));
    }
    let kernel = runtime
        .win16
        .as_ref()
        .unwrap()
        .modules
        .by_name(b"KERNEL")
        .unwrap();
    assert_eq!(heap_spaces(&mut runtime, kernel), (0, 0));
    assert_eq!(heap_spaces(&mut runtime, 0xfff8), (0, 0));
}

#[test]
fn get_heap_spaces_named_guest_module_reports_its_live_local_heap() {
    let mut runtime = fixture();
    let ds = runtime.cpu.regs.ds;
    let state = runtime.win16.as_mut().unwrap();
    let main = state.modules.main;
    state.modules.records.get_mut(&main).unwrap().name = b"USER".to_vec();
    assert_eq!(
        state
            .local_init(ds, ds, 0, 0x100, &mut runtime.memory)
            .unwrap(),
        1
    );
    let before = heap_spaces(&mut runtime, 0);
    assert!(before.0 <= 0x100 && before.1 > 0);
    assert_eq!(heap_spaces(&mut runtime, main), before);
    invoke_heap_words(&mut runtime, 5, &[32, 0]);
    let local = runtime.cpu.regs.ax();
    assert_ne!(local, 0);
    let after = heap_spaces(&mut runtime, main);
    assert_eq!(after.0, before.0);
    assert!(after.1 < before.1);
    assert_eq!(heap_spaces(&mut runtime, ds), after);
    invoke_heap_gate(&mut runtime, 7, local);
    assert_eq!(heap_spaces(&mut runtime, main), before);
}

fn local_segment(runtime: &mut Runtime, end: u16) -> (u16, u16) {
    invoke_heap_words(runtime, 15, &[0x810, 0, GMEM_MOVEABLE | GMEM_ZEROINIT]);
    let global = runtime.cpu.regs.ax();
    assert_ne!(global, 0);
    invoke_heap_gate(runtime, 18, global);
    let ds = runtime.cpu.regs.dx();
    invoke_heap_words(runtime, 4, &[end, 0x10, ds]);
    assert_eq!((runtime.cpu.regs.ax(), runtime.cpu.regs.cx()), (1, 1));
    assert_eq!(
        runtime.win16.as_ref().unwrap().global_size(global).unwrap(),
        0x810
    );
    (global, ds)
}

#[test]
fn local_segment_growth_vb2_preserves_handles_and_the_next_heap() {
    let mut runtime = fixture();
    let (first, ds) = local_segment(&mut runtime, 0x810);
    let (_, other) = local_segment(&mut runtime, 0x810);
    let state = runtime.win16.as_ref().unwrap();
    let primary = state.global_selectors[&first];
    let original = state.selectors.describe(primary).unwrap();
    let neighbour = state.local_segment(other, false, &runtime.memory).unwrap();
    assert_eq!(original.limit, 0x80f);
    runtime.cpu.regs.ds = ds;
    // Actual VBRUN200 allocation order. The last 49-byte allocation needs
    // 56 bytes with its header, where only 20 are left in the original heap.
    let mut handles = Vec::new();
    for i in 0..23 {
        let size = if i == 1 { 638 } else { 49 };
        invoke_heap_words(&mut runtime, 5, &[size, 0x42]);
        let handle = runtime.cpu.regs.ax();
        assert_ne!(handle, 0, "LocalAlloc #{i}");
        assert_eq!(runtime.cpu.regs.cx(), handle);
        assert!(!handles.contains(&handle));
        handles.push(handle);
        let state = runtime.win16.as_ref().unwrap();
        if i < 22 {
            assert_eq!(state.global_size(first).unwrap(), 0x810);
        }
    }
    for (index, handle) in handles.into_iter().enumerate() {
        invoke_heap_gate(&mut runtime, 10, handle);
        assert!(runtime.cpu.regs.ax() >= if index == 1 { 638 } else { 49 });
    }
    let state = runtime.win16.as_ref().unwrap();
    assert_eq!(state.global_selectors[&first], primary);
    let grown = state.selectors.describe(primary).unwrap();
    assert_eq!(grown.base, original.base);
    assert!(grown.limit > original.limit && grown.limit < 0x10000);
    assert_eq!(state.global_size(first).unwrap(), grown.limit + 1);
    assert_eq!(
        state.local_segment(other, false, &runtime.memory).unwrap(),
        neighbour
    );
}

#[test]
fn local_segment_growth_never_consumes_a_preexisting_neighbour_or_partial_tail() {
    for blocked in [false, true] {
        let mut runtime = fixture();
        let (handle, ds) = local_segment(&mut runtime, 0x80e);
        let other = allocate(&mut runtime, GMEM_ZEROINIT);
        if blocked {
            // The next block was already allocated before the full-tail init.
            invoke_heap_words(&mut runtime, 4, &[0x80f, 0x10, ds]);
            assert_eq!(runtime.cpu.regs.ax(), 1);
        }
        let state = runtime.win16.as_ref().unwrap();
        assert_eq!(
            state
                .heap
                .reserved_capacity(state.global_handles[&handle])
                .unwrap(),
            0x810
        );
        let snapshot = state.local_segment(other, false, &runtime.memory).unwrap();
        runtime.cpu.regs.ds = ds;
        invoke_heap_words(&mut runtime, 5, &[0x900, 0]);
        assert_eq!((runtime.cpu.regs.ax(), runtime.cpu.regs.cx()), (0, 0));
        let state = runtime.win16.as_ref().unwrap();
        assert_eq!(state.global_size(handle).unwrap(), 0x810);
        assert_eq!(
            state.local_segment(other, false, &runtime.memory).unwrap(),
            snapshot
        );
    }
}

#[test]
fn local_segment_growth_resolves_low_bits_of_local_init_and_caller_ds() {
    let mut runtime = fixture();
    let (handle, ds) = local_segment(&mut runtime, 0x80e);
    let primary = runtime.win16.as_ref().unwrap().global_selectors[&handle];
    // Differing low bits name the same slot, unlike a copied descriptor.
    invoke_heap_words(&mut runtime, 4, &[0x810, 0x10, ds | 3]);
    assert_eq!(runtime.cpu.regs.ax(), 1);
    runtime.cpu.regs.ds = ds | 1;
    invoke_heap_words(&mut runtime, 5, &[0x900, 0]);
    assert_ne!(runtime.cpu.regs.ax(), 0);
    let state = runtime.win16.as_ref().unwrap();
    assert_eq!(
        state
            .selectors
            .reference(Selector(runtime.cpu.regs.ds))
            .unwrap(),
        primary
    );
    let limit = state.selectors.describe(primary).unwrap().limit;
    assert!(limit >= 0x900);
    assert_eq!(state.global_size(handle).unwrap(), limit + 1);
}

#[test]
fn local_segment_growth_requires_an_extensible_calling_ds() {
    let mut runtime = fixture();
    let (handle, ds) = local_segment(&mut runtime, 0x80f);
    let state = runtime.win16.as_mut().unwrap();
    let alias = state
        .alloc_selector(ds, &mut runtime.dos, &mut runtime.memory)
        .unwrap();
    assert_ne!(alias, 0);
    let copy = state.selectors.reference(Selector(alias)).unwrap();
    runtime.cpu.regs.ds = alias;
    invoke_heap_words(&mut runtime, 5, &[0x900, 0]);
    assert_eq!(runtime.cpu.regs.ax(), 0);
    assert_eq!(
        runtime.win16.as_ref().unwrap().global_size(handle).unwrap(),
        0x810
    );
    runtime.cpu.regs.ds = ds;
    invoke_heap_words(&mut runtime, 5, &[0x900, 0]);
    assert_ne!(runtime.cpu.regs.ax(), 0);
    let state = runtime.win16.as_ref().unwrap();
    assert_eq!(state.selectors.describe(copy).unwrap().limit, 0x80f);
    assert!(state.global_size(handle).unwrap() > 0x900);
    let fixed = runtime.cpu.regs.ax();
    let snapshot = state.local_segment(ds, false, &runtime.memory).unwrap();
    runtime.cpu.regs.ds = alias;
    invoke_heap_gate(&mut runtime, 10, fixed);
    assert_eq!(runtime.cpu.regs.ax(), 0);
    assert_eq!(
        runtime
            .win16
            .as_mut()
            .unwrap()
            .kernel_global_page_lock(ds)
            .unwrap(),
        1
    );
    invoke_heap_words(&mut runtime, 5, &[8, 0]);
    assert_eq!(runtime.cpu.regs.ax(), 0);
    invoke_heap_words(&mut runtime, 121, &[0, 0]);
    assert_eq!(runtime.cpu.regs.ax(), 0);
    assert_eq!(
        runtime
            .win16
            .as_mut()
            .unwrap()
            .kernel_global_page_unlock(ds)
            .unwrap(),
        0
    );
    assert_eq!(
        runtime
            .win16
            .as_ref()
            .unwrap()
            .local_segment(ds, false, &runtime.memory)
            .unwrap(),
        snapshot
    );
    runtime.cpu.regs.ds = ds;
    invoke_heap_gate(&mut runtime, 10, fixed);
    assert!(runtime.cpu.regs.ax() >= 0x900);
}

fn restore_frame(runtime: &mut Runtime, frame: u64, registers: guest_core::Registers) {
    use x86_cpu::{
        CallEffectPolicy, CallResumeBoundary, LegacyRegisterTransfer, LegacyStackPointerTarget,
    };
    let target = LegacyRegisterTransfer {
        registers,
        stack_pointer: LegacyStackPointerTarget::RegisterValue,
    };
    let state = runtime.win16.as_mut().unwrap();
    state
        .restore_legacy_cpu_call_frame(
            frame,
            &mut runtime.cpu,
            &runtime.memory,
            CallEffectPolicy::PreserveX87,
            CallResumeBoundary::NoGuestExecution,
            target,
        )
        .unwrap();
    state
        .release_legacy_cpu_frame(frame, &mut runtime.dos, &mut runtime.memory)
        .unwrap();
}

#[test]
fn local_segment_growth_reinit_after_neighbour_release_preserves_a_saved_frame() {
    use super::super::local_heap::LocalOperation;
    let mut runtime = fixture();
    let (handle, ds) = local_segment(&mut runtime, 0x80e);
    let gap = runtime
        .win16
        .as_mut()
        .unwrap()
        .global_alloc(GMEM_ZEROINIT, 0x200, &mut runtime.memory, &mut NoHost)
        .unwrap();
    let neighbour = allocate(&mut runtime, GMEM_ZEROINIT);
    let state = runtime.win16.as_mut().unwrap();
    assert_eq!(state.global_free(gap).unwrap(), 0);
    invoke_heap_words(&mut runtime, 4, &[0x810, 0x10, ds]);
    runtime.cpu.regs.ds = ds;
    let caller = runtime.cpu.regs.clone();
    let state = runtime.win16.as_mut().unwrap();
    let frame = state
        .capture_legacy_cpu_call_frame(&runtime.cpu, &mut runtime.dos, &mut runtime.memory)
        .unwrap();
    // Exercise heap notifications without dispatching gates on the parked
    // CPU. NoGuestExecution requires its entire register file to be intact.
    let alloc = |size| LocalOperation::Alloc { flags: 0, size };
    let fixed = state
        .local_operation(ds, alloc(0x900), &mut runtime.memory)
        .unwrap() as u16;
    assert_ne!(fixed, 0);
    assert_eq!(state.global_size(handle).unwrap(), 0xa10);
    assert_eq!(
        state
            .local_operation(
                ds,
                LocalOperation::Free { handle: fixed },
                &mut runtime.memory
            )
            .unwrap(),
        0
    );
    assert_eq!(state.global_free(neighbour).unwrap(), 0);
    assert_eq!(
        state
            .local_init(ds, ds, 0x10, 0xa10, &mut runtime.memory)
            .unwrap(),
        1
    );
    assert_ne!(
        state
            .local_operation(ds, alloc(0xb00), &mut runtime.memory)
            .unwrap(),
        0
    );
    assert!(state.global_size(handle).unwrap() > 0xb00);
    restore_frame(&mut runtime, frame, caller);
    assert_eq!(runtime.cpu.regs.ds, ds);
}

#[test]
fn local_segment_growth_shrink_regrow_and_failed_oversize_preserve_fixed_bytes() {
    let mut runtime = fixture();
    let (handle, ds) = local_segment(&mut runtime, 0x810);
    runtime.cpu.regs.ds = ds;
    invoke_heap_words(&mut runtime, 5, &[32, 0]);
    let offset = runtime.cpu.regs.ax();
    assert_ne!(offset, 0);
    let state = runtime.win16.as_ref().unwrap();
    let ptr = state
        .selectors
        .pointer_from_raw(Selector(ds), offset)
        .unwrap();
    state
        .selectors
        .write(&mut runtime.memory, ptr, &[0xab; 32])
        .unwrap();
    invoke_heap_words(&mut runtime, 5, &[0x900, 0]);
    let temporary = runtime.cpu.regs.ax();
    assert_ne!(temporary, 0);
    let expanded = runtime.win16.as_ref().unwrap().global_size(handle).unwrap();
    assert!(expanded > 0x900);
    invoke_heap_gate(&mut runtime, 7, temporary);
    assert_eq!(runtime.cpu.regs.ax(), 0);
    invoke_heap_words(&mut runtime, 121, &[0, 0]);
    let before = runtime.win16.as_ref().unwrap().global_size(handle).unwrap();
    assert!(before >= 0x810 && before < expanded);
    invoke_heap_words(&mut runtime, 5, &[0xffff, 0]);
    assert_eq!(runtime.cpu.regs.ax(), 0);
    assert_eq!(
        runtime.win16.as_ref().unwrap().global_size(handle).unwrap(),
        before
    );
    invoke_heap_words(&mut runtime, 5, &[0x900, 0]);
    assert_ne!(runtime.cpu.regs.ax(), 0);
    let state = runtime.win16.as_ref().unwrap();
    assert!(state.global_size(handle).unwrap() > 0x900);
    let mut bytes = [0; 32];
    state
        .selectors
        .read(&runtime.memory, ptr, &mut bytes)
        .unwrap();
    assert_eq!(bytes, [0xab; 32]);
}

#[test]
fn callback_code_alias_has_its_own_lease_without_mutating_the_suspended_source() {
    let mut runtime = fixture();
    let global = allocate(&mut runtime, GMEM_ZEROINIT);
    let state = runtime.win16.as_mut().unwrap();
    let identity = state.global_handles[&global];
    let source = state.global_selectors[&global];
    assert_eq!(
        state
            .presto_chango_selector(global, global, &mut runtime.dos, &mut runtime.memory)
            .unwrap(),
        global
    );
    let before = state.selectors.describe(source).unwrap();
    assert!(before.rights.executable());
    runtime.cpu.regs.cs = global;
    runtime.cpu.regs.set_ip(0);
    let caller = runtime.cpu.regs.clone();
    let frame = state
        .capture_legacy_cpu_call_frame(&runtime.cpu, &mut runtime.dos, &mut runtime.memory)
        .unwrap();
    assert!(state.legacy_cpu_frame_owns_selector(source));
    let pins = state.heap.selector_alias_count(identity).unwrap();
    let alias = state
        .alloc_cs_to_ds_alias(global, &mut runtime.dos, &mut runtime.memory)
        .unwrap();
    assert_ne!(alias, 0);
    assert_ne!(alias, global);
    let view = state.selectors.reference(Selector(alias)).unwrap();
    let info = state.selectors.describe(view).unwrap();
    assert_eq!((info.base, info.limit), (before.base, before.limit));
    assert!(info.rights.writable() && !info.rights.executable());
    assert_eq!(state.heap.selector_alias_count(identity).unwrap(), pins + 1);
    assert_eq!(
        state
            .presto_chango_selector(global, global, &mut runtime.dos, &mut runtime.memory)
            .unwrap(),
        0
    );
    assert_eq!(
        state
            .free_selector(global, &mut runtime.dos, &mut runtime.memory)
            .unwrap(),
        global
    );
    assert_eq!(state.global_free(global).unwrap(), global);
    assert_eq!(
        state
            .free_selector(alias, &mut runtime.dos, &mut runtime.memory)
            .unwrap(),
        0
    );
    assert_eq!(state.heap.selector_alias_count(identity).unwrap(), pins);
    assert_eq!(state.selectors.describe(source).unwrap(), before);
    restore_frame(&mut runtime, frame, caller);
    assert_eq!(runtime.cpu.regs.cs, global);
    assert_eq!(
        runtime
            .win16
            .as_ref()
            .unwrap()
            .heap
            .selector_alias_count(identity)
            .unwrap(),
        0
    );
}

#[test]
fn callback_code_alias_still_rejects_suspended_data_and_private_gates() {
    let mut runtime = fixture();
    let state = runtime.win16.as_mut().unwrap();
    let frame = state
        .capture_legacy_cpu_call_frame(&runtime.cpu, &mut runtime.dos, &mut runtime.memory)
        .unwrap();
    for raw in [runtime.cpu.regs.ds, state.gate_selector.0] {
        assert_eq!(
            state
                .alloc_cs_to_ds_alias(raw, &mut runtime.dos, &mut runtime.memory)
                .unwrap(),
            0
        );
    }
    state
        .release_legacy_cpu_frame(frame, &mut runtime.dos, &mut runtime.memory)
        .unwrap();
}
