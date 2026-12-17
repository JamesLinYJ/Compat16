use crate::{
    Access, AccessRights, AllocationFlags, GlobalHeap, SegmentedPointer, SelectorTable,
    TaskRegistry, TaskState, Win16Error,
};
use guest_core::{GuestMemory, MemoryError, OwnerId, PhysAddr, Selector};

#[test]
fn win16_error_display_keeps_range_and_access_details() {
    let error = Win16Error::LimitViolation {
        offset: 0x12,
        length: 4,
        limit: 0x13,
    };
    let display = error.to_string();
    assert!(display.contains("0x00000012"));
    assert!(display.contains("4 bytes"));
    assert!(display.contains("0x00000013"));
    assert!(!display.contains("LimitViolation"));

    assert_eq!(
        Win16Error::AccessDenied {
            access: Access::Execute
        }
        .to_string(),
        "Win16 selector does not permit execute access"
    );
}

#[test]
fn win16_error_display_and_source_keep_memory_causes() {
    use std::error::Error;

    let error = Win16Error::ReallocRollbackFailed {
        write: MemoryError::ReadOnly {
            address: 0x1000,
            length: 2,
        },
        rollback: MemoryError::OutOfBounds {
            address: 0x2000,
            length: 2,
        },
    };
    let display = error.to_string();
    assert!(display.contains("0x00001000"));
    assert!(display.contains("0x00002000"));
    assert!(error.source().is_some());
}

#[derive(Clone, Debug)]
struct TestMemory {
    bytes: Vec<u8>,
    readonly: Option<(u32, u32)>,
    fail_next_write: bool,
}

impl TestMemory {
    fn new(size: usize) -> Self {
        Self {
            bytes: vec![0; size],
            readonly: None,
            fail_next_write: false,
        }
    }

    fn range(
        &self,
        address: PhysAddr,
        length: usize,
    ) -> Result<std::ops::Range<usize>, MemoryError> {
        let start = usize::try_from(address.0).map_err(|_| MemoryError::AddressOverflow)?;
        let end = start
            .checked_add(length)
            .ok_or(MemoryError::AddressOverflow)?;
        if end > self.bytes.len() {
            return Err(MemoryError::OutOfBounds {
                address: address.0,
                length,
            });
        }
        Ok(start..end)
    }
}

impl GuestMemory for TestMemory {
    fn len(&self) -> u32 {
        self.bytes.len() as u32
    }

    fn validate_write(&self, address: PhysAddr, length: usize) -> Result<(), MemoryError> {
        self.range(address, length)?;
        let start = u64::from(address.0);
        let end = start
            .checked_add(u64::try_from(length).map_err(|_| MemoryError::AddressOverflow)?)
            .ok_or(MemoryError::AddressOverflow)?;
        if let Some((readonly_start, readonly_end)) = self.readonly
            && start < u64::from(readonly_end)
            && u64::from(readonly_start) < end
        {
            return Err(MemoryError::ReadOnly {
                address: address.0,
                length,
            });
        }
        Ok(())
    }

    fn read(&self, address: PhysAddr, output: &mut [u8]) -> Result<(), MemoryError> {
        let range = self.range(address, output.len())?;
        output.copy_from_slice(&self.bytes[range]);
        Ok(())
    }

    fn write(&mut self, address: PhysAddr, input: &[u8]) -> Result<(), MemoryError> {
        self.validate_write(address, input.len())?;
        if self.fail_next_write {
            self.fail_next_write = false;
            return Err(MemoryError::AllocationFailed);
        }
        let range = self.range(address, input.len())?;
        self.bytes[range].copy_from_slice(input);
        Ok(())
    }
}

#[test]
fn selector_access_and_segment_limit_are_enforced() {
    let mut memory = TestMemory::new(0x1000);
    memory.write(PhysAddr(0x100), &[0x12, 0x34, 0x56]).unwrap();
    let mut selectors = SelectorTable::new().unwrap();
    let read_only = selectors
        .alloc_block(PhysAddr(0x100), 3, AccessRights::read_only(), &memory)
        .unwrap();

    let mut byte = [0];
    selectors
        .read(&memory, SegmentedPointer::new(read_only, 2), &mut byte)
        .unwrap();
    assert_eq!(byte, [0x56]);
    assert_eq!(
        selectors.read(&memory, SegmentedPointer::new(read_only, 2), &mut [0; 2]),
        Err(Win16Error::LimitViolation {
            offset: 2,
            length: 2,
            limit: 2
        }),
    );
    assert_eq!(
        selectors.write(&mut memory, SegmentedPointer::new(read_only, 0), &[0xff]),
        Err(Win16Error::AccessDenied {
            access: Access::Write
        }),
    );
    assert_eq!(
        selectors.translate(
            SegmentedPointer::new(read_only, 0),
            Access::Execute,
            1,
            &memory
        ),
        Err(Win16Error::AccessDenied {
            access: Access::Execute
        }),
    );
}

