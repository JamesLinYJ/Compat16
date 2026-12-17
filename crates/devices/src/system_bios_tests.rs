use super::dispatch;
use crate::{BiosDevices, DeviceError};
use guest_core::{GuestMemory, MemoryError, PhysAddr, Registers};

struct Memory(Vec<u8>);

impl Memory {
    fn new() -> Self {
        Self(vec![0; 0x12_0000])
    }
}

impl GuestMemory for Memory {
    fn len(&self) -> u32 {
        self.0.len() as u32
    }

    fn read(&self, address: PhysAddr, bytes: &mut [u8]) -> Result<(), MemoryError> {
        let start = usize::try_from(address.0).map_err(|_| MemoryError::AddressOverflow)?;
        let end = start
            .checked_add(bytes.len())
            .ok_or(MemoryError::AddressOverflow)?;
        let source = self.0.get(start..end).ok_or(MemoryError::OutOfBounds {
            address: address.0,
            length: bytes.len(),
        })?;
        bytes.copy_from_slice(source);
        Ok(())
    }

    fn write(&mut self, address: PhysAddr, bytes: &[u8]) -> Result<(), MemoryError> {
        let start = usize::try_from(address.0).map_err(|_| MemoryError::AddressOverflow)?;
        let end = start
            .checked_add(bytes.len())
            .ok_or(MemoryError::AddressOverflow)?;
        let target = self.0.get_mut(start..end).ok_or(MemoryError::OutOfBounds {
            address: address.0,
            length: bytes.len(),
        })?;
        target.copy_from_slice(bytes);
        Ok(())
    }
}

#[test]
fn equipment_and_base_memory_queries_read_only_the_current_bda_word() {
    let mut devices = BiosDevices::new();
    let mut memory = Memory::new();
    devices.initialize(&mut memory).unwrap();
    for (interrupt, address, initial, replacement) in
        [(0x11, 0x410, 0x0020, 0x9621), (0x12, 0x413, 640, 639)]
    {
        assert_eq!(memory.read_u16(PhysAddr(address)).unwrap(), initial);
        for word in [initial, replacement, 0, 0xffff] {
            memory.write_u16(PhysAddr(address), word).unwrap();
            let before = memory.0[0x400..0x500].to_vec();
            let mut regs = Registers {
                eax: 0xdead_beef,
                edx: 0xfedc_ba98,
                eflags: 0x0643,
                ds: 0x4321,
                ..Registers::default()
            };
            let mut expected = regs.clone();
            expected.eax = 0xdead_0000 | u32::from(word);
            let result = devices
                .dispatch_interrupt(interrupt, &mut regs, &mut memory, 0)
                .unwrap();
            assert!(result.actions.is_empty());
            assert_eq!(regs, expected);
            assert_eq!(memory.0[0x400..0x500], before);
        }
    }
}

#[test]
fn bda_read_failure_preserves_registers_instead_of_returning_post_defaults() {
    let mut devices = BiosDevices::new();
    let mut memory = Memory::new();
    devices.initialize(&mut memory).unwrap();
    for (interrupt, address) in [(0x12, 0x413), (0x11, 0x410)] {
        memory.0.truncate(address as usize + 1);
        let mut regs = Registers {
            eax: 0xa5a5_5a5a,
            eflags: 0x0243,
            ..Registers::default()
        };
        let before = regs.clone();
        assert_eq!(
            devices.dispatch_interrupt(interrupt, &mut regs, &mut memory, 0),
            Err(DeviceError::Memory(MemoryError::OutOfBounds {
                address,
                length: 2
            }))
        );
        assert_eq!(regs, before);
    }
}

#[test]
fn standalone_queries_keep_the_machine_defaults_before_post() {
    let mut devices = BiosDevices::new();
    let mut memory = Memory(Vec::new());
    let mut regs = Registers::default();
    for (interrupt, word) in [(0x11, 0x0020), (0x12, 640)] {
        devices
            .dispatch_interrupt(interrupt, &mut regs, &mut memory, 0)
            .unwrap();
        assert_eq!(regs.ax(), word);
    }
}

#[test]
fn e801_absence_returns_unsupported_status_without_memory_sizes() {
    let devices = BiosDevices::new();
    let memory = Memory::new();
    let mut regs = Registers::default();
    regs.set_ax(0xe801);
    regs.set_cx(0x1234);
    regs.set_dx(0x5678);

    dispatch(&devices, 0x15, &mut regs, &memory).unwrap();

    assert_eq!(regs.ah(), 0x86);
    assert!(regs.carry());
    assert_eq!(regs.cx(), 0x1234);
    assert_eq!(regs.dx(), 0x5678);
}

#[test]
fn e820_absence_returns_failure_without_smap_or_guest_buffer_write() {
    let devices = BiosDevices::new();
    let mut memory = Memory::new();
    let entry_address = 0x50000;
    memory.0[entry_address..entry_address + 24].fill(0xa5);
    let mut regs = Registers {
        eax: 0xe820,
        edx: 0x534d_4150,
        ecx: 24,
        es: 0x5000,
        edi: 0,
        ..Default::default()
    };

    dispatch(&devices, 0x15, &mut regs, &memory).unwrap();

    assert_eq!(regs.ah(), 0x86);
    assert!(regs.carry());
    assert_ne!(regs.eax, 0x534d_4150);
    assert_eq!(&memory.0[entry_address..entry_address + 24], &[0xa5; 24]);
}

#[test]
fn ah88_remains_a_supported_extended_memory_size_query() {
    let devices = BiosDevices::new();
    let memory = Memory::new();
    let mut regs = Registers::default();
    regs.set_ah(0x88);

    dispatch(&devices, 0x15, &mut regs, &memory).unwrap();

    assert_eq!(regs.ax(), 0x0080);
    assert!(!regs.carry());
}
