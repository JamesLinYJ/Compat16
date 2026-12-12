//! Successful common-dialog message registrations last for the Windows session.
use std::sync::OnceLock;

pub(super) fn get_or_register(cache: &OnceLock<u16>, register: impl FnOnce() -> u32) -> u16 {
    if let Some(&message) = cache.get() {
        return message;
    }
    let message = u16::try_from(register()).unwrap_or(0);
    if message == 0 {
        // A different worker may already have completed the same registration.
        return cache.get().copied().unwrap_or(0);
    }
    // USER assigns the same ID to concurrent registrations of the same name.
    *cache.get_or_init(|| message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Barrier,
        atomic::{AtomicUsize, Ordering},
    };

    #[test]
    fn failed_registration_retries_until_it_can_reuse_a_successful_id() {
        let cache = OnceLock::new();
        assert_eq!(get_or_register(&cache, || 0), 0);
        assert_eq!(get_or_register(&cache, || 0xc137), 0xc137);
        assert_eq!(
            get_or_register(&cache, || panic!("registered twice")),
            0xc137
        );
    }

    #[test]
    fn a_late_failure_reuses_an_id_published_during_registration() {
        let cache = OnceLock::new();
        let observed = get_or_register(&cache, || {
            cache.set(0xc582).unwrap();
            0
        });
        assert_eq!(observed, 0xc582);
    }

    #[test]
    fn concurrent_workers_observe_the_same_published_id_after_a_failure() {
        let cache = OnceLock::new();
        assert_eq!(get_or_register(&cache, || 0), 0);
        let start = Barrier::new(4);
        let attempts = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    start.wait();
                    assert_eq!(
                        get_or_register(&cache, || {
                            attempts.fetch_add(1, Ordering::Relaxed);
                            0xcfe1
                        }),
                        0xcfe1
                    );
                });
            }
        });
        assert!((1..=4).contains(&attempts.load(Ordering::Relaxed)));
        assert_eq!(
            get_or_register(&cache, || panic!("registration after publication")),
            0xcfe1
        );
    }
}