#[test]
fn freed_selector_reference_does_not_revive_when_slot_is_reused() {
    let memory = TestMemory::new(0x1000);
    let mut selectors = SelectorTable::with_capacity(3).unwrap();
    let old = selectors
        .alloc_block(PhysAddr(0x100), 8, AccessRights::read_write(), &memory)
        .unwrap();
    selectors.free_block(old).unwrap();
    let replacement = selectors
        .alloc_block(PhysAddr(0x200), 8, AccessRights::read_write(), &memory)
        .unwrap();
    assert_eq!(old.raw(), replacement.raw());
    assert_ne!(old.generation(), replacement.generation());
    assert_eq!(
        selectors.read(&memory, SegmentedPointer::new(old, 0), &mut [0]),
        Err(Win16Error::StaleSelector),
    );
}

#[test]
fn segmented_pointer_addition_advances_to_the_next_descriptor() {
    let mut memory = TestMemory::new(0x30_000);
    let mut selectors = SelectorTable::new().unwrap();
    let start = selectors
        .alloc_block(
            PhysAddr(0x1000),
            0x1_0004,
            AccessRights::read_write(),
            &memory,
        )
        .unwrap();
    let pointer = selectors
        .add_bytes(SegmentedPointer::new(start, 0xfffe), 4)
        .unwrap();
    assert_eq!(pointer.selector().raw(), Selector(start.raw().0 + 8));
    assert_eq!(pointer.offset(), 2);
    assert_eq!(
        selectors.pointer_from_far(pointer.far_value()).unwrap(),
        pointer
    );
    selectors.write(&mut memory, pointer, &[0xa5]).unwrap();
    assert_eq!(memory.bytes[0x1000 + 0x1_0002], 0xa5);
}

#[test]
fn movable_global_blocks_copy_on_realloc_and_owner_cleanup_invalidates_pointers() {
    let mut memory = TestMemory::new(0x10_000);
    let mut selectors = SelectorTable::new().unwrap();
    let mut heap = GlobalHeap::new(PhysAddr(0x100), 0x800).unwrap();
    let owner_a = OwnerId(11);
    let owner_b = OwnerId(22);
    let movable = heap
        .alloc(
            &mut memory,
            owner_a,
            32,
            AllocationFlags::movable().with_zero_init(),
        )
        .unwrap();
    let other = heap
        .alloc(&mut memory, owner_b, 32, AllocationFlags::fixed())
        .unwrap();
    let original_base = heap.info(movable).unwrap().base;

    let pointer = heap.lock(movable, &mut selectors, &memory).unwrap();
    selectors
        .write(&mut memory, pointer, &[0x4d, 0x5a])
        .unwrap();
    assert_eq!(heap.unlock(movable, &mut selectors).unwrap(), 0);
    assert_eq!(
        selectors.read(&memory, pointer, &mut [0]),
        Err(Win16Error::StaleSelector)
    );

    heap.realloc(movable, 48, false, &mut memory, &mut selectors)
        .unwrap();
    let moved_info = heap.info(movable).unwrap();
    assert!(moved_info.base.0 > original_base.0);
    assert_eq!(moved_info.size, 48);
    let moved_pointer = heap.lock(movable, &mut selectors, &memory).unwrap();
    let mut marker = [0; 2];
    selectors.read(&memory, moved_pointer, &mut marker).unwrap();
    assert_eq!(marker, [0x4d, 0x5a]);
    assert_eq!(heap.free(movable, &mut selectors), Err(Win16Error::Locked));

    assert_eq!(heap.free_owner(owner_a, &mut selectors).unwrap(), 1);
    assert_eq!(heap.info(movable), Err(Win16Error::InvalidHandle));
    assert_eq!(
        selectors.read(&memory, moved_pointer, &mut [0]),
        Err(Win16Error::StaleSelector)
    );
    assert_eq!(heap.info(other).unwrap().owner, owner_b);
    assert_eq!(heap.free_owner(owner_b, &mut selectors).unwrap(), 1);
}

#[test]
fn fixed_global_blocks_cannot_move_and_free_retires_their_selector() {
    let mut memory = TestMemory::new(0x1000);
    let mut selectors = SelectorTable::new().unwrap();
    let mut heap = GlobalHeap::new(PhysAddr(0x100), 0x80).unwrap();
    let owner = OwnerId(4);
    let fixed = heap
        .alloc(&mut memory, owner, 16, AllocationFlags::fixed())
        .unwrap();
    let adjacent = heap
        .alloc(&mut memory, owner, 16, AllocationFlags::fixed())
        .unwrap();
    let pointer = heap.lock(fixed, &mut selectors, &memory).unwrap();
    assert_eq!(heap.unlock(fixed, &mut selectors).unwrap(), 0);
    assert_eq!(
        heap.realloc(fixed, 32, false, &mut memory, &mut selectors),
        Err(Win16Error::OutOfMemory),
    );
    selectors.write(&mut memory, pointer, &[0x77]).unwrap();
    heap.free(fixed, &mut selectors).unwrap();
    assert_eq!(
        selectors.read(&memory, pointer, &mut [0]),
        Err(Win16Error::StaleSelector)
    );
    assert_eq!(heap.info(adjacent).unwrap().size, 16);
}

