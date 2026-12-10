//! The storage report `GET /storage` returns. Retention fills it in.
use anyhow::Result;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Row count and stored bytes of one table or runtime family.
#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StorageCount {
    /// Table name or runtime key family prefix.
    pub name: String,
    /// Number of stored rows in this table or family.
    #[ts(type = "number")]
    pub rows: i64,
    /// Stored payload bytes across those rows.
    #[ts(type = "number")]
    pub bytes: i64,
}
/// Size of an account sidecar and the unresolved work that keeps records whole.
#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StorageUsage {
    /// Total allocated size of `control.sqlite` in bytes.
    #[ts(type = "number")]
    pub file_bytes: i64,
    /// Unused freelist bytes inside `control.sqlite`.
    #[ts(type = "number")]
    pub free_bytes: i64,
    /// Per-table row and byte counts, largest first.
    pub tables: Vec<StorageCount>,
    /// The largest runtime key families, by stored bytes.
    pub runtime_families: Vec<StorageCount>,
    /// Records retention keeps whole until they finish or expire.
    #[ts(type = "Record<string, number>")]
    pub unresolved: BTreeMap<String, i64>,
    /// Status and system controls (AddMsg types 51 and 10002) recorded by an
    /// earlier version as keeping sync batches blocked, by form. Such
    /// controls are now skipped (see `skipped_controls`), so this only lists
    /// batches no retry has reached yet. Batches waiting on local work, such
    /// as a group refresh, aren't listed.
    pub blocked_controls: Vec<BlockedControlCount>,
    /// Commands this build couldn't apply and skipped as handled, by form.
    /// Retained samples are capped at the 32 newest per command form, 512 total,
    /// and 30 days (owner decision 2026-12-10).
    pub skipped_controls: Vec<SkippedControlCount>,
    /// Number of retired idempotency key and operation ID digests kept to prevent replay.
    #[ts(type = "number")]
    pub retired_keys: i64,
}
/// Commands of one form that keep sync batches blocked. Labels only: never a
/// peer's identity or the control's contents.
#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BlockedControlCount {
    /// AddMsg type, such as 51 (status) or 10002 (system).
    #[ts(type = "number | null")]
    pub message_type: Option<i64>,
    /// Status operation IDs, as a JSON array.
    pub operation_ids: Option<String>,
    /// System message kind, such as `dynacfg`.
    pub system_kind: Option<String>,
    /// `group`, `excluded`, `classified` or `ordinary`.
    pub peer_kind: Option<String>,
    /// Why the command is blocked.
    pub reason: Option<String>,
    /// Number of blocked commands matching this form.
    #[ts(type = "number")]
    pub commands: i64,
    /// Number of distinct sync batches blocked by this form.
    #[ts(type = "number")]
    pub batches: i64,
}

/// Commands of one form that were skipped as handled because this build
/// can't apply them. Labels only: never a peer's identity or the command's
/// contents.
#[derive(
    Debug, Clone, Default, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema, PartialEq, Eq,
)]
#[serde(rename_all = "camelCase")]
pub struct SkippedControlCount {
    /// Sync command ID, such as 5 (AddMsg) or 44.
    #[ts(type = "number | null")]
    pub command_id: Option<i64>,
    /// AddMsg type, such as 51 (status) or 10002 (system).
    #[ts(type = "number | null")]
    pub message_type: Option<i64>,
    /// What kind of command it was, such as `status_notification`.
    pub classification: Option<String>,
    /// Status operation IDs, as a JSON array.
    pub operation_ids: Option<String>,
    /// System message kind, such as `dynacfg`.
    pub system_kind: Option<String>,
    /// `group`, `excluded`, `classified` or `ordinary`.
    pub peer_kind: Option<String>,
    /// Why this build can't apply it.
    pub reason: Option<String>,
    /// Number of skipped commands matching this form.
    #[ts(type = "number")]
    pub commands: i64,
    /// Number of distinct sync batches containing this skipped form.
    #[ts(type = "number")]
    pub batches: i64,
}

