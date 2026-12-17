use guest_core::memory::{DEFAULT_MEMORY_SIZE, Memory, ROM_END, ROM_START};
use guest_core::{GuestMemory, MemoryError, PhysAddr};

#[test]
fn default_owner_has_seventeen_mebibytes_and_a20_enabled() {
    let memory = Memory::new().expect("allocate default guest memory");
    assert_eq!(memory.len(), DEFAULT_MEMORY_SIZE);
    assert!(memory.a20_enabled());
}

#[test]
fn physical_zero_is_addressable_and_mappings_borrow_the_owner() {
    let mut memory = Memory::with_size(2 * 1024 * 1024).expect("allocate test memory");
    {
        let first_bytes = memory
            .map_physical_mut(PhysAddr(0), 2)
            .expect("map physical zero");
        first_bytes.copy_from_slice(&[0x34, 0x12]);
    }

    assert_eq!(memory.read_u16(PhysAddr(0)).unwrap(), 0x1234);
    assert_eq!(memory.map_physical(PhysAddr(0), 2).unwrap(), &[0x34, 0x12]);
}

#[test]
fn physical_range_arithmetic_reports_overflow() {
    let mut memory = Memory::with_size(2 * 1024 * 1024).expect("allocate test memory");
    assert_eq!(
        memory.write(PhysAddr(u32::MAX), &[0xaa, 0xbb]),
        Err(MemoryError::AddressOverflow)
    );
}

#[test]
fn rom_crossing_write_is_rejected_without_changing_ram_prefix() {
    let mut memory = Memory::with_size(2 * 1024 * 1024).expect("allocate test memory");
    memory
        .write_physical(PhysAddr(ROM_START - 1), &[0x7b])
        .expect("initialize RAM byte before ROM");

    assert_eq!(
        memory.write(PhysAddr(ROM_START - 1), &[0x11, 0x22]),
        Err(MemoryError::ReadOnly {
            address: ROM_START - 1,
            length: 2,
        })
    );
    let mut observed = [0; 2];
    memory
        .read_physical(PhysAddr(ROM_START - 1), &mut observed)
        .unwrap();
    assert_eq!(observed, [0x7b, 0x00]);
}

#[test]
fn only_privileged_rom_initialization_can_change_rom() {
    let mut memory = Memory::with_size(2 * 1024 * 1024).expect("allocate test memory");
    memory
        .initialize_rom(PhysAddr(ROM_END - 2), &[0x89, 0xab])
        .expect("initialize bytes at end of ROM");
    assert_eq!(
        memory.write(PhysAddr(ROM_END - 1), &[0xff]),
        Err(MemoryError::ReadOnly {
            address: ROM_END - 1,
            length: 1,
        })
    );
    assert_eq!(memory.read_u16(PhysAddr(ROM_END - 2)).unwrap(), 0xab89);
    assert_eq!(
        memory.initialize_rom(PhysAddr(ROM_START - 1), &[0x55]),
        Err(MemoryError::InvalidMapping)
    );
}

#[test]
fn guest_memory_trait_is_raw_while_bus_view_applies_a20() {
    let mut memory = Memory::with_size(2 * 1024 * 1024).expect("allocate test memory");
    memory
        .initialize_rom(PhysAddr(ROM_END - 1), &[0xa1])
        .expect("initialize final ROM byte");
    memory.write(PhysAddr(0), &[0xb2]).unwrap();
    memory.write(PhysAddr(ROM_END), &[0xc3]).unwrap();
    memory.set_a20_enabled(false).unwrap();

    // The raw memory owner never folds A20, which keeps XMS/DPMI backing
    // accesses independent from the CPU gate state.
    assert_eq!(memory.read_u8(PhysAddr(ROM_END)).unwrap(), 0xc3);

    // The bus decodes each address, so the byte after 0xFFFFF wraps to zero.
    let bus = memory.bus();
    let mut bytes = [0; 2];
    bus.read(PhysAddr(ROM_END - 1), &mut bytes).unwrap();
    assert_eq!(bytes, [0xa1, 0xb2]);
}