#[test]
fn recycled_guest_handle_is_generation_checked() {
    let mut memory = TestMemory::new(0x2000);
    let mut selectors = SelectorTable::new().unwrap();
    let mut heap = GlobalHeap::with_handle_capacity(PhysAddr(0x100), 0x1000, 1).unwrap();
    let first = heap
        .alloc(&mut memory, OwnerId(1), 8, AllocationFlags::fixed())
        .unwrap();
    heap.free(first, &mut selectors).unwrap();
    let second = heap
        .alloc(&mut memory, OwnerId(2), 8, AllocationFlags::fixed())
        .unwrap();
    assert_eq!(first.raw(), second.raw());
    assert_ne!(first.generation(), second.generation());
    assert_eq!(heap.info(first), Err(Win16Error::StaleHandle));
    assert_eq!(heap.info(second).unwrap().owner, OwnerId(2));
}

#[test]
fn task_transitions_and_termination_reclaim_owned_allocations() {
    let mut memory = TestMemory::new(0x4000);
    let mut selectors = SelectorTable::new().unwrap();
    let mut heap = GlobalHeap::new(PhysAddr(0x100), 0x1000).unwrap();
    let owner = OwnerId(7);
    let mut tasks = TaskRegistry::new();
    tasks.create(owner, None).unwrap();
    tasks.dispatch(owner).unwrap();
    assert_eq!(tasks.current(), Some(owner));
    tasks.suspend(owner).unwrap();
    assert_eq!(tasks.info(owner).unwrap().state, TaskState::Suspended);
    tasks.resume(owner).unwrap();
    tasks.dispatch(owner).unwrap();

    let handle = heap
        .alloc(&mut memory, owner, 16, AllocationFlags::movable())
        .unwrap();
    let pointer = heap.lock(handle, &mut selectors, &memory).unwrap();
    assert_eq!(
        tasks
            .terminate(owner, 3, &mut heap, &mut selectors)
            .unwrap(),
        1
    );
    assert_eq!(tasks.current(), None);
    assert_eq!(tasks.info(owner).unwrap().state, TaskState::Exited);
    assert_eq!(tasks.info(owner).unwrap().exit_code, Some(3));
    assert_eq!(
        selectors.read(&memory, pointer, &mut [0]),
        Err(Win16Error::StaleSelector)
    );
    assert_eq!(tasks.dispatch(owner), Err(Win16Error::InvalidTaskState));
}

#[test]
fn selector_references_are_scoped_to_their_table_identity() {
    let memory = TestMemory::new(0x1000);
    let mut first = SelectorTable::with_capacity(4).unwrap();
    let mut second = SelectorTable::with_capacity(4).unwrap();
    let first_ref = first
        .alloc_block(PhysAddr(0x100), 16, AccessRights::read_write(), &memory)
        .unwrap();
    let second_ref = second
        .alloc_block(PhysAddr(0x200), 16, AccessRights::read_write(), &memory)
        .unwrap();

    assert_eq!(first_ref.raw(), second_ref.raw());
    assert_eq!(first_ref.generation(), second_ref.generation());
    assert_eq!(second.describe(first_ref), Err(Win16Error::ForeignSelector));
    assert_eq!(first.describe(second_ref), Err(Win16Error::ForeignSelector));
}

#[test]
fn global_handles_are_scoped_to_their_heap_identity() {
    let mut memory = TestMemory::new(0x2000);
    let mut first = GlobalHeap::with_handle_capacity(PhysAddr(0x100), 0x800, 4).unwrap();
    let mut second = GlobalHeap::with_handle_capacity(PhysAddr(0x1000), 0x800, 4).unwrap();
    let handle = first
        .alloc(&mut memory, OwnerId(1), 16, AllocationFlags::fixed())
        .unwrap();
    let other = second
        .alloc(&mut memory, OwnerId(1), 16, AllocationFlags::fixed())
        .unwrap();

    assert_eq!(handle.raw(), other.raw());
    assert_eq!(handle.generation(), other.generation());
    let shared = first.resolve_handle(handle.raw()).unwrap();
    assert_eq!(first.info(shared).unwrap().owner, OwnerId(1));
    assert_eq!(second.info(handle), Err(Win16Error::ForeignHandle));
}

#[test]
fn allocation_without_zero_init_still_rejects_read_only_memory() {
    let mut memory = TestMemory::new(0x1000);
    memory.readonly = Some((0x100, 0x200));
    let mut heap = GlobalHeap::new(PhysAddr(0x100), 0x80).unwrap();

    assert_eq!(
        heap.alloc(&mut memory, OwnerId(1), 8, AllocationFlags::fixed()),
        Err(Win16Error::Memory(MemoryError::ReadOnly {
            address: 0x100,
            length: 8
        })),
    );
    assert_eq!(heap.allocation_count(), 0);
}

