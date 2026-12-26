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
    panic::Location,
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

/// How the daemon treated an observed sync or metadata control that left
/// profile state unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ControlProjection {
    /// Skipped as handled; raw bytes and a skip label remain in the sidecar.
    Skipped,
    /// Examined and confirmed to have no local profile effect in this build.
    NoLocalEffect,
    /// Supported partial effect already applied; nothing further to do.
    NoFurtherEffect,
    /// Target was already absent, so no profile mutation was needed.
    NoChange,
    /// Ignored by the native dispatcher on this build.
    NotApplicable,
    /// Contact record could not be decoded and was left untouched.
    Unreadable,
}

impl ControlProjection {
    /// The name the counts report uses.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Skipped => "skipped",
            Self::NoLocalEffect => "no_local_effect",
            Self::NoFurtherEffect => "no_further_effect",
            Self::NoChange => "no_change",
            Self::NotApplicable => "not_applicable_current_build",
            Self::Unreadable => "unreadable",
        }
    }
}

/// Sync and background work counted in memory rather than appended to the
/// account event log, where one entry per item crowded out the events
/// consumers replay.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SyncWork {
    /// A push notice acted on.
    PushNotice,
    /// A sync batch received and staged.
    SyncBatch,
    /// A sync position published to the official profile.
    ProfileCheckpoint,
    /// A received sync position not published to the official profile, because
    /// the save failed.
    ProfileCheckpointFailed,
    /// A worker pass that ended in an error, with the error's code if it has
    /// one.
    WorkerPassFailed {
        push_connected: bool,
        code: Option<&'static str>,
    },
    /// A contact sync batch received and staged.
    ContactSyncBatch,
    /// A contact sync pass caught up to the server cursor.
    ContactSyncCaughtUp,
    /// A pushed contact sync failed for a reason other than a rejected
    /// session.
    ContactSyncFailed,
    /// A WeChat Work sync batch (CGI 810 or 15031) received and staged.
    OpenImSyncBatch,
    /// A WeChat Work contact sync reset (CGI 15031).
    OpenImSyncReset,
    /// A WeChat Work sync request failed or was rejected.
    OpenImSyncFailed,
    /// A page of ClawBot messages received and staged.
    ClawBotSyncBatch,
    /// A ClawBot sync request failed or was rejected.
    ClawBotSyncFailed,
    /// A WeChat Work contact sync hit its per-trigger page limit.
    OpenImSyncPageLimit,
    /// A WeChat Work lookup or label job failed or was unreadable.
    OpenImJobFailed,
    /// A contact remark lookup retried on an unreadable reply.
    ContactLookupRetrying,
    /// A contact remark lookup was dropped after reaching max attempts.
    ContactLookupDropped,
    /// An automatic media download job was admitted.
    AutoDownloadAdmitted,
    /// An automatic media download could not be queued or admitted.
    AutoDownloadUnavailable,
    /// A saved attachment or media job was examined for profile writeback.
    MediaWritebackExamined,
    /// Saved login credentials were projected into the official profile.
    CredentialsProjected,
    /// Profile recovery failed and requires attention.
    ProfileRecoveryPending,
    /// A managed profile's databases were converted to WAL journaling.
    ProfileWalConverted,
    /// Managed profile WAL conversion was skipped after an error.
    ProfileWalConversionSkipped,
    /// A sync or metadata control was observed without mutating profile state,
    /// by projection outcome and classification.
    ControlObserved {
        projection: ControlProjection,
        classification: &'static str,
    },
    /// A live call system notification was dropped before surfacing to
    /// controllers, by system-message family and fixed reason label.
    CallNotificationDropped {
        family: &'static str,
        reason: &'static str,
    },
}

