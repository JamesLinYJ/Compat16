use dos_kernel::DosKernel;
use guest_core::{OwnerId, host_refs::HostRefTable, memory::Memory};
use runtime::{
    Win16CallbackArgumentData::Word, Win16GuestCallbackEvent as Event,
    Win16GuestCallbackPoll as Poll, Win16GuestCallbackSendError as SendError,
    Win16GuestCallbackToken as Token, win16_guest_callback_channel,
};
use std::collections::VecDeque;
use tear_pbt::{gens, property};

#[test]
fn mailbox_keeps_only_accepted_events_in_order() {
    property(
        (
            gens::u8_range(1..=5),
            gens::vec(gens::u8_range(0..=7), 1..=64),
        ),
        |_, (capacity, actions)| {
            let (sender, receiver) = win16_guest_callback_channel(capacity as usize).unwrap();
            let producers = [sender.clone(), sender];
            let mut queue = VecDeque::new();
            for (i, action) in actions.into_iter().enumerate() {
                if action < 3 {
                    assert_eq!(receiver.try_recv(), queue.pop_front().ok_or(Poll::Empty));
                } else {
                    let event = Event {
                        callback: Token(1 + u64::from(action % 2)),
                        arguments: vec![Word(i as u16); if action == 7 { 257 } else { 1 }],
                    };
                    let sent = producers[action as usize % 2].try_send(event.clone());
                    if action == 7 {
                        assert!(matches!(sent, Err(SendError::TooLarge(e)) if e == event));
                    } else if queue.len() == capacity as usize {
                        assert!(matches!(sent, Err(SendError::Full(e)) if e == event));
                    } else {
                        sent.unwrap();
                        queue.push_back(event);
                    }
                }
                assert_eq!(receiver.has_pending(), !queue.is_empty());
            }
            drop(producers);
            for event in queue {
                assert_eq!(receiver.try_recv(), Ok(event));
            }
            assert_eq!(receiver.try_recv(), Err(Poll::Closed));
            assert!(!receiver.has_pending());
        },
    )
    .runs(512)
    .check();
}

#[test]
fn stale_host_references_never_revive() {
    property(gens::vec(gens::u8_range(0..=15), 1..=64), |_, ops| {
        let mut table = HostRefTable::new();
        let mut history = Vec::new();
        for (i, op) in ops.into_iter().enumerate() {
            let owner = OwnerId(1 + u32::from(op % 2));
            match op {
                0..=5 => history.push((table.insert(owner, i).unwrap(), owner, i, true)),
                6..=9 => {
                    let mut count = 0;
                    for (_, o, _, live) in &mut history {
                        if *live && *o == owner {
                            *live = false;
                            count += 1;
                        }
                    }
                    assert_eq!(table.release_owner(owner), count);
                }
                _ if !history.is_empty() => {
                    let index = (op as usize - 10) % history.len();
                    let (key, _, value, live) = &mut history[index];
                    assert_eq!(table.remove(*key).ok(), live.then_some(*value));
                    *live = false;
                }
                _ => {}
            }
            assert_eq!(table.len(), history.iter().filter(|row| row.3).count());
            for &(key, o, value, live) in &history {
                assert_eq!(table.get(key).ok().copied(), live.then_some(value));
                assert_eq!(table.owner_of(key).ok(), live.then_some(o));
            }
        }
    })
    .runs(512)
    .check();
}

#[test]
fn dos_allocations_preserve_owners_and_coalesce() {
    property(gens::vec(gens::u8_range(0..=31), 1..=48), |_, ops| {
        let mut dos = DosKernel::new(0x1100);
        let mut ram = Memory::with_size(1 << 20).unwrap();
        dos.initialize_process_arena(&mut ram, 0x1000, 0x10, 0x1200)
            .unwrap();
        let capacity = dos.largest_free_block(&mut ram).unwrap();
        assert_eq!(capacity, 0xee);
        let mut live = Vec::<(u16, u16, u16)>::new();
        for op in ops {
            if op < 20 {
                let owner = 0x1300 + u16::from(op % 2);
                let size = u16::from(op) * 2 + 1;
                let fits = size <= dos.largest_free_block(&mut ram).unwrap();
                let allocated = dos.allocate_owned_block(&mut ram, owner, size);
                assert_eq!(allocated.is_ok(), fits);
                if let Ok(base) = allocated {
                    assert!(base >= 0x1011 && base + size <= 0x10ff);
                    assert!(
                        live.iter()
                            .all(|&(_, b, s)| base + size < b || b + s < base)
                    );
                    live.push((owner, base, size));
                }
            } else if !live.is_empty() {
                let (owner, base, _) = live.swap_remove(op as usize % live.len());
                assert!(!dos.free_owned_block(&mut ram, owner ^ 1, base).unwrap());
                assert!(dos.free_owned_block(&mut ram, owner, base).unwrap());
                assert!(!dos.free_owned_block(&mut ram, owner, base).unwrap());
            }
        }
        for (owner, base, _) in live {
            assert!(dos.free_owned_block(&mut ram, owner, base).unwrap());
        }
        assert_eq!(dos.largest_free_block(&mut ram).unwrap(), capacity);
    })
    .runs(128)
    .check();
}