#[test]
fn fixed_realloc_fails_without_replacing_its_raw_selector() {
    let mut memory = TestMemory::new(0x40000);
    let mut selectors = SelectorTable::with_capacity(2).unwrap();
    let mut heap = GlobalHeap::new(PhysAddr(0x100), 0x20000).unwrap();
    let fixed = heap
        .alloc(&mut memory, OwnerId(1), 0x1_0000, AllocationFlags::fixed())
        .unwrap();
    let pointer = heap.lock(fixed, &mut selectors, &memory).unwrap();
    heap.unlock(fixed, &mut selectors).unwrap();

    assert_eq!(
        heap.realloc(fixed, 0x1_0001, false, &mut memory, &mut selectors),
        Err(Win16Error::SelectorTableFull),
    );
    assert_eq!(heap.info(fixed).unwrap().size, 0x1_0000);
    assert_eq!(
        selectors.reference(pointer.selector().raw()).unwrap(),
        pointer.selector()
    );
    assert_eq!(
        selectors.describe(pointer.selector()).unwrap().selector,
        pointer.selector().raw()
    );
}

#[test]
fn failed_zero_extension_realloc_restores_selector_bytes_and_heap_metadata() {
    let mut memory = TestMemory::new(0x1000);
    let mut selectors = SelectorTable::new().unwrap();
    let mut heap = GlobalHeap::new(PhysAddr(0x100), 0x100).unwrap();
    let fixed = heap
        .alloc(&mut memory, OwnerId(1), 16, AllocationFlags::fixed())
        .unwrap();
    let base = heap.info(fixed).unwrap().base;
    memory
        .write(PhysAddr(base.0 + 16), &[0xcc, 0xdd, 0xee, 0xff])
        .unwrap();
    let pointer = heap.lock(fixed, &mut selectors, &memory).unwrap();
    heap.unlock(fixed, &mut selectors).unwrap();
    memory.fail_next_write = true;

    assert_eq!(
        heap.realloc(fixed, 20, true, &mut memory, &mut selectors),
        Err(Win16Error::Memory(MemoryError::AllocationFailed)),
    );
    assert_eq!(heap.info(fixed).unwrap().size, 16);
    let mut extension = [0; 4];
    memory.read(PhysAddr(base.0 + 16), &mut extension).unwrap();
    assert_eq!(extension, [0xcc, 0xdd, 0xee, 0xff]);
    assert_eq!(
        selectors.reference(pointer.selector().raw()).unwrap(),
        pointer.selector()
    );
    selectors.write(&mut memory, pointer, &[0x5a]).unwrap();
    assert_eq!(memory.bytes[base.0 as usize], 0x5a);
}

#[test]
fn global_primary_code_descriptor_uses_kernel_access_word_and_requested_slot() {
    use crate::global::{GMEM_DISCARDABLE, GMEM_MOVEABLE, GuestMemoryOwner};

    let mut memory = TestMemory::new(0x1000);
    let mut selectors = SelectorTable::new().unwrap();
    let mut heap = GlobalHeap::new(PhysAddr(0x100), 0x200).unwrap();
    let flags = AllocationFlags {
        executable: true,
        ..AllocationFlags::movable()
    };
    let owner = GuestMemoryOwner::from_raw(0x9325);
    let handle = heap
        .alloc_with_guest_owner(
            &mut memory,
            OwnerId(9),
            owner,
            32,
            flags,
            GMEM_MOVEABLE | GMEM_DISCARDABLE,
        )
        .unwrap();
    let info = heap.info(handle).unwrap();
    let primary = selectors
        .alloc_global_selector(&info, Some(5), &memory)
        .unwrap();
    assert_eq!(primary.raw(), Selector(5 << 3));
    assert_eq!(selectors.selector_access_rights(primary), Ok(0x01fb));
    let pointer = SegmentedPointer::new(primary, 0);
    assert_eq!(
        selectors.translate(pointer, Access::Execute, 1, &memory),
        Ok(info.base)
    );
    assert_eq!(
        selectors.translate(pointer, Access::Write, 1, &memory),
        Err(Win16Error::AccessDenied {
            access: Access::Write
        })
    );
    let empty = heap
        .alloc_discarded_with_guest_owner(OwnerId(9), Some(owner), flags, GMEM_MOVEABLE)
        .unwrap();
    let reserved = selectors
        .alloc_global_selector(&heap.info(empty).unwrap(), None, &memory)
        .unwrap();
    assert_eq!(selectors.selector_access_rights(reserved), Ok(0x007b));
    assert_eq!(selectors.describe(reserved).unwrap().limit, 0x9325);
    assert!(selectors.reference(reserved.raw()).is_err());
}

