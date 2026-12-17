//! DPMI descriptors and linear-memory services over the machine's guest RAM.
//!
//! `DpmiMemory` owns allocation metadata only. Its configured physical arena
//! is an offset into the single `GuestMemory`; allocation, resize, and guest
//! access never create a second backing buffer. The runtime must reserve a
//! non-overlapping arena for this service and route DPMI linear accesses
//! through the allocator's checked translation and access methods.
//!
//! The runtime owns CPU transitions, interrupt delivery and DOS process state.

#![forbid(unsafe_code)]
mod allocator;
mod descriptors;
mod dispatch;
mod types;

#[cfg(test)]
mod tests;

pub use allocator::DpmiMemory;
pub use descriptors::{Descriptor, Descriptors, LDT_SIZE, Use};
pub use types::{
    Allocation, ArenaBounds, DPMI_PAGE_SIZE, DpmiError, DpmiHandle, DpmiMemoryStats, LinearMapping,
    ServiceDisposition,
};
