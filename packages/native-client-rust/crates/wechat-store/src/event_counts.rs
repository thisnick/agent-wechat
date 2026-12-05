//! Counts of events by label, kept in memory so tests can check how often
//! something happened and which code caused it. Nothing is written to disk.
use std::{
    collections::BTreeMap,
    sync::{Mutex, PoisonError},
};

/// How many times an event happened, per label. A label is usually the source
/// location that caused the event, from `std::panic::Location::caller()`.
///
/// Each owner keeps its own counts, so two daemons, or two tests running in one
/// process, never see each other's events.
pub struct EventCounts<L> {
    counts: Mutex<BTreeMap<L, u64>>,
}

impl<L> Default for EventCounts<L> {
    fn default() -> Self {
        Self {
            counts: Mutex::new(BTreeMap::new()),
        }
    }
}

impl<L: Ord + Clone> EventCounts<L> {
    /// Count one event under `label`.
    pub fn record(&self, label: L) {
        let mut counts = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
        *counts.entry(label).or_default() += 1;
    }

    /// Every label recorded so far with its count.
    pub fn snapshot(&self) -> BTreeMap<L, u64> {
        self.counts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_each_label_separately() {
        let counts = EventCounts::default();
        assert!(counts.snapshot().is_empty());
        counts.record("open");
        counts.record("commit");
        counts.record("open");
        assert_eq!(
            counts.snapshot(),
            BTreeMap::from([("commit", 1), ("open", 2)])
        );
    }
}
