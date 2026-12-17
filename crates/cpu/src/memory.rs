use guest_core::{MemoryError, PhysAddr};

use crate::CpuError;

/// Architectural mode reported by the machine-owned segment state.
///
/// A selector-based resolver is not enough to infer protected mode or CPL:
/// those require the CPU's hidden segment and privilege state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CpuExecutionMode {
    RealAddress,
    Protected,
    Virtual8086,
}

/// Read-only LAR/LSL and VERR/VERW view for a protected application environment that owns
/// its descriptors without installing architectural CPU descriptor tables.
/// Implementers must validate selector visibility and descriptor type. A
/// nonpresent application descriptor can still be visible to these queries.
pub trait ApplicationSelectorQueries {
    /// Return the LAR r32 bit layout and the inclusive LSL limit.
    fn access_rights_and_limit(&self, selector: u16) -> Option<(u32, u32)>;
}

/// Translates a guest segment and offset to an address on the emulated bus.
/// This points only into `GuestMemory`'s process-owned guest buffer; it never
/// represents host physical RAM or a device mapping.
pub trait SegmentResolver {
    /// Optional machine-owned page map, used only with its reserved CR3.
    fn managed_pages(&self) -> Option<&crate::managed_pages::ManagedPages> {
        None
    }
    fn resolve(&self, segment: u16, offset: u32, address32: bool) -> Result<PhysAddr, CpuError>;
    fn code_bits(&self) -> u32 {
        16
    }
    fn stack32(&self) -> bool {
        false
    }
    fn protected_mode(&self) -> bool {
        false
    }
    fn application_selector_queries(&self) -> Option<&dyn ApplicationSelectorQueries> {
        None
    }
    /// Optional metadata-only certification of one contiguous, permitted
    /// selector range. No guest reads, callbacks or CPU state changes may
    /// occur. Mutable mappings must be checked anew at every JIT dispatch.
    /// This does not infer architectural mode or CPL for legacy selectors.
    fn jit_range(
        &self,
        _segment: u16,
        _offset: u32,
        _length: usize,
        _access: crate::SegmentAccess,
    ) -> Option<PhysAddr> {
        None
    }
    /// Return architectural execution mode only when the machine owns that
    /// state. The legacy `protected_mode` hint is not sufficient evidence.
    fn execution_mode(&self) -> Option<CpuExecutionMode> {
        None
    }
    /// Return the architectural current privilege level, when known.
    /// Real-address mode has CPL 0; protected and VM86 resolvers must provide
    /// the value from guest CPU state rather than selector RPL bits.
    fn current_privilege_level(&self) -> Option<u8> {
        (self.execution_mode() == Some(CpuExecutionMode::RealAddress)).then_some(0)
    }
    fn resolve_read(
        &self,
        segment: u16,
        offset: u32,
        address32: bool,
    ) -> Result<PhysAddr, CpuError> {
        self.resolve(segment, offset, address32)
    }
    fn resolve_write(
        &self,
        segment: u16,
        offset: u32,
        address32: bool,
    ) -> Result<PhysAddr, CpuError> {
        self.resolve(segment, offset, address32)
    }
    fn resolve_execute(
        &self,
        segment: u16,
        offset: u32,
        address32: bool,
    ) -> Result<PhysAddr, CpuError> {
        self.resolve(segment, offset, address32)
    }
    /// Validate a canonical near-transfer target without fetching from it.
    /// By default this preserves instruction-execute permissions. A runtime
    /// may additionally admit an exact owned continuation boundary, which it
    /// must observe before fetching; this never grants instruction access.
    fn validate_near_code_target(&self, segment: u16, offset: u32) -> Result<(), CpuError> {
        self.resolve_execute(segment, offset, true).map(|_| ())
    }
}

pub struct RealModeSegments;

impl SegmentResolver for RealModeSegments {
    fn resolve(&self, segment: u16, offset: u32, address32: bool) -> Result<PhysAddr, CpuError> {
        let effective_offset = if address32 {
            offset
        } else {
            u32::from(offset as u16)
        };
        let base = u32::from(segment) * 16;
        let address = base
            .checked_add(effective_offset)
            .ok_or(MemoryError::AddressOverflow)?;
        Ok(PhysAddr(address))
    }

    fn execution_mode(&self) -> Option<CpuExecutionMode> {
        Some(CpuExecutionMode::RealAddress)
    }

    fn current_privilege_level(&self) -> Option<u8> {
        Some(0)
    }
}