#[test]
fn global_discard_preserves_primary_type_and_overlays_the_guest_owner_until_rebind() {
    use crate::global::{GMEM_DISCARDABLE, GMEM_MOVEABLE, GuestMemoryOwner};

    for (owner, access) in [(0, 0x00f2), (0xabc7, 0x00f9)] {
        let mut memory = TestMemory::new(0x1000);
        let mut selectors = SelectorTable::new().unwrap();
        let mut heap = GlobalHeap::new(PhysAddr(0x100), 0x200).unwrap();
        let handle = heap
            .alloc_with_guest_owner(
                &mut memory,
                OwnerId(4),
                GuestMemoryOwner::from_raw(owner),
                16,
                AllocationFlags::movable(),
                GMEM_MOVEABLE | GMEM_DISCARDABLE,
            )
            .unwrap();
        let primary = selectors
            .alloc_block(
                heap.info(handle).unwrap().base,
                16,
                AccessRights::read_write(),
                &memory,
            )
            .unwrap();
        selectors
            .set_selector_access_rights(primary, access, &memory)
            .unwrap();
        let rights = selectors.describe(primary).unwrap().rights;
        heap.bind_runtime_primary(handle, primary).unwrap();
        let mut updates = Vec::new();

        // A second live view may not be confused with the owning handle.
        let alias = selectors
            .alloc_fixed_selector_descriptor(
                heap.info(handle).unwrap().base,
                4,
                AccessRights::read_only(),
                &memory,
            )
            .unwrap();
        assert_eq!(
            heap.realloc_global(
                handle,
                0,
                GMEM_MOVEABLE,
                Some(primary),
                &mut memory,
                crate::global::SelectorChanges {
                    table: &mut selectors,
                    updates: &mut updates
                }
            ),
            Err(Win16Error::SelectorBlockInterior)
        );
        assert!(updates.is_empty());
        assert!(selectors.describe(alias).unwrap().present);
        assert_eq!(selectors.selector_access_rights(primary), Ok(access));
        selectors.free_block(alias).unwrap();

        assert_eq!(
            heap.realloc_global(
                handle,
                0,
                GMEM_MOVEABLE,
                Some(primary),
                &mut memory,
                crate::global::SelectorChanges {
                    table: &mut selectors,
                    updates: &mut updates
                }
            ),
            Ok(handle)
        );
        let discarded = heap.runtime_primary_selector(handle).unwrap().unwrap();
        assert_eq!(updates, [(primary, discarded)]);
        assert_eq!(primary.raw(), discarded.raw());
        assert_eq!(selectors.describe(primary), Err(Win16Error::StaleSelector));
        let saved = selectors.describe(discarded).unwrap();
        assert!(!saved.present);
        assert_eq!(saved.limit, u32::from(owner));
        assert_eq!(saved.rights, rights);
        assert_eq!(
            selectors.selector_access_rights(discarded),
            Ok((access & 0x7f) | 0x100)
        );
        for kind in [Access::Read, Access::Write, Access::Execute] {
            assert_eq!(
                selectors.translate(SegmentedPointer::new(discarded, 0), kind, 1, &memory),
                Err(Win16Error::InvalidSelector)
            );
        }
        // If an enclosing synchronous rebind rolls back, the owner overlay
        // and access bits are part of the exact prior descriptor.
        let plan = selectors
            .plan_rebind(discarded, PhysAddr(0x100), 8, rights, &memory)
            .unwrap();
        let (_, undo) = selectors.commit_rebind(plan).unwrap();
        selectors.rollback_rebind(undo);
        assert_eq!(selectors.describe(discarded), Ok(saved));
        assert_eq!(
            selectors.selector_access_rights(discarded),
            Ok((access & 0x7f) | 0x100)
        );

        assert_eq!(
            heap.realloc_global(
                handle,
                8,
                GMEM_MOVEABLE,
                Some(discarded),
                &mut memory,
                crate::global::SelectorChanges {
                    table: &mut selectors,
                    updates: &mut updates
                }
            ),
            Ok(handle)
        );
        let rebound = heap.runtime_primary_selector(handle).unwrap().unwrap();
        let live = selectors.describe(rebound).unwrap();
        assert!(live.present);
        assert_eq!((live.rights, live.limit), (rights, 7));
        assert_eq!(
            selectors.selector_access_rights(rebound),
            Ok(access | 0x100)
        );
        assert!(
            selectors
                .translate(
                    SegmentedPointer::new(rebound, 8),
                    Access::Execute,
                    1,
                    &memory
                )
                .is_err()
        );
        heap.free(handle, &mut selectors).unwrap();
        assert!(
            selectors
                .reference_including_unbacked(primary.raw())
                .is_err()
        );
    }
}