/// Group a `runtime` key into the family prefix shown by `wx store usage`
/// (`StorageUsage::runtime_families`). Keeps two segments for `event:*` keys
/// (`event:thread-fold`) and one segment otherwise (`projected`, `desired`).
pub fn runtime_family_name(key: &str) -> String {
    if let Some(rest) = key.strip_prefix("event:") {
        let head = rest.split(':').next().unwrap_or(rest);
        format!("event:{head}")
    } else {
        key.split(':').next().unwrap_or(key).to_owned()
    }
}

/// Read row counts, stored bytes, runtime families and unresolved-work counts
/// from an account `control.sqlite` connection without modifying it.
pub fn read_storage_usage(db: &Connection) -> Result<StorageUsage> {
    read_storage_usage_with_limit(db, 30)
}

/// Same as [`read_storage_usage`], returning every `runtime` key family rather
/// than truncating to the top 30. Used for full trim diffs.
pub(crate) fn read_all_storage_usage(db: &Connection) -> Result<StorageUsage> {
    read_storage_usage_with_limit(db, i64::MAX as usize)
}

fn read_storage_usage_with_limit(db: &Connection, family_limit: usize) -> Result<StorageUsage> {
    let pragma =
        |name: &str| -> Result<i64> { Ok(db.pragma_query_value(None, name, |r| r.get(0))?) };
    let page = pragma("page_size")?;
    Ok(StorageUsage {
        file_bytes: pragma("page_count")? * page,
        free_bytes: pragma("freelist_count")? * page,
        tables: table_counts(db)?,
        runtime_families: runtime_family_counts(db, family_limit)?,
        unresolved: unresolved_counts(db)?,
        blocked_controls: blocked_control_counts(db)?,
        skipped_controls: skipped_control_counts(db)?,
        retired_keys: db.query_row("SELECT count(*) FROM retired_keys", [], |r| r.get(0))?,
    })
}

fn table_counts(db: &Connection) -> Result<Vec<StorageCount>> {
    let count = |name: &str, sql: &str| -> Result<StorageCount> {
        let (rows, bytes) = db.query_row(sql, [], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(StorageCount {
            name: name.into(),
            rows,
            bytes,
        })
    };
    let mut tables = vec![
        count(
            "apply_intents",
            "SELECT count(*),coalesce(sum(length(payload)+length(id)),0) FROM apply_intents",
        )?,
        count(
            "runtime",
            "SELECT count(*),coalesce(sum(length(key)+length(value)),0) FROM runtime",
        )?,
        count(
            "events",
            "SELECT count(*),coalesce(sum(length(data_json)),0) FROM events",
        )?,
        count(
            "operations",
            "SELECT count(*),coalesce(sum(length(result_json)),0) FROM operations",
        )?,
        count(
            "outbox",
            "SELECT count(*),coalesce(sum(length(payload)+length(idempotency_key)),0) FROM outbox",
        )?,
        count(
            "media_jobs",
            "SELECT count(*),coalesce(sum(length(payload)+length(data_json)),0) FROM media_jobs",
        )?,
        count(
            "media_assets",
            "SELECT count(*),coalesce(sum(length(metadata_json)+length(plan)+coalesce(length(payload),0)),0) FROM media_assets",
        )?,
        count(
            "media_sources",
            "SELECT count(*),coalesce(sum(length(payload)),0) FROM media_sources",
        )?,
        count(
            "group_mutations",
            "SELECT count(*),coalesce(sum(length(encrypted_request)+length(encrypted_receipts)),0) FROM group_mutations",
        )?,
        count(
            "contact_mutations",
            "SELECT count(*),coalesce(sum(length(encrypted_request)+length(encrypted_receipts)),0) FROM contact_mutations",
        )?,
        count(
            "message_forwards",
            "SELECT count(*),coalesce(sum(length(encrypted_request)+length(encrypted_receipts)),0) FROM message_forwards",
        )?,
        count(
            "moment_comments",
            "SELECT count(*),coalesce(sum(length(encrypted_request)+length(client_id)),0) FROM moment_comments",
        )?,
        count(
            "moment_posts",
            "SELECT count(*),coalesce(sum(length(encrypted_request)+length(client_id)),0) FROM moment_posts",
        )?,
        count(
            "outgoing_recalls",
            "SELECT count(*),coalesce(sum(length(encrypted_request)),0) FROM outgoing_recalls",
        )?,
        count("message_recalls", "SELECT count(*),0 FROM message_recalls")?,
        count(
            "call_actions",
            "SELECT count(*),coalesce(sum(coalesce(length(encrypted_request),0)+coalesce(length(encrypted_reply),0)),0) FROM call_actions",
        )?,
        count(
            "pagination_views",
            "SELECT count(*),coalesce(sum(length(payload)),0) FROM pagination_views",
        )?,
    ];
    tables.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.name.cmp(&b.name)));
    Ok(tables)
}

