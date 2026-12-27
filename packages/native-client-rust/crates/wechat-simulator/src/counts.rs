//! The hub's work counts (#960), served by `wx-dev hub` so the soak test and
//! developers can read them from a running hub: the store's connections,
//! transactions and statements by label, account lock acquisitions by
//! caller, the passes of its background loops, and the sync and background
//! work the account event log doesn't record (push notices, sync batches,
//! profile checkpoints, contact and WeChat Work syncs, auto-downloads,
//! observed controls, and startup/recovery diagnostics). Only the development
//! executable serves this route; the daemon's HTTP API (`wechat-api`) has no
//! such route. The counts live in memory, and reading them writes nothing.
use crate::profile_counts::{self, ProfileCounts, StatementReads};
use axum::{
    extract::{Request, State},
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fmt::Display, sync::Arc};
use subtle::ConstantTimeEq;
use wechat_core::{Core, LoopSnapshot, PositionSaveCounts, READERS_PER_ACCOUNT};
use wechat_store::{StoreCounts, TransactionLabel};

/// Where `wx-dev hub` serves the counts, outside the API's `/v1` paths.
pub const COUNTS_PATH: &str = "/wx-dev/counts";

/// How many times something happened under one label.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Count {
    /// The database and the store call that caused it, such as
    /// `control.sqlite from crates/wechat-store/src/lib.rs:290:9`, or for
    /// a lock the source location that took it.
    pub label: String,
    pub count: u64,
}

/// Transactions of one kind that began under one label.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransactionCount {
    /// The label of the statement that began them.
    pub label: String,
    /// `deferred read`, `deferred write`, `immediate` or `autocommit write`,
    /// for reading.
    pub kind: String,
    /// Whether they took SQLite's write lock.
    pub writes: bool,
    pub count: u64,
}

/// Query scan counters and distinct executed SQL statements observed by the
/// `#960` trace hook, exposed under `store.queries` on `/wx-dev/counts`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryReport {
    pub fullscan_steps: Vec<Count>,
    pub autoindex_rows: Vec<Count>,
    pub executed_sql: Vec<wechat_store::query_plan_guard::ObservedQuery>,
}

/// Admission descriptor opens/closes, validation copies, and cached-control
/// evictions, by label.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdmissionReport {
    pub raw_fd_opens: Vec<Count>,
    pub raw_fd_closes_while_open: Vec<Count>,
    pub validation_copies: Vec<Count>,
    pub control_evictions: Vec<Count>,
}

/// [`StoreCounts`] by label; see its fields for what each one counts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreReport {
    pub opens: Vec<Count>,
    pub snapshot_opens: Vec<Count>,
    pub closes: Vec<Count>,
    pub statements: Vec<Count>,
    pub transactions: Vec<TransactionCount>,
    pub rows_changed: Vec<Count>,
    pub empty_writes: Vec<Count>,
    pub rollbacks: Vec<Count>,
    pub abandoned: Vec<Count>,
    #[serde(default)]
    pub queries: QueryReport,
    pub admission: AdmissionReport,
}

/// [`LoopSnapshot`] by loop name, such as `push` or `eventStream`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopReport {
    /// Passes begun.
    pub started: Vec<Count>,
    /// Passes under way.
    pub busy: Vec<Count>,
    /// Loops running.
    pub running: Vec<Count>,
}

/// [`PositionSaveCounts`] by label: the profile store and the code that saved
/// a sync position to it. The sizes are sums over the saves, so that a size
/// divided by the saves is the size per save.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PositionReport {
    pub saves: Vec<Count>,
    pub written_bytes: Vec<Count>,
    pub file_bytes: Vec<Count>,
    pub journal_bytes: Vec<Count>,
}

impl PositionReport {
    fn new(positions: &PositionSaveCounts) -> Self {
        Self {
            saves: counts(&positions.saves),
            written_bytes: counts(&positions.written_bytes),
            file_bytes: counts(&positions.file_bytes),
            journal_bytes: counts(&positions.journal_bytes),
        }
    }
}

/// What the hub's statements read in official-format profile databases, by
/// `<database file>: <SQL>` ([`profile_counts`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileReport {
    /// Connections opened, by database file.
    pub opens: Vec<Count>,
    /// Times each statement ran.
    pub runs: Vec<Count>,
    /// Rows it returned.
    pub rows: Vec<Count>,
    /// Rows its full table scans stepped over.
    pub fullscan_steps: Vec<Count>,
    /// SQLite virtual machine operations it took.
    pub vm_steps: Vec<Count>,
}

impl ProfileReport {
    fn new(profile: &ProfileCounts) -> Self {
        let by = |count: fn(&StatementReads) -> u64| {
            let counted = profile.statements.iter().map(|(label, reads)| Count {
                label: label.clone(),
                count: count(reads),
            });
            counted.filter(|entry| entry.count > 0).collect()
        };
        Self {
            opens: counts(&profile.opens),
            runs: by(|reads| reads.runs),
            rows: by(|reads| reads.rows),
            fullscan_steps: by(|reads| reads.fullscan_steps),
            vm_steps: by(|reads| reads.vm_steps),
        }
    }
}