#[test]
fn global_discard_only_publishes_owner_and_type_on_the_primary_descriptor() {
    use crate::global::{GMEM_DISCARDABLE, GMEM_MOVEABLE, GuestMemoryOwner};

    let mut memory = TestMemory::new(0x20000);
    let mut selectors = SelectorTable::new().unwrap();
    let mut heap = GlobalHeap::new(PhysAddr(0x100), 0x18000).unwrap();
    let handle = heap
        .alloc_with_guest_owner(
            &mut memory,
            OwnerId(9),
            GuestMemoryOwner::from_raw(0x1567),
            0x10010,
            AllocationFlags::movable(),
            GMEM_MOVEABLE | GMEM_DISCARDABLE,
        )
        .unwrap();
    let head = selectors
        .alloc_block(
            heap.info(handle).unwrap().base,
            0x10010,
            AccessRights::read_write(),
            &memory,
        )
        .unwrap();
    heap.bind_runtime_primary(handle, head).unwrap();
    let tail_raw = Selector(head.raw().0 + 8);
    let empty = selectors.reserve_fixed_selector_descriptor().unwrap();
    let mut updates = Vec::new();
    assert_eq!(
        heap.realloc_global(
            handle,
            0,
            GMEM_MOVEABLE,
            Some(head),
            &mut memory,
            crate::global::SelectorChanges {
                table: &mut selectors,
                updates: &mut updates
            }
        ),
        Ok(handle)
    );
    let discarded = updates[0].1;
    assert_eq!(selectors.selector_access_rights(discarded), Ok(0x0172));
    assert_eq!(selectors.describe(discarded).unwrap().limit, 0x1567);
    let interior = selectors.reference_including_unbacked(tail_raw).unwrap();
    for unavailable in [empty, interior] {
        assert!(!selectors.describe(unavailable).unwrap().present);
        assert_eq!(selectors.selector_access_rights(unavailable), Ok(0));
        assert!(selectors.reference(unavailable.raw()).is_err());
    }
}

#[test]
fn global_realloc_moveable_flag_can_relocate_a_fixed_block_without_converting_it() {
    use crate::global::{GMEM_MOVEABLE, GMEM_ZEROINIT};

    let mut memory = TestMemory::new(0x1000);
    memory.bytes.fill(0xa5);
    let mut selectors = SelectorTable::new().unwrap();
    let mut heap = GlobalHeap::new(PhysAddr(0x100), 0x100).unwrap();
    let fixed = heap
        .alloc(&mut memory, OwnerId(4), 16, AllocationFlags::fixed())
        .unwrap();
    let adjacent = heap
        .alloc(&mut memory, OwnerId(4), 16, AllocationFlags::fixed())
        .unwrap();
    let original = heap.info(fixed).unwrap();
    let primary = selectors
        .alloc_block(original.base, 16, AccessRights::read_write(), &memory)
        .unwrap();
    heap.bind_runtime_primary(fixed, primary).unwrap();
    memory.write(original.base, &[0x4d, 0x5a]).unwrap();
    let mut updates = Vec::new();

    assert_eq!(
        heap.realloc_global(
            fixed,
            48,
            0,
            Some(primary),
            &mut memory,
            crate::global::SelectorChanges {
                table: &mut selectors,
                updates: &mut updates
            }
        ),
        Err(Win16Error::OutOfMemory)
    );
    assert_eq!(heap.info(fixed).unwrap(), original);
    assert!(updates.is_empty());
    assert_eq!(
        heap.realloc_global(
            fixed,
            48,
            GMEM_MOVEABLE | GMEM_ZEROINIT,
            Some(primary),
            &mut memory,
            crate::global::SelectorChanges {
                table: &mut selectors,
                updates: &mut updates
            }
        ),
        Ok(fixed)
    );

    let moved = heap.info(fixed).unwrap();
    assert_ne!(moved.base, original.base);
    assert_eq!(moved.size, 48);
    assert!(!moved.movable);
    assert_eq!(moved.allocation_flags & GMEM_MOVEABLE, 0);
    assert_eq!(heap.info(adjacent).unwrap().base, PhysAddr(0x110));
    assert_eq!(memory.bytes[0x110..0x120], [0xa5; 16]);
    assert_eq!(updates.len(), 1);
    let (old, replacement) = updates[0];
    assert_eq!(old, primary);
    assert_eq!(replacement.raw(), primary.raw());
    assert_ne!(replacement.generation(), primary.generation());
    assert_eq!(
        heap.runtime_primary_selector(fixed).unwrap(),
        Some(replacement)
    );
    assert_eq!(selectors.describe(replacement).unwrap().base, moved.base);
    assert_eq!(selectors.describe(replacement).unwrap().limit, 47);
    assert_eq!(selectors.describe(primary), Err(Win16Error::StaleSelector));
    let mut contents = [0; 48];
    selectors
        .read(
            &memory,
            SegmentedPointer::new(replacement, 0),
            &mut contents,
        )
        .unwrap();
    assert_eq!(&contents[..2], &[0x4d, 0x5a]);
    assert_eq!(&contents[2..16], &[0xa5; 14]);
    assert_eq!(&contents[16..], &[0; 32]);
    heap.free(fixed, &mut selectors).unwrap();
    assert_eq!(
        selectors.describe(replacement),
        Err(Win16Error::StaleSelector)
    );
}