fn runtime_family_counts(db: &Connection, limit: usize) -> Result<Vec<StorageCount>> {
    let mut query = db.prepare(
        "SELECT CASE WHEN key LIKE 'event:%' \
            THEN 'event:'||substr(substr(key,7),1,instr(substr(key,7)||':',':')-1) \
            ELSE substr(key,1,instr(key||':',':')-1) END AS family,\
         count(*),sum(length(key)+length(value)) \
         FROM runtime GROUP BY family ORDER BY 3 DESC,1 LIMIT ?1",
    )?;
    let rows = query.query_map([limit as i64], |r| {
        Ok(StorageCount {
            name: r.get(0)?,
            rows: r.get(1)?,
            bytes: r.get(2)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn unresolved_counts(db: &Connection) -> Result<BTreeMap<String, i64>> {
    let mut unresolved = BTreeMap::new();
    for (name, sql) in [
        (
            "syncBatchesPending",
            "SELECT count(*) FROM apply_intents WHERE state='pending'",
        ),
        (
            "syncBatchesBlocked",
            "SELECT count(*) FROM apply_intents WHERE state='blocked'",
        ),
        (
            "sendsNeedReview",
            "SELECT count(*) FROM outbox WHERE state='needs_review' AND length(payload)>0",
        ),
        (
            "sendsAwaitingProfile",
            "SELECT count(*) FROM outbox WHERE state='accepted' \
             AND NOT EXISTS(SELECT 1 FROM runtime WHERE key='send-projected:'||outbox.id)",
        ),
        (
            "mediaJobsNeedReview",
            "SELECT count(*) FROM media_jobs WHERE state='needs_review' \
             AND coalesce(error_code,'')!='review_expired'",
        ),
        (
            "mediaJobsUnfinished",
            "SELECT count(*) FROM media_jobs WHERE state IN ('queued','running') OR retryable=1",
        ),
        (
            "groupMutationsNeedReview",
            "SELECT count(*) FROM group_mutations \
             WHERE phase='needs_review' AND length(encrypted_request)>0",
        ),
        (
            "contactMutationsNeedReview",
            "SELECT count(*) FROM contact_mutations \
             WHERE phase='needs_review' AND length(encrypted_request)>0",
        ),
        (
            "contactMutationsAwaitingSync",
            "SELECT count(*) FROM contact_mutations c JOIN operations o ON o.id=c.operation_id \
             WHERE json_extract(o.result_json,'$.profileProjection')='awaiting_contact_sync'",
        ),
        (
            "messageForwardsNeedReview",
            "SELECT count(*) FROM message_forwards \
             WHERE phase='needs_review' AND length(encrypted_request)>0",
        ),
        (
            "messageForwardsAwaitingProfile",
            "SELECT count(*) FROM message_forwards f JOIN operations o ON o.id=f.operation_id \
             WHERE json_extract(o.result_json,'$.profileProjection') IN ('pending','partial')",
        ),
        (
            "momentCommentsNeedReview",
            "SELECT count(*) FROM moment_comments \
             WHERE phase='needs_review' AND length(encrypted_request)>0",
        ),
        (
            "recallsNeedReview",
            "SELECT count(*) FROM outgoing_recalls \
             WHERE phase='needs_review' AND length(encrypted_request)>0",
        ),
        (
            "momentPostsNeedReview",
            "SELECT count(*) FROM moment_posts \
             WHERE phase='needs_review' AND length(encrypted_request)>0",
        ),
        (
            "callsUnresolved",
            "SELECT count(*) FROM call_sessions WHERE state!='ended'",
        ),
    ] {
        unresolved.insert(name.to_owned(), db.query_row(sql, [], |r| r.get(0))?);
    }
    Ok(unresolved)
}

fn blocked_control_counts(db: &Connection) -> Result<Vec<BlockedControlCount>> {
    let mut query = db.prepare(
        "SELECT json_extract(CAST(r.value AS TEXT),'$.messageType'),
                json_extract(CAST(r.value AS TEXT),'$.operationIds'),
                json_extract(CAST(r.value AS TEXT),'$.systemKind'),
                json_extract(CAST(r.value AS TEXT),'$.peerKind'),
                json_extract(CAST(r.value AS TEXT),'$.reason'),
                count(*),count(DISTINCT a.id)
         FROM apply_intents a
         JOIN runtime r ON r.key>'blocked-control:projected:'||a.id||':'
                       AND r.key<'blocked-control:projected:'||a.id||';'
         WHERE a.state='blocked' AND json_valid(CAST(r.value AS TEXT))
           AND NOT EXISTS (
               SELECT 1 FROM runtime applied
               WHERE applied.key=substr(r.key,length('blocked-control:')+1)
           )
         GROUP BY 1,2,3,4,5 ORDER BY 6 DESC LIMIT 50",
    )?;
    let rows = query.query_map([], |r| {
        Ok(BlockedControlCount {
            message_type: r.get(0)?,
            operation_ids: r.get(1)?,
            system_kind: r.get(2)?,
            peer_kind: r.get(3)?,
            reason: r.get(4)?,
            commands: r.get(5)?,
            batches: r.get(6)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn skipped_control_counts(db: &Connection) -> Result<Vec<SkippedControlCount>> {
    // Receipts end in ":{index}", so trimming digits leaves the batch.
    let mut query = db.prepare(
        "SELECT json_extract(v,'$.commandId'),\
                json_extract(v,'$.messageType'),\
                json_extract(v,'$.classification'),\
                CASE WHEN json_array_length(json_extract(v,'$.operationIds'))>0 \
                     THEN json_extract(v,'$.operationIds') END,\
                json_extract(v,'$.systemKind'),\
                json_extract(v,'$.peerKind'),\
                json_extract(v,'$.reason'),\
                count(*),\
                count(DISTINCT rtrim(key,'0123456789')) \
         FROM (SELECT key,CAST(value AS TEXT) AS v FROM runtime \
               WHERE key>='skipped-control:' AND key<'skipped-control;') \
         WHERE json_valid(v) \
         GROUP BY 1,2,3,4,5,6,7 ORDER BY 8 DESC LIMIT 50",
    )?;
    let rows = query.query_map([], |r| {
        Ok(SkippedControlCount {
            command_id: r.get(0)?,
            message_type: r.get(1)?,
            classification: r.get(2)?,
            operation_ids: r.get(3)?,
            system_kind: r.get(4)?,
            peer_kind: r.get(5)?,
            reason: r.get(6)?,
            commands: r.get(7)?,
            batches: r.get(8)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}
