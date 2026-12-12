use super::*;
use guest_core::MemoryError;
use std::cell::RefCell;

struct Ram {
    bytes: Vec<u8>,
    reads: RefCell<Vec<(u32, usize)>>,
    writes: Vec<(u32, usize)>,
    readonly: Option<PhysAddr>,
    fail_once: Option<PhysAddr>,
}

impl Ram {
    fn layout(start: u16, end: u16, head: u16, tail: u16) -> Self {
        let mut bytes = vec![0xa5; BDA_BASE as usize + 0x1_0000];
        for (offset, word) in [
            (BOUNDS, start),
            (BOUNDS + 2, end),
            (HEAD, head),
            (TAIL, tail),
        ] {
            let base = address(offset).0 as usize;
            bytes[base..base + 2].copy_from_slice(&word.to_le_bytes());
        }
        Self {
            bytes,
            reads: RefCell::default(),
            writes: Vec::new(),
            readonly: None,
            fail_once: None,
        }
    }
}

impl GuestMemory for Ram {
    fn len(&self) -> u32 {
        self.bytes.len() as u32
    }
    fn read(&self, addr: PhysAddr, out: &mut [u8]) -> Result<(), MemoryError> {
        self.validate_read(addr, out.len())?;
        self.reads.borrow_mut().push((addr.0, out.len()));
        out.copy_from_slice(&self.bytes[addr.0 as usize..addr.0 as usize + out.len()]);
        Ok(())
    }
    fn validate_write(&self, addr: PhysAddr, len: usize) -> Result<(), MemoryError> {
        self.validate_read(addr, len)?;
        if self.readonly == Some(addr) {
            return Err(MemoryError::ReadOnly {
                address: addr.0,
                length: len,
            });
        }
        Ok(())
    }
    fn write(&mut self, addr: PhysAddr, bytes: &[u8]) -> Result<(), MemoryError> {
        self.validate_write(addr, bytes.len())?;
        if self.fail_once == Some(addr) {
            self.fail_once = None;
            return Err(MemoryError::ReadOnly {
                address: addr.0,
                length: bytes.len(),
            });
        }
        self.writes.push((addr.0, bytes.len()));
        self.bytes[addr.0 as usize..addr.0 as usize + bytes.len()].copy_from_slice(bytes);
        Ok(())
    }
}

const KEY: KeyStroke = KeyStroke {
    ascii: b'n',
    scan: 0x31,
};

#[test]
fn relative_alignment_and_one_past_segment_end_wrap_without_touching_neighbors() {
    for (start, end, last) in [
        (0x101, 0x105, 0x103),
        (0xfffb, 0xffff, 0xfffd),
        (0xfffc, 0, 0xfffe),
    ] {
        let mut ram = Ram::layout(start, end, last, last);
        let mut ring = GuestRing::read(&ram, 0x11).unwrap();
        assert!(ring.is_empty());
        assert!(ring.push(&mut ram, KEY).unwrap());
        assert_eq!(ring.tail, start);
        assert!(!ring.push(&mut ram, KEY).unwrap());
        assert_eq!(ram.writes, [(address(last).0, 2), (address(TAIL).0, 2)]);
        ram.reads.borrow_mut().clear();
        assert_eq!(ring.peek(&ram).unwrap(), Some(KEY));
        assert_eq!(*ram.reads.borrow(), [(address(last).0, 2)]);
        assert_eq!(ring.pop(&mut ram).unwrap(), Some(KEY));
        assert!(ring.is_empty());
        assert_eq!(ring.pop(&mut ram).unwrap(), None);
        assert_eq!(ram.writes.last(), Some(&(address(HEAD).0, 2)));
        assert_eq!(ram.writes.len(), 3);
    }
    let mut ram = Ram::layout(0xa1, 0xa3, 0xa1, 0xa1);
    let mut zero_capacity = GuestRing::read(&ram, 0x11).unwrap();
    assert!(!zero_capacity.can_push(&ram).unwrap());
    assert!(!zero_capacity.push(&mut ram, KEY).unwrap());
    assert!(ram.writes.is_empty());
}