/// Everything the hub has counted since it started.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CountsReport {
    /// The background loops, read before the store counts: a pass that was
    /// under way or had begun when the store counts were read is in its
    /// `busy` or `started`, so these bound what a window starting at this
    /// report may contain.
    pub loops_before: LoopReport,
    pub store: StoreReport,
    /// Account writer lock acquisitions, by the source location that took
    /// the lock.
    pub account_locks: Vec<Count>,
    /// Sync and background diagnostic work by kind: `pushNotice`, `syncBatch`,
    /// `profileCheckpoint`, contact and WeChat Work sync passes, auto-downloads,
    /// `controlObserved:<projection>:<classification>`, worker passes that
    /// ended in an error (`workerPassFailed:<push|poll>:<code>`), and profile/recovery
    /// diagnostics. The account event log no longer records these.
    pub sync: Vec<Count>,
    /// Saves of sync positions to the official profile.
    pub position_saves: PositionReport,
    /// Reads and writes of official-format profile databases. Empty unless the
    /// process counts them, as `wx-dev hub` does.
    pub profile: ProfileReport,
    /// The background loops, read after the store counts: a pass that began
    /// before the store counts were read is in `started`, so these bound what
    /// a window ending at this report may contain.
    pub loops: LoopReport,
    /// Requests that can read one account's profile at a time, each with its
    /// own open databases ([`READERS_PER_ACCOUNT`]).
    pub readers_per_account: usize,
}

fn counts<L: Display>(counts: &BTreeMap<L, u64>) -> Vec<Count> {
    counts
        .iter()
        .map(|(label, count)| Count {
            label: label.to_string(),
            count: *count,
        })
        .collect()
}

fn transactions(counts: &BTreeMap<TransactionLabel, u64>) -> Vec<TransactionCount> {
    counts
        .iter()
        .map(|(label, count)| TransactionCount {
            label: label.label.to_string(),
            kind: label.kind.to_string(),
            writes: label.kind.writes(),
            count: *count,
        })
        .collect()
}

impl CountsReport {
    /// The report of a store's counts, a hub's lock acquisitions and its
    /// loops, read before and after the store counts.
    pub fn new<L: Display>(
        loops_before: &LoopSnapshot,
        store: &StoreCounts,
        account_locks: &BTreeMap<L, u64>,
        loops: &LoopSnapshot,
    ) -> Self {
        Self {
            loops_before: LoopReport::new(loops_before),
            store: StoreReport {
                opens: counts(&store.opens),
                snapshot_opens: counts(&store.snapshot_opens),
                closes: counts(&store.closes),
                statements: counts(&store.statements),
                transactions: transactions(&store.transactions),
                rows_changed: counts(&store.rows_changed),
                empty_writes: counts(&store.empty_writes),
                rollbacks: counts(&store.rollbacks),
                abandoned: counts(&store.abandoned),
                queries: QueryReport {
                    fullscan_steps: counts(&store.fullscan_steps),
                    autoindex_rows: counts(&store.autoindex_rows),
                    executed_sql: Vec::new(),
                },
                admission: AdmissionReport {
                    raw_fd_opens: counts(&store.admission.raw_fd_opens),
                    raw_fd_closes_while_open: counts(&store.admission.raw_fd_closes_while_open),
                    validation_copies: counts(&store.admission.validation_copies),
                    control_evictions: counts(&store.admission.control_evictions),
                },
            },
            account_locks: counts(account_locks),
            sync: Vec::new(),
            position_saves: PositionReport::default(),
            profile: ProfileReport::default(),
            loops: LoopReport::new(loops),
            readers_per_account: READERS_PER_ACCOUNT,
        }
    }

    /// What `core` has counted so far: the loops, the store and locks, the
    /// sync work, then the loops again.
    pub fn of(core: &Core) -> Self {
        let before = core.loop_counts();
        let store = core.store.counts();
        let executed_sql = core
            .store
            .executed_sql()
            .iter()
            .map(wechat_store::query_plan_guard::ObservedQuery::from)
            .collect();
        let locks = core.account_lock_acquisitions();
        let sync = counts(&core.sync_counts());
        let mut report = Self::new(&before, &store, &locks, &core.loop_counts());
        report.store.queries.executed_sql = executed_sql;
        report.sync = sync;
        report.position_saves = PositionReport::new(&core.position_save_counts());
        report.profile = ProfileReport::new(&profile_counts::snapshot());
        report
    }
}

impl LoopReport {
    fn new(loops: &LoopSnapshot) -> Self {
        Self {
            started: counts(&loops.started),
            busy: counts(&loops.busy),
            running: counts(&loops.running),
        }
    }
}

struct App {
    core: Arc<Core>,
    token_hash: [u8; 32],
}

/// The router `wx-dev hub` serves: the counts route, which takes the hub's
/// API token, in front of the daemon's own API.
pub fn hub_router(core: Arc<Core>, token: &str) -> Router {
    let api = wechat_api::router(core.clone(), token);
    let app = Arc::new(App {
        core,
        token_hash: Sha256::digest(token.as_bytes()).into(),
    });
    Router::new()
        .route(COUNTS_PATH, get(report))
        .route_layer(middleware::from_fn_with_state(app.clone(), authorize))
        .with_state(app)
        .fallback_service(api)
}

async fn report(State(app): State<Arc<App>>) -> Json<CountsReport> {
    Json(CountsReport::of(&app.core))
}

async fn authorize(State(app): State<Arc<App>>, request: Request, next: Next) -> Response {
    let valid = request
        .headers()
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .is_some_and(|token| {
            let hash = <[u8; 32]>::from(Sha256::digest(token.as_bytes()));
            bool::from(hash.ct_eq(&app.token_hash))
        });
    if !valid {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    next.run(request).await
}

#[cfg(test)]
#[path = "counts_tests.rs"]
mod tests;