#[test]
fn global_realloc_moveable_flag_does_not_override_fixed_block_retention_pins() {
    use crate::global::GMEM_MOVEABLE;

    for alias_pin in [false, true] {
        let mut memory = TestMemory::new(0x1000);
        let mut selectors = SelectorTable::new().unwrap();
        let mut heap = GlobalHeap::new(PhysAddr(0x100), 0x100).unwrap();
        let fixed = heap
            .alloc(&mut memory, OwnerId(4), 16, AllocationFlags::fixed())
            .unwrap();
        heap.alloc(&mut memory, OwnerId(4), 16, AllocationFlags::fixed())
            .unwrap();
        if alias_pin {
            heap.retain_selector_alias(fixed).unwrap();
        } else {
            heap.page_lock(fixed).unwrap();
        }
        let original = heap.info(fixed).unwrap();
        let before = memory.bytes.clone();
        let mut updates = Vec::new();
        assert_eq!(
            heap.realloc_global(
                fixed,
                48,
                GMEM_MOVEABLE,
                None,
                &mut memory,
                crate::global::SelectorChanges {
                    table: &mut selectors,
                    updates: &mut updates
                }
            ),
            Err(Win16Error::Locked)
        );
        assert_eq!(heap.info(fixed).unwrap(), original);
        assert_eq!(memory.bytes, before);
        assert!(updates.is_empty());
    }
}

#[test]
fn global_local_tail_reservation_stops_at_the_next_block_and_preserves_visible_size() {
    let mut memory = TestMemory::new(0x20000);
    let mut selectors = SelectorTable::new().unwrap();
    let mut heap = GlobalHeap::new(PhysAddr(0x100), 0x1f000).unwrap();
    let owner = OwnerId(4);
    let handle = heap
        .alloc_with_guest_owner(
            &mut memory,
            owner,
            crate::global::GuestMemoryOwner::from_raw(0x201),
            0x810,
            AllocationFlags::movable(),
            crate::global::GMEM_MOVEABLE,
        )
        .unwrap();
    let info = heap.info(handle).unwrap();
    let primary = selectors
        .alloc_global_selector(&info, None, &memory)
        .unwrap();
    heap.bind_runtime_primary(handle, primary).unwrap();
    let gap = heap
        .alloc(&mut memory, owner, 0x200, AllocationFlags::fixed())
        .unwrap();
    let other = heap
        .alloc(&mut memory, owner, 0x100, AllocationFlags::fixed())
        .unwrap();
    let other_info = heap.info(other).unwrap();
    heap.free(gap, &mut selectors).unwrap();
    let plan = crate::prepare_local_heap_init(0x810, 0x10, 0x810).unwrap();
    let prior = memory.bytes.clone();
    heap.reserve_local_heap_tail(handle, primary, info.base, &plan, &memory);
    let size = other_info.base.0 - info.base.0;
    assert_eq!(heap.reserved_capacity(handle).unwrap(), size);
    assert_eq!(heap.info(handle).unwrap().size, 0x810);
    assert_eq!(selectors.describe(primary).unwrap().limit, 0x80f);
    let later = heap
        .alloc(&mut memory, owner, 8, AllocationFlags::fixed())
        .unwrap();
    assert!(heap.info(later).unwrap().base.0 >= other_info.base.0 + other_info.size);
    assert_eq!(
        heap.resize_reserved_in_place(handle, owner, 0x810, size + 1, &mut selectors, &memory),
        Err(Win16Error::InvalidSize)
    );
    heap.resize_reserved_in_place(handle, owner, 0x810, size, &mut selectors, &memory)
        .unwrap();
    assert_eq!(selectors.describe(primary).unwrap().limit, size - 1);
    assert_eq!(heap.info(other).unwrap(), other_info);
    assert_eq!(memory.bytes, prior);
}

#[test]
fn global_local_tail_requires_the_exact_allocation_and_writable_tail() {
    let mut memory = TestMemory::new(0x20000);
    let mut selectors = SelectorTable::new().unwrap();
    let mut heap = GlobalHeap::new(PhysAddr(0x100), 0x1f000).unwrap();
    let owner = OwnerId(9);
    let handle = heap
        .alloc_with_guest_owner(
            &mut memory,
            owner,
            crate::global::GuestMemoryOwner::from_raw(0x201),
            0x810,
            AllocationFlags::movable(),
            crate::global::GMEM_MOVEABLE,
        )
        .unwrap();
    let info = heap.info(handle).unwrap();
    let primary = selectors
        .alloc_global_selector(&info, None, &memory)
        .unwrap();
    let copy = selectors.alloc_selector_copy(primary, &memory).unwrap()[0];
    heap.bind_runtime_primary(handle, primary).unwrap();
    let full = crate::prepare_local_heap_init(0x810, 0, 0x400).unwrap();
    let short = crate::prepare_local_heap_init(0x810, 0x10, 0x80e).unwrap();
    assert!(!short.owns_segment_tail() && full.owns_segment_tail());
    heap.reserve_local_heap_tail(handle, primary, info.base, &short, &memory);
    heap.reserve_local_heap_tail(handle, copy, info.base, &full, &memory);
    heap.reserve_local_heap_tail(handle, primary, PhysAddr(info.base.0 + 1), &full, &memory);
    memory.readonly = Some((info.base.0 + 0x810, info.base.0 + 0x900));
    heap.reserve_local_heap_tail(handle, primary, info.base, &full, &memory);
    memory.readonly = None;
    heap.page_lock(handle).unwrap();
    heap.reserve_local_heap_tail(handle, primary, info.base, &full, &memory);
    assert_eq!(heap.reserved_capacity(handle).unwrap(), 0x810);
    heap.page_unlock(handle).unwrap();
    heap.reserve_local_heap_tail(handle, primary, info.base, &full, &memory);
    assert_eq!(heap.reserved_capacity(handle).unwrap(), 0x10000);
}