#[test]
fn malformed_layouts_leave_the_slot_array_unread_and_metadata_untouched() {
    for (start, end, head, tail) in [
        (0x101, 0x107, 0x102, 0x105),
        (0x101, 0x107, 0x101, 0x107),
        (0x101, 0x108, 0x101, 0x103),
        (0x100, 0x100, 0x100, 0x100),
        (0xfffe, 2, 0xfffe, 0),
        (0x16, 0x1a, 0x16, 0x18),
        (0x1c, 0x20, 0x1c, 0x1e),
        (0x7f, 0x85, 0x7f, 0x81),
        (0x95, 0x99, 0x95, 0x97),
    ] {
        let ram = Ram::layout(start, end, head, tail);
        assert!(matches!(
            GuestRing::read(&ram, 0x11),
            Err(DeviceError::InvalidRequest {
                interrupt: 0x16,
                function: 0x11,
                ..
            })
        ));
        assert_eq!(
            *ram.reads.borrow(),
            [(address(HEAD).0, 4), (address(BOUNDS).0, 4)]
        );
        assert!(ram.writes.is_empty());
    }
}

#[test]
fn denied_publication_preserves_the_live_fifo_and_retry_delivers_once() {
    let mut ram = Ram::layout(0x100, 0x108, 0x100, 0x100);
    let mut ring = GuestRing::read(&ram, 0x11).unwrap();
    ram.readonly = Some(address(0x100));
    assert!(ring.can_push(&ram).is_err());
    ram.readonly = Some(address(TAIL));
    assert!(ring.can_push(&ram).is_err());
    assert!(ring.push(&mut ram, KEY).is_err());
    assert!(ram.writes.is_empty());
    ram.readonly = None;
    // A provider can fail a later store after an earlier separate store completed.
    // Only an inactive word was written; the tail and the saved cursor stay put.
    ram.fail_once = Some(address(TAIL));
    assert!(ring.push(&mut ram, KEY).is_err());
    assert_eq!(ram.writes, [(address(0x100).0, 2)]);
    assert!(ring.is_empty());
    assert!(GuestRing::read(&ram, 0x11).unwrap().is_empty());
    assert!(ring.push(&mut ram, KEY).unwrap());
    ram.reads.borrow_mut().clear();
    ram.readonly = Some(address(HEAD));
    assert!(ring.pop(&mut ram).is_err());
    assert!(ram.reads.borrow().is_empty());
    ram.readonly = None;
    ram.fail_once = Some(address(HEAD));
    assert!(ring.pop(&mut ram).is_err());
    assert_eq!(ring.head, 0x100);
    assert_eq!(GuestRing::read(&ram, 0x11).unwrap().head, 0x100);
    assert_eq!(ring.pop(&mut ram).unwrap(), Some(KEY));
    assert!(GuestRing::read(&ram, 0x11).unwrap().is_empty());
}

#[test]
fn consuming_an_inspected_key_does_not_reread_the_slot() {
    let mut ram = Ram::layout(0x100, 0x108, 0x100, 0x100);
    let mut ring = GuestRing::read(&ram, 0x11).unwrap();
    assert!(ring.push(&mut ram, KEY).unwrap());
    ram.reads.borrow_mut().clear();
    assert_eq!(ring.peek(&ram).unwrap(), Some(KEY));
    ram.readonly = Some(address(HEAD));
    assert!(ring.advance_head(&mut ram).is_err());
    assert_eq!(ring.head, 0x100);
    ram.readonly = None;
    ring.advance_head(&mut ram).unwrap();
    assert_eq!(*ram.reads.borrow(), [(address(0x100).0, 2)]);
    assert!(ring.is_empty());
}
