//! Passes of the hub's background loops, counted in memory (#960): how many
//! passes each kind of loop began, how many are under way and how many loops
//! are running. The soak test compares the store work done while idle with
//! these counts, so its budget follows the work the hub did rather than how
//! long it waited. Beside them, [`SyncWork`] counts the sync work that the
//! account event log no longer records (#1139). Nothing is written to disk.
use crate::Core;
use std::{
    collections::BTreeMap,
    fmt,
    sync::{Arc, Mutex, PoisonError},
};
use wechat_store::EventCounts;

/// A kind of background loop whose passes are counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LoopKind {
    /// An account's worker loop: one pass checks the connection and runs
    /// the account's background work.
    Worker,
    /// An account's push loop: one pass checks the session and polls once.
    Push,
    /// A heartbeat on the push connection, within a push pass.
    PushHeartbeat,
    /// An account's received-media loop: one pass admits received media.
    ReceivedMedia,
    /// An `/events/stream` consumer: one pass reads the new events.
    EventStream,
}

impl LoopKind {
    /// The name the counts report uses.
    pub fn name(self) -> &'static str {
        match self {
            Self::Worker => "worker",
            Self::Push => "push",
            Self::PushHeartbeat => "pushHeartbeat",
            Self::ReceivedMedia => "receivedMedia",
            Self::EventStream => "eventStream",
        }
    }
}

impl fmt::Display for LoopKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Sync work counted in memory rather than appended to the account event
/// log, where one entry per item crowded out the events consumers replay.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SyncWork {
    /// A push notice acted on.
    PushNotice,
    /// A sync batch received and staged.
    SyncBatch,
    /// A sync position published to the official profile.
    ProfileCheckpoint,
}

impl SyncWork {
    /// The name the counts report uses.
    pub fn name(self) -> &'static str {
        match self {
            Self::PushNotice => "pushNotice",
            Self::SyncBatch => "syncBatch",
            Self::ProfileCheckpoint => "profileCheckpoint",
        }
    }
}

impl fmt::Display for SyncWork {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The live counts, shared by the core and every guard it hands out.
#[derive(Default)]
pub(crate) struct LoopCounts {
    started: EventCounts<LoopKind>,
    sync: EventCounts<SyncWork>,
    /// Passes under way and loops running, by kind.
    gauges: Mutex<BTreeMap<(Gauge, LoopKind), u64>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Gauge {
    Busy,
    Running,
}

impl LoopCounts {
    fn change(&self, gauge: Gauge, kind: LoopKind, up: bool) {
        let mut gauges = self.gauges.lock().unwrap_or_else(PoisonError::into_inner);
        let value = gauges.entry((gauge, kind)).or_default();
        *value = if up {
            *value + 1
        } else {
            value.saturating_sub(1)
        };
    }

    fn gauge(&self, gauge: Gauge) -> BTreeMap<LoopKind, u64> {
        let gauges = self.gauges.lock().unwrap_or_else(PoisonError::into_inner);
        gauges
            .iter()
            .filter(|((which, _), value)| *which == gauge && **value > 0)
            .map(|((_, kind), value)| (*kind, *value))
            .collect()
    }
}

/// A copy of the loop counts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LoopSnapshot {
    /// Passes begun, by kind.
    pub started: BTreeMap<LoopKind, u64>,
    /// Passes under way now, by kind.
    pub busy: BTreeMap<LoopKind, u64>,
    /// Loops running now, by kind.
    pub running: BTreeMap<LoopKind, u64>,
}

/// Counts a pass as under way, or a loop as running, until dropped.
#[must_use = "the pass or loop counts as under way until this is dropped"]
pub struct LoopGuard {
    counts: Arc<LoopCounts>,
    gauge: Gauge,
    kind: LoopKind,
}

impl Drop for LoopGuard {
    fn drop(&mut self) {
        self.counts.change(self.gauge, self.kind, false);
    }
}

impl Core {
    /// The loop counts so far.
    pub fn loop_counts(&self) -> LoopSnapshot {
        LoopSnapshot {
            started: self.loop_counts.started.snapshot(),
            busy: self.loop_counts.gauge(Gauge::Busy),
            running: self.loop_counts.gauge(Gauge::Running),
        }
    }

    /// The sync work counted so far, by kind.
    pub fn sync_counts(&self) -> BTreeMap<SyncWork, u64> {
        self.loop_counts.sync.snapshot()
    }

    /// Count one item of sync work.
    pub(crate) fn count_sync(&self, work: SyncWork) {
        self.loop_counts.sync.record(work);
    }

    /// Count a loop of `kind` as running until the guard is dropped.
    pub fn loop_running(&self, kind: LoopKind) -> LoopGuard {
        self.loop_guard(Gauge::Running, kind)
    }

    /// Count one pass of a loop of `kind` as begun, and as under way until
    /// the guard is dropped.
    pub fn loop_pass(&self, kind: LoopKind) -> LoopGuard {
        self.loop_counts.started.record(kind);
        self.loop_guard(Gauge::Busy, kind)
    }

    fn loop_guard(&self, gauge: Gauge, kind: LoopKind) -> LoopGuard {
        self.loop_counts.change(gauge, kind, true);
        LoopGuard {
            counts: self.loop_counts.clone(),
            gauge,
            kind,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passes_and_loops_count_while_their_guards_live() {
        let directory = tempfile::tempdir().unwrap();
        let store = Arc::new(wechat_store::Store::open(&directory.path().join("data")).unwrap());
        let core = Core::new(store, None).unwrap();
        assert_eq!(core.loop_counts(), LoopSnapshot::default());
        let running = core.loop_running(LoopKind::Push);
        let first = core.loop_pass(LoopKind::Push);
        let beat = core.loop_pass(LoopKind::PushHeartbeat);
        drop(first);
        let second = core.loop_pass(LoopKind::Push);
        let counts = core.loop_counts();
        assert_eq!(
            counts.started,
            BTreeMap::from([(LoopKind::Push, 2), (LoopKind::PushHeartbeat, 1)])
        );
        assert_eq!(
            counts.busy,
            BTreeMap::from([(LoopKind::Push, 1), (LoopKind::PushHeartbeat, 1)])
        );
        assert_eq!(counts.running, BTreeMap::from([(LoopKind::Push, 1)]));
        drop((running, beat, second));
        let counts = core.loop_counts();
        assert!(counts.busy.is_empty() && counts.running.is_empty());
        assert_eq!(counts.started.values().sum::<u64>(), 3);
        assert_eq!(LoopKind::ReceivedMedia.to_string(), "receivedMedia");
        assert!(core.sync_counts().is_empty());
        core.count_sync(SyncWork::SyncBatch);
        core.count_sync(SyncWork::SyncBatch);
        assert_eq!(
            core.sync_counts(),
            BTreeMap::from([(SyncWork::SyncBatch, 2)])
        );
        assert_eq!(SyncWork::ProfileCheckpoint.to_string(), "profileCheckpoint");
    }
}
