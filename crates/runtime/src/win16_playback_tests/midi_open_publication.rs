//! Publication failures after native Open has accepted a new device.

use super::*;
use guest_core::{MemoryError, memory::MemoryMappedDevice};
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Copy, Eq, PartialEq)]
enum Fault {
    Snapshot,
    FirstWrite,
    WriteAndRollback,
}

struct OutputWord {
    value: Cell<[u8; 2]>,
    writes: Cell<usize>,
    fault: Fault,
}

impl MemoryMappedDevice for OutputWord {
    fn validate_read(&self, _: u32, length: u32) -> Result<(), MemoryError> {
        if self.fault == Fault::Snapshot {
            return Err(MemoryError::OutOfBounds {
                address: BASE,
                length: length as usize,
            });
        }
        Ok(())
    }

    fn read(&self, offset: u32, output: &mut [u8]) -> Result<(), MemoryError> {
        assert_eq!(offset, 0);
        output.copy_from_slice(&self.value.get());
        Ok(())
    }

    fn write(&self, offset: u32, input: &[u8]) -> Result<(), MemoryError> {
        assert_eq!(offset, 0);
        let attempts = self.writes.get();
        self.writes.set(attempts + 1);
        // The first unexpected write error may already have transferred bytes.
        // In the double failure the restoring write cannot undo that transfer.
        if attempts == 0 || self.fault != Fault::WriteAndRollback {
            self.value.set(input.try_into().unwrap());
        }
        if attempts == 0 || self.fault == Fault::WriteAndRollback {
            return Err(MemoryError::ReadOnly {
                address: BASE,
                length: input.len(),
            });
        }
        Ok(())
    }
}

fn check_publication_fault(fault: Fault, close_result: u32) {
    let (mut runtime, selector) = fixture();
    let storage = Rc::new(OutputWord {
        value: Cell::new([SENTINEL; 2]),
        writes: Cell::new(0),
        fault,
    });
    runtime
        .memory
        .map_device(PhysAddr(BASE), 2, storage.clone())
        .unwrap();
    let mut host = PlaybackHost {
        midi_close_result: close_result,
        ..PlaybackHost::default()
    };
    let state = runtime.win16.as_mut().unwrap();
    let result = state.midi_api(
        win16_abi::Win16MidiRequest::Open {
            direction: win16_abi::Win16MidiDirection::Input,
            output_far: far(selector, 0),
            device_id: 0,
            callback: 0,
            instance: 0,
            flags: 0,
        },
        &mut runtime.memory,
        &mut host,
    );
    if close_result != 0 || fault == Fault::WriteAndRollback {
        assert!(result.is_err());
    } else {
        assert_eq!(result.unwrap(), u32::from(MMSYSERR_INVALPARAM));
    }
    assert_eq!(host.calls, ["midi-open", "midi-close-unpublished"]);
    assert_eq!(
        storage.writes.get(),
        if fault == Fault::Snapshot { 0 } else { 2 }
    );
    let potentially_exposed = fault == Fault::WriteAndRollback;
    assert_eq!(
        storage.value.get(),
        if potentially_exposed {
            word(1)
        } else {
            [SENTINEL; 2]
        }
    );

    // The same runtime now opens an output device into ordinary RAM. The
    // input failure and output success share one guest handle namespace.
    assert_eq!(
        invoke(
            &mut runtime,
            &mut host,
            204,
            &[
                &dword(far(selector, 4)),
                &word(0),
                &dword(0),
                &dword(0),
                &dword(0),
            ]
        )
        .unwrap(),
        0
    );
    let expected = if potentially_exposed { 2 } else { 1 };
    assert_eq!(read_bytes(&runtime, 4, 2), word(expected));
    if potentially_exposed {
        assert_eq!(
            invoke(&mut runtime, &mut host, 208, &[&word(1), &dword(0)]).unwrap(),
            MMSYSERR_INVALHANDLE
        );
    }
    assert_eq!(
        invoke(&mut runtime, &mut host, 208, &[&word(expected), &dword(0)]).unwrap(),
        0
    );
    assert_eq!(
        host.calls,
        [
            "midi-open",
            "midi-close-unpublished",
            "midi-open",
            "midi-short"
        ]
    );
}

#[test]
fn unpublished_midi_word_survives_snapshot_and_native_cleanup_failures() {
    check_publication_fault(Fault::Snapshot, 0);
    check_publication_fault(Fault::Snapshot, 2);
}

#[test]
fn unpublished_midi_word_is_reusable_after_complete_write_rollback() {
    check_publication_fault(Fault::FirstWrite, 0);
    check_publication_fault(Fault::FirstWrite, 2);
}

#[test]
fn midi_word_left_visible_by_failed_rollback_cannot_alias_a_new_device() {
    check_publication_fault(Fault::WriteAndRollback, 0);
    check_publication_fault(Fault::WriteAndRollback, 2);
}
