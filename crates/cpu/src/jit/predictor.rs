//! Two-bit local branch history for JIT region layout. Predictions affect
//! discovery order only. Generated code always evaluates the real condition.
const SLOTS: usize = 1024;

#[derive(Clone, Copy, Default)]
struct Counter {
    key: u64,
    score: u8,
    valid: bool,
}

impl Counter {
    fn predict(self, key: u64) -> bool {
        !self.valid || self.key != key || self.score >= 2
    }

    fn update(&mut self, key: u64, taken: bool) {
        self.score = if !self.valid || self.key != key {
            if taken { 2 } else { 1 }
        } else if taken {
            (self.score + 1).min(3)
        } else {
            self.score.saturating_sub(1)
        };
        self.key = key;
        self.valid = true;
    }
}

#[derive(Default)]
pub(super) struct History {
    entries: Vec<Counter>,
}

impl History {
    fn slot(key: u64) -> usize {
        let x = key ^ (key >> 32);
        ((x ^ (x >> 10) ^ (x >> 20) ^ (x >> 30)) as usize) & (SLOTS - 1)
    }

    pub(super) fn predict(&self, key: u64) -> bool {
        self.entries
            .get(Self::slot(key))
            .is_none_or(|entry| entry.predict(key))
    }

    pub(super) fn record(&mut self, key: u64, taken: bool) {
        if self.entries.is_empty() {
            if self.entries.try_reserve_exact(SLOTS).is_err() {
                return;
            }
            self.entries.resize(SLOTS, Counter::default());
        }
        self.entries[Self::slot(key)].update(key, taken);
    }
}

#[cfg(test)]
mod tests {
    use super::History;
    #[test]
    fn a_phase_change_retrains_in_two_outcomes_and_does_not_poison_collisions() {
        let mut history = History::default();
        for _ in 0..100_000 {
            history.record(0, true);
        }
        history.record(0, false);
        assert!(history.predict(0));
        history.record(0, false);
        assert!(!history.predict(0));
        let other = 1025;
        assert_eq!(History::slot(0), History::slot(other));
        assert!(history.predict(other));
        history.record(other, false);
        assert!(!history.predict(other));
        assert!(history.predict(0));
    }
}
