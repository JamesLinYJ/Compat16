//! GlobalFix/GlobalUnfix void service returns preserve independent heap effects.
use super::*;
use super::super::{ImportBinding, test_support::{NoHost, tiny_ne_executable}};
use crate::Runtime;
use win16_abi::{ExportLookupTarget, lookup_export};
use dos_kernel::{DosDirectoryEntry, DosFileAccess, DosFileSharing, DosHost, DosHostError,
    DosHostFile, DosHostSearch, DosIoctlObjectInfo, DosIoctlStream, DosSeekOrigin};

// Only the real INT21 resize's read-only system-table queries are allowed.
// Keep NoHost strict for every Win16 call and all other fixture operations.
#[derive(Default)]
struct DosResizeHost {
    drive_queries: std::cell::Cell<usize>,
    stream_queries: std::cell::RefCell<Vec<DosIoctlStream>>,
}

impl DosHost for DosResizeHost {
    fn read_stdin(&mut self, _output: &mut [u8]) -> Result<usize, DosHostError> { panic!("unexpected host call") }
    fn try_read_stdin(&mut self) -> Result<Option<u8>, DosHostError> { panic!("unexpected host call") }
    fn write_stdout(&mut self, _input: &[u8]) -> Result<usize, DosHostError> { panic!("unexpected host call") }
    fn write_stderr(&mut self, _input: &[u8]) -> Result<usize, DosHostError> { panic!("unexpected host call") }
    fn flush_stdin(&mut self) -> Result<(), DosHostError> { panic!("unexpected host call") }
    fn file_create(&mut self, _path: &[u8], _attributes: u8) -> Result<DosHostFile, DosHostError> { panic!("unexpected host call") }
    fn file_open(&mut self, _path: &[u8], _access: DosFileAccess) -> Result<DosHostFile, DosHostError> { panic!("unexpected host call") }
    fn file_open_with_sharing(&mut self, _path: &[u8], _access: DosFileAccess, _sharing: DosFileSharing) -> Result<DosHostFile, DosHostError> { panic!("unexpected host call") }
    fn file_duplicate(&mut self, _file: DosHostFile) -> Result<DosHostFile, DosHostError> { panic!("unexpected host call") }
    fn file_close(&mut self, _file: DosHostFile) -> Result<(), DosHostError> { panic!("unexpected host call") }
    fn file_read(&mut self, _file: DosHostFile, _output: &mut [u8]) -> Result<usize, DosHostError> { panic!("unexpected host call") }
    fn file_write(&mut self, _file: DosHostFile, _input: &[u8]) -> Result<usize, DosHostError> { panic!("unexpected host call") }
    fn file_seek(&mut self, _file: DosHostFile, _offset: i32, _origin: DosSeekOrigin) -> Result<u32, DosHostError> { panic!("unexpected host call") }
    fn file_set_len(&mut self, _file: DosHostFile, _length: u32) -> Result<(), DosHostError> { panic!("unexpected host call") }
    fn file_delete(&mut self, _path: &[u8]) -> Result<(), DosHostError> { panic!("unexpected host call") }
    fn directory_create(&mut self, _path: &[u8]) -> Result<(), DosHostError> { panic!("unexpected host call") }
    fn directory_remove(&mut self, _path: &[u8]) -> Result<(), DosHostError> { panic!("unexpected host call") }
    fn directory_set_current(&mut self, _path: &[u8]) -> Result<(), DosHostError> { panic!("unexpected host call") }
    fn directory_get_current(&mut self, _drive: u8, _output: &mut [u8]) -> Result<usize, DosHostError> { panic!("unexpected host call") }
    fn file_rename(&mut self, _old_path: &[u8], _new_path: &[u8]) -> Result<(), DosHostError> { panic!("unexpected host call") }
    fn file_get_attributes(&mut self, _path: &[u8]) -> Result<u8, DosHostError> { panic!("unexpected host call") }
    fn file_set_attributes(&mut self, _path: &[u8], _attributes: u8) -> Result<(), DosHostError> { panic!("unexpected host call") }
    fn directory_search_open(&mut self, _directory: &[u8]) -> Result<DosHostSearch, DosHostError> { panic!("unexpected host call") }
    fn directory_search_next(&mut self, _search: DosHostSearch) -> Result<Option<DosDirectoryEntry>, DosHostError> { panic!("unexpected host call") }
    fn directory_search_close(&mut self, _search: DosHostSearch) -> Result<(), DosHostError> { panic!("unexpected host call") }
    fn guest_code_page(&self) -> text_codec::CodePage { panic!("unexpected host call") }
    fn current_drive(&self) -> u8 { panic!("unexpected host call") }
    fn select_drive(&mut self, _drive: u8) -> Result<(), DosHostError> { panic!("unexpected host call") }
    fn logical_drive_count(&self) -> u8 {
        self.drive_queries.set(self.drive_queries.get() + 1);
        3
    }
    fn standard_ioctl_info(&self, stream: DosIoctlStream) -> Result<DosIoctlObjectInfo, DosHostError> {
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
    assert_eq!((runtime.cpu.regs.ax(), runtime.cpu.regs.dx()), (0xa55a, 0x5aa5));
    assert_eq!(runtime.cpu.regs.cx(), expected_cx);
}

fn invoke_heap_gate(runtime: &mut Runtime, ordinal: u16, handle: u16) {
    invoke_heap_words(runtime, ordinal, &[handle]);
}

fn invoke_heap_words(runtime: &mut Runtime, ordinal: u16, stack_words: &[u16]) {
    // Reuse the fixture's bounded stack frame for every service call.
    runtime.cpu.regs.set_sp(0x80);
    let return_to = (runtime.cpu.regs.cs, runtime.cpu.regs.ip(), 0x84 + 2 * stack_words.len() as u16);
    let state = runtime.win16.as_mut().unwrap();
    let mut bytes = Vec::from(return_to.1.to_le_bytes());
    bytes.extend_from_slice(&return_to.0.to_le_bytes());
    for word in stack_words {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes.extend_from_slice(&[0x12, 0x34]);
    let pointer = state.selectors.pointer_from_raw(Selector(runtime.cpu.regs.ss), 0x80).unwrap();
    state.selectors.write(&mut runtime.memory, pointer, &bytes).unwrap();
    let slot = state.bindings.len();
    state.bindings.push(ImportBinding::Supported(lookup_export(b"KERNEL", ExportLookupTarget::Ordinal(ordinal)).unwrap()));
    runtime.cpu.regs.cs = state.gate_selector.0;
    runtime.cpu.regs.set_ip((slot * 2) as u16);
    runtime.cpu.regs.set_ax(0xa55a); runtime.cpu.regs.set_dx(0x5aa5); runtime.cpu.regs.set_cx(0x9876);
    state.dispatch(&mut runtime.cpu, &mut runtime.memory, &mut runtime.dos, &mut NoHost, 0).unwrap();
    assert_eq!((runtime.cpu.regs.cs, runtime.cpu.regs.ip(), runtime.cpu.regs.sp()), return_to);
    let mut after = vec![0; bytes.len()]; state.selectors.read(&runtime.memory, pointer, &mut after).unwrap();
    assert_eq!(after, bytes);
}

fn allocate(runtime: &mut Runtime, flags: u16) -> u16 {
    let handle = runtime.win16.as_mut().unwrap().global_alloc(flags, 32, &mut runtime.memory, &mut NoHost).unwrap();
    assert_ne!(handle, 0);
    handle
}
fn locks(runtime: &Runtime, handle: u16) -> u16 {
    let state = runtime.win16.as_ref().unwrap();
    state.heap.info(state.global_handles[&handle]).unwrap().lock_count
}

#[test]
fn global_fix_unfix_void_preserve_counts_cx_and_independent_global_lock() {
    for flags in [0, GMEM_MOVEABLE, GMEM_MOVEABLE | GMEM_DISCARDABLE] {
        let mut runtime = fixture();
        let allocations = runtime.win16.as_ref().unwrap().heap.allocation_count();
        let handle = allocate(&mut runtime, flags);
        let discardable = flags & GMEM_DISCARDABLE != 0;
        let global_count = u16::from(discardable);
        assert_ne!(runtime.win16.as_mut().unwrap().global_lock(handle, &runtime.memory).unwrap(), 0);
        assert_eq!(locks(&runtime, handle), global_count);
        call(&mut runtime, 197, handle, 0x9876);
        call(&mut runtime, 197, handle, 0x9876);
        assert_eq!(locks(&runtime, handle), global_count + 2);
        assert_eq!(runtime.win16.as_mut().unwrap().global_free(handle).unwrap(), handle);
        call(&mut runtime, 198, handle, global_count + 1);
        assert_eq!(locks(&runtime, handle), global_count + 1);
        call(&mut runtime, 198, handle, global_count);
        assert_eq!(locks(&runtime, handle), global_count);
        // Underflow never consumes a remaining GlobalLock reference.
        call(&mut runtime, 198, handle, 0);
        assert_eq!(locks(&runtime, handle), global_count);
        if discardable { assert_eq!(runtime.win16.as_mut().unwrap().global_free(handle).unwrap(), handle); }
        // Fixed memory is not movable, so GlobalUnlock returns nonzero and
        // does not change the lock count. Movable objects here are fully unlocked.
        let expected_unlock = u16::from(flags & GMEM_MOVEABLE == 0);
        assert_eq!(runtime.win16.as_mut().unwrap().global_unlock(handle).unwrap(), expected_unlock);
        assert_eq!(runtime.win16.as_mut().unwrap().global_free(handle).unwrap(), 0);
        assert_eq!(runtime.win16.as_ref().unwrap().heap.allocation_count(), allocations);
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
    assert_eq!(runtime.win16.as_ref().unwrap().heap.allocation_count(), allocations);
    let handle = allocate(&mut runtime, GMEM_MOVEABLE | GMEM_DISCARDABLE);
    let state = runtime.win16.as_mut().unwrap();
    let identity = state.global_handles[&handle];
    state.global_lock(handle, &runtime.memory).unwrap();
    for _ in 1..u16::MAX { state.heap.fix(identity).unwrap(); }
    assert_eq!(locks(&runtime, handle), u16::MAX);
    call(&mut runtime, 197, handle, 0x9876);
    assert_eq!(locks(&runtime, handle), u16::MAX);
    call(&mut runtime, 198, handle, u16::MAX - 1);
    assert_eq!(locks(&runtime, handle), u16::MAX - 1);
    let state = runtime.win16.as_mut().unwrap();
    for _ in 0..u16::MAX - 2 { state.heap.unfix(identity).unwrap(); }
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
            let mut regs = guest_core::Registers { es: runtime.dos.psp_segment(), ..Default::default() };
            regs.set_ax(0x4a00);
            regs.set_bx(0x100);
            let mut host = DosResizeHost::default();
            assert_eq!(runtime.dos.interrupt(0x21, &mut regs, &mut runtime.memory.bus(), &mut host).unwrap(),
                dos_kernel::DosAction::Continue);
            assert!(!regs.carry());
            assert_eq!(host.drive_queries.get(), 1);
            assert_eq!(*host.stream_queries.borrow(),
                [DosIoctlStream::Input, DosIoctlStream::Output, DosIoctlStream::Error]);
        }
        let handle = runtime.win16.as_mut().unwrap()
            .kernel_global_dos_alloc(if protected_overlap { 32 } else { 0x10000 },
                &mut runtime.dos, &mut runtime.memory).unwrap() as u16;
        assert_ne!(handle, 0);
        call(&mut runtime, 197, handle, 0x9876);
        call(&mut runtime, 197, handle, 0x9876);
        let state = runtime.win16.as_mut().unwrap();
        assert_eq!(state.dos_global_blocks[&handle].fix_count, 2);
        assert_eq!(state.kernel_global_dos_free(handle, &mut runtime.dos, &mut runtime.memory).unwrap(), handle);
        call(&mut runtime, 198, handle, 1);
        assert_eq!(runtime.win16.as_ref().unwrap().dos_global_blocks[&handle].fix_count, 1);
        runtime.win16.as_mut().unwrap().dos_global_blocks.get_mut(&handle).unwrap().fix_count = u16::MAX;
        call(&mut runtime, 197, handle, 0x9876);
        assert_eq!(runtime.win16.as_ref().unwrap().dos_global_blocks[&handle].fix_count, u16::MAX);
        call(&mut runtime, 198, handle, u16::MAX - 1);
        runtime.win16.as_mut().unwrap().dos_global_blocks.get_mut(&handle).unwrap().fix_count = 1;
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
        assert!(runtime.dos.block_lease_is_last_pin(&mut runtime.memory, &block.lease).unwrap());
        if protected_overlap {
            assert!(base.0 < 0x10000);
            assert!(matches!(state.selectors.suspend_allocation_views(base, size),
                Err(Win16Error::SelectorBlockInterior)));
            assert_eq!(state.kernel_global_dos_free(handle, &mut runtime.dos, &mut runtime.memory).unwrap(), handle);
            let retained = &state.dos_global_blocks[&handle];
            assert_eq!(retained.fix_count, 0);
            assert!(!retained.mcb_released);
            assert!(retained.suspended_views.is_none());
            assert!(state.selectors.describe(selector).unwrap().present);
            assert!(runtime.dos.block_lease_is_last_pin(&mut runtime.memory, &retained.lease).unwrap());
        } else {
            assert!(base.0 >= 0x10000);
            assert_eq!(state.kernel_global_dos_free(handle, &mut runtime.dos, &mut runtime.memory).unwrap(), 0);
            assert!(!state.dos_global_blocks.contains_key(&handle));
            assert!(!state.global_selectors.contains_key(&handle));
            assert!(state.selectors.describe(selector).is_err());
            assert_eq!(runtime.dos.owned_block_containing_range(&mut runtime.memory, base, size as usize).unwrap(), None);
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
    let movable = runtime.win16.as_mut().unwrap().global_alloc(
        GMEM_MOVEABLE, 65_553, &mut runtime.memory, &mut NoHost,
    ).unwrap();
    let state = runtime.win16.as_mut().unwrap();
    assert_ne!(movable, 0);
    let pointer = state.global_lock(movable, &runtime.memory).unwrap();
    let primary = (pointer >> 16) as u16;
    assert_eq!(primary, movable + 1);
    let fixed = allocate(&mut runtime, 0);
    runtime.cpu.regs.ds = primary;
    for (input, expected) in [
        (movable, 65_553), (primary, 65_553), (u16::MAX, 65_553),
        (fixed, 32), (primary + 8, 0), (primary + 1, 0), (0, 0),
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
        let module = runtime.win16.as_ref().unwrap().modules.by_name(name).unwrap();
        let (size, free) = heap_spaces(&mut runtime, module);
        assert!(size >= 1024 && free < size);
        // G_WINFO divides the full 32-bit product by the high return word.
        assert_eq!(100 * u32::from(free) / u32::from(size), 90);
        // Microsoft Q61803 converts both words to KiB before calling MulDiv.
        let kib = u32::from(size / 1024);
        assert_eq!((100 * u32::from(free / 1024) + kib / 2) / kib, 90);
        assert_eq!(heap_spaces(&mut runtime, module), (size, free));
    }
    let kernel = runtime.win16.as_ref().unwrap().modules.by_name(b"KERNEL").unwrap();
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
    assert_eq!(state.local_init(ds, ds, 0, 0x100, &mut runtime.memory).unwrap(), 1);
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