impl SyncWork {
    /// The static name for non-parameterized variants.
    pub fn name(self) -> &'static str {
        match self {
            Self::PushNotice => "pushNotice",
            Self::SyncBatch => "syncBatch",
            Self::ProfileCheckpoint => "profileCheckpoint",
            Self::ProfileCheckpointFailed => "profileCheckpointFailed",
            Self::WorkerPassFailed { .. } => "workerPassFailed",
            Self::ContactSyncBatch => "contactSyncBatch",
            Self::ContactSyncCaughtUp => "contactSyncCaughtUp",
            Self::ContactSyncFailed => "contactSyncFailed",
            Self::OpenImSyncBatch => "openimSyncBatch",
            Self::OpenImSyncReset => "openimSyncReset",
            Self::OpenImSyncFailed => "openimSyncFailed",
            Self::ClawBotSyncBatch => "clawbotSyncBatch",
            Self::ClawBotSyncFailed => "clawbotSyncFailed",
            Self::OpenImSyncPageLimit => "openimSyncPageLimit",
            Self::OpenImJobFailed => "openimJobFailed",
            Self::ContactLookupRetrying => "contactLookupRetrying",
            Self::ContactLookupDropped => "contactLookupDropped",
            Self::AutoDownloadAdmitted => "autoDownloadAdmitted",
            Self::AutoDownloadUnavailable => "autoDownloadUnavailable",
            Self::MediaWritebackExamined => "mediaWritebackExamined",
            Self::CredentialsProjected => "credentialsProjected",
            Self::ProfileRecoveryPending => "profileRecoveryPending",
            Self::ProfileWalConverted => "profileWalConverted",
            Self::ProfileWalConversionSkipped => "profileWalConversionSkipped",
            Self::ControlObserved { .. } => "controlObserved",
            Self::CallNotificationDropped { .. } => "callNotificationDropped",
        }
    }
}

impl fmt::Display for SyncWork {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ControlObserved {
                projection,
                classification,
            } => write!(
                f,
                "controlObserved:{}:{classification}",
                projection.as_str()
            ),
            Self::CallNotificationDropped { family, reason } => {
                write!(f, "callNotificationDropped:{family}:{reason}")
            }
            Self::WorkerPassFailed {
                push_connected,
                code,
            } => write!(
                f,
                "workerPassFailed:{}:{}",
                if *push_connected { "push" } else { "poll" },
                code.unwrap_or("uncoded")
            ),
            other => f.write_str(other.name()),
        }
    }
}

/// The store of the official profile that a sync position was saved to, and
/// the code that saved it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PositionSaveLabel {
    pub store: &'static str,
    pub caller: &'static Location<'static>,
}

impl fmt::Display for PositionSaveLabel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} from {}", self.store, self.caller)
    }
}

/// Saves of sync positions, and sums over those saves of three sizes that must
/// not grow with the number of saves.
#[derive(Default)]
pub(crate) struct PositionSaves {
    pub(crate) saves: EventCounts<PositionSaveLabel>,
    pub(crate) written_bytes: EventCounts<PositionSaveLabel>,
    pub(crate) file_bytes: EventCounts<PositionSaveLabel>,
    pub(crate) journal_bytes: EventCounts<PositionSaveLabel>,
}

/// A copy of the counts of sync position saves.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PositionSaveCounts {
    /// Finished saves.
    pub saves: BTreeMap<PositionSaveLabel, u64>,
    /// Bytes written to the store's two files, summed over the saves.
    pub written_bytes: BTreeMap<PositionSaveLabel, u64>,
    /// Size of the data file after each save, summed over the saves.
    pub file_bytes: BTreeMap<PositionSaveLabel, u64>,
    /// Size of the sealed journal of each save, summed over the saves.
    pub journal_bytes: BTreeMap<PositionSaveLabel, u64>,
}

/// The live counts, shared by the core and every guard it hands out.
#[derive(Default)]
pub(crate) struct LoopCounts {
    started: EventCounts<LoopKind>,
    sync: EventCounts<SyncWork>,
    pub(crate) positions: PositionSaves,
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

    /// The saves of sync positions counted so far.
    pub fn position_save_counts(&self) -> PositionSaveCounts {
        let positions = &self.loop_counts.positions;
        PositionSaveCounts {
            saves: positions.saves.snapshot(),
            written_bytes: positions.written_bytes.snapshot(),
            file_bytes: positions.file_bytes.snapshot(),
            journal_bytes: positions.journal_bytes.snapshot(),
        }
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
        let skipped = SyncWork::ControlObserved {
            projection: ControlProjection::Skipped,
            classification: "status_notification",
        };
        assert_eq!(
            skipped.to_string(),
            "controlObserved:skipped:status_notification"
        );
        let dropped = SyncWork::CallNotificationDropped {
            family: "voipmt",
            reason: "invalid_join_context",
        };
        assert_eq!(
            dropped.to_string(),
            "callNotificationDropped:voipmt:invalid_join_context"
        );
    }
}
