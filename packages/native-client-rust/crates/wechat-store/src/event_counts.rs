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
        self.add(label, 1);
    }

    /// Count `n` events under `label`, such as the rows one transaction
    /// changed.
    pub fn add(&self, label: L, n: u64) {
        let mut counts = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
        *counts.entry(label).or_default() += n;
    }

    /// Every label recorded so far with its count.
    pub fn snapshot(&self) -> BTreeMap<L, u64> {
        self.counts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// The counts in `now` that were added after `before` was taken, leaving out
/// labels that did not change.
pub fn counts_since<L: Ord + Clone>(
    now: &BTreeMap<L, u64>,
    before: &BTreeMap<L, u64>,
) -> BTreeMap<L, u64> {
    let mut since = now.clone();
    since.retain(|label, count| {
        *count = count.saturating_sub(before.get(label).copied().unwrap_or_default());
        *count > 0
    });
    since
}

/// `label ×count` for each label, for a test's failure message.
pub fn describe_counts<L: std::fmt::Display>(counts: &BTreeMap<L, u64>) -> String {
    if counts.is_empty() {
        return "none".to_owned();
    }
    counts
        .iter()
        .map(|(label, count)| format!("{label} ×{count}"))
        .collect::<Vec<_>>()
        .join(", ")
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
        let before = counts.snapshot();
        counts.add("rows", 3);
        counts.record("open");
        let since = counts_since(&counts.snapshot(), &before);
        assert_eq!(since, BTreeMap::from([("open", 1), ("rows", 3)]));
        assert_eq!(describe_counts(&since), "open ×1, rows ×3");
        assert_eq!(describe_counts(&BTreeMap::<&str, u64>::new()), "none");
    }
}