#[test]
fn validation_follows_the_same_raw_or_a20_decoded_path_as_access() {
    let mut memory = Memory::with_size(ROM_END).expect("allocate 1 MiB test memory");
    memory.set_a20_enabled(false).unwrap();

    assert!(matches!(
        memory.validate_read(PhysAddr(ROM_END), 1),
        Err(MemoryError::OutOfBounds { .. })
    ));
    {
        let bus = memory.bus();
        bus.validate_read(PhysAddr(ROM_END), 1).unwrap();
        bus.validate_write(PhysAddr(ROM_END), 1).unwrap();
    }

    assert!(matches!(
        memory.validate_write(PhysAddr(ROM_START), 1),
        Err(MemoryError::ReadOnly { .. })
    ));
}

#[test]
fn a20_bus_write_preflights_rom_crossing_before_mutating_ram() {
    let mut memory = Memory::with_size(2 * 1024 * 1024).expect("allocate test memory");
    memory.write(PhysAddr(ROM_START - 1), &[0x6d]).unwrap();
    memory.set_a20_enabled(false).unwrap();

    let mut bus = memory.bus();
    assert_eq!(
        bus.write(PhysAddr(ROM_START - 1), &[0xe1, 0xe2]),
        Err(MemoryError::ReadOnly {
            address: ROM_START - 1,
            length: 2,
        })
    );

    assert_eq!(memory.read_u8(PhysAddr(ROM_START - 1)).unwrap(), 0x6d);
}

#[test]
fn mappings_reject_rom_mutation_and_out_of_bounds_ranges() {
    let mut memory = Memory::with_size(2 * 1024 * 1024).expect("allocate test memory");
    assert!(matches!(
        memory.map_physical_mut(PhysAddr(ROM_START), 1),
        Err(MemoryError::ReadOnly { .. })
    ));
    assert!(matches!(
        memory.map_physical(PhysAddr(memory.len()), 1),
        Err(MemoryError::OutOfBounds { .. })
    ));
}

#[test]
fn memory_size_must_cover_the_fixed_rom_window() {
    assert_eq!(
        Memory::with_size(ROM_END - 1).err(),
        Some(MemoryError::InvalidMapping)
    );
}

#[test]
fn bulk_operations_preserve_overlap_and_preflight_rom_on_both_storage_types() {
    struct External(Vec<u8>);
    impl guest_core::memory::MemoryStorage for External {
        fn len(&self) -> u32 {
            self.0.len() as u32
        }
        fn read(&self, offset: u32, out: &mut [u8]) -> Result<(), MemoryError> {
            let i = offset as usize;
            out.copy_from_slice(&self.0[i..i + out.len()]);
            Ok(())
        }
        fn write(&mut self, offset: u32, data: &[u8]) -> Result<(), MemoryError> {
            let i = offset as usize;
            self.0[i..i + data.len()].copy_from_slice(data);
            Ok(())
        }
    }
    let mut memories = [
        Memory::with_size(ROM_END).unwrap(),
        Memory::with_storage(Box::new(External(vec![0; ROM_END as usize]))).unwrap(),
    ];
    for m in &mut memories {
        let mut expected = (0..12000).map(|i| (i % 251) as u8).collect::<Vec<_>>();
        m.write(PhysAddr(0), &expected).unwrap();
        for (src, dst) in [(0, 131), (257, 0)] {
            m.copy_ram(PhysAddr(src), PhysAddr(dst), 10001).unwrap();
            expected.copy_within(src as usize..src as usize + 10001, dst as usize);
            let mut result = vec![0; expected.len()];
            m.read(PhysAddr(0), &mut result).unwrap();
            assert_eq!(result, expected);
        }
        m.zero_ram(PhysAddr(91), 8193).unwrap();
        expected[91..91 + 8193].fill(0);
        let mut result = vec![0; expected.len()];
        m.read(PhysAddr(0), &mut result).unwrap();
        assert_eq!(result, expected);
        let edge = PhysAddr(ROM_START - 2);
        m.write_u16(edge, 0xaabb).unwrap();
        assert!(m.copy_ram(PhysAddr(0), edge, 3).is_err());
        assert!(m.zero_ram(edge, 3).is_err());
        assert_eq!(m.read_u16(edge).unwrap(), 0xaabb);
    }
}