#[test]
fn global_local_tail_yields_only_unpublished_bytes_under_allocation_pressure() {
    let mut memory = TestMemory::new(0x10100);
    let mut selectors = SelectorTable::new().unwrap();
    let mut heap = GlobalHeap::new(PhysAddr(0x100), 0x10000).unwrap();
    let owner = OwnerId(4);
    let handle = heap
        .alloc_with_guest_owner(
            &mut memory,
            owner,
            crate::global::GuestMemoryOwner::from_raw(0x201),
            0x810,
            AllocationFlags::movable(),
            crate::global::GMEM_MOVEABLE,
        )
        .unwrap();
    let base = heap.info(handle).unwrap().base;
    let primary = selectors
        .alloc_global_selector(&heap.info(handle).unwrap(), None, &memory)
        .unwrap();
    heap.bind_runtime_primary(handle, primary).unwrap();
    let plan = crate::prepare_local_heap_init(0x810, 0x10, 0x810).unwrap();
    heap.reserve_local_heap_tail(handle, primary, base, &plan, &memory);
    heap.resize_reserved_in_place(handle, owner, 0x810, 0x1113, &mut selectors, &memory)
        .unwrap();
    let info = heap.info(handle).unwrap();
    let descriptor = selectors.describe(primary).unwrap();
    let last = base.0 + info.size - 1;
    memory.write(PhysAddr(last), &[0x5a]).unwrap();

    let flags = AllocationFlags::fixed().with_zero_init();
    heap.page_lock(handle).unwrap();
    assert_eq!(
        heap.alloc(&mut memory, owner, 8, flags),
        Err(Win16Error::OutOfMemory)
    );
    heap.page_unlock(handle).unwrap();
    assert_eq!(
        heap.alloc(&mut memory, owner, 0xeee1, flags),
        Err(Win16Error::OutOfMemory)
    );
    assert_eq!(heap.reserved_capacity(handle).unwrap(), 0x10000);

    let after = heap.alloc(&mut memory, owner, 0xeee0, flags).unwrap();
    assert_eq!(heap.info(after).unwrap().base, PhysAddr(base.0 + 0x1120));
    assert_eq!(heap.reserved_capacity(handle).unwrap(), info.size);
    assert_eq!(heap.info(handle).unwrap(), info);
    assert_eq!(selectors.describe(primary).unwrap(), descriptor);
    assert_eq!(memory.bytes[last as usize], 0x5a);
    assert_eq!(heap.snapshot_regions().unwrap().len(), 2);
}

#[test]
fn global_local_tail_failed_alloc_does_not_consume_room_or_a_private_reservation() {
    let mut memory = TestMemory::new(0x20100);
    let mut selectors = SelectorTable::new().unwrap();
    let mut heap = GlobalHeap::new(PhysAddr(0x100), 0x20000).unwrap();
    let owner = OwnerId(4);
    let private = heap
        .alloc_reserved(&mut memory, owner, 0x400, 0x10000, AllocationFlags::fixed())
        .unwrap();
    let local = heap
        .alloc_with_guest_owner(
            &mut memory,
            owner,
            crate::global::GuestMemoryOwner::from_raw(0x201),
            0x810,
            AllocationFlags::movable(),
            crate::global::GMEM_MOVEABLE,
        )
        .unwrap();
    let info = heap.info(local).unwrap();
    let primary = selectors
        .alloc_global_selector(&info, None, &memory)
        .unwrap();
    heap.bind_runtime_primary(local, primary).unwrap();
    let plan = crate::prepare_local_heap_init(0x810, 0x10, 0x810).unwrap();
    heap.reserve_local_heap_tail(local, primary, info.base, &plan, &memory);
    let flags = AllocationFlags::fixed().with_zero_init();
    memory.fail_next_write = true;
    assert!(heap.alloc(&mut memory, owner, 8, flags).is_err());
    assert_eq!(heap.reserved_capacity(local).unwrap(), 0x10000);
    assert_eq!(heap.reserved_capacity(private).unwrap(), 0x10000);
    assert_eq!(heap.allocation_count(), 2);
    let after = heap.alloc(&mut memory, owner, 8, flags).unwrap();
    assert_eq!(heap.info(after).unwrap().base.0, info.base.0 + 0x810);
    assert_eq!(heap.reserved_capacity(private).unwrap(), 0x10000);
}
