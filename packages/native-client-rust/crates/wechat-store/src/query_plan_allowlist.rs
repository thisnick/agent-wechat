//! Allowlists for [`crate::query_plan_guard`]: structurally tiny tables and
//! narrow, documented schema-v18 query exceptions.

/// Tables that are structurally bounded to a small constant number of rows
/// regardless of message or media traffic, so scanning them is safe.
pub const TINY_TABLES: &[(&str, &str, &str)] = &[
    (
        "registry.sqlite",
        "accounts",
        "local WeChat accounts registered on one daemon (typically 1-10)",
    ),
    (
        "registry.sqlite",
        "account_settings",
        "at most one settings row per registered account",
    ),
    (
        "registry.sqlite",
        "access_tokens",
        "manually issued local API bearer tokens (typically 1-20)",
    ),
    (
        "registry.sqlite",
        "metadata",
        "fixed key-value registry metadata (< 10 rows)",
    ),
    (
        "control.sqlite",
        "copy_receipts",
        "account setup/import provenance manifests (0-1 rows)",
    ),
    (
        "control.sqlite",
        "consumer_offsets",
        "event-stream consumer bookmarks (one row per local consumer, typically 0-5)",
    ),
    (
        "control.sqlite",
        "pagination_views",
        "short-lived pagination cursor snapshots, strictly capped at 64 rows per account by save_pagination_view",
    ),
    (
        "*",
        "sqlite_schema",
        "SQLite catalog table read during schema checks",
    ),
    (
        "*",
        "sqlite_master",
        "SQLite catalog table read during schema checks",
    ),
];

/// Tables that hourly bounded `retention_step` maintenance is permitted to scan
/// because schema v18 has no secondary `updated_at`/`state` indexes on them.
/// High-volume tables (`runtime`, `apply_intents`, `events`) are deliberately
/// excluded so any regression to a full-table scan on them inside retention
/// fails `query_plan_guard`. Correlated `media_jobs` scans inside `media_assets`
/// queries are also excluded by [`is_allowed_retention_scan`].
pub const RETENTION_SCAN_TABLES: &[(&str, &str)] = &[
    (
        "outbox",
        "own outgoing text sends (90d retention; no created_at/state index in schema v18)",
    ),
    (
        "media_jobs",
        "direct hourly retention queries over media_jobs (no updated_at index in schema v18)",
    ),
    (
        "media_assets",
        "hourly idle/sidecar/preview asset pruning (no updated_at index in schema v18)",
    ),
    (
        "media_sources",
        "hourly finished upload source pruning (small upload staging table)",
    ),
    (
        "message_forwards",
        "own outgoing message forwards (90d retention; small)",
    ),
    ("moment_posts", "own Moments posts (90d retention; small)"),
    (
        "moment_comments",
        "own Moments comments (7d retention; small)",
    ),
    (
        "group_mutations",
        "own group changes (365d retention; small)",
    ),
    (
        "contact_mutations",
        "own contact changes (365d retention; small)",
    ),
    (
        "outgoing_recalls",
        "own outgoing recalls (365d retention; small)",
    ),
    (
        "operations",
        "hourly keyless operation retirement (no (kind,state,updated_at) index in schema v18)",
    ),
    (
        "call_sessions",
        "hourly ended call blob compaction (calls are rare)",
    ),
    (
        "call_actions",
        "hourly ended call action blob compaction (calls are rare)",
    ),
    (
        "retired_keys",
        "hourly retired digest pruning by retired_at (bounded by retired receipts)",
    ),
];

/// Whether `retention_step` is allowed to `SCAN` `table` for `sql`.
/// Never allows `runtime`, `apply_intents`, `events`, or correlated
/// `media_jobs` scans inside a `media_assets` query.
pub(crate) fn is_allowed_retention_scan(table: &str, sql: &str) -> bool {
    if !RETENTION_SCAN_TABLES
        .iter()
        .any(|(allowed, _)| *allowed == table)
    {
        return false;
    }
    if table == "media_jobs" {
        return sql.contains("FROM media_jobs") && !sql.contains("FROM media_assets");
    }
    true
}

/// Non-tiny query plan exceptions, each with a narrow match on the calling
/// function + SQL fragment + issue kind and a documented one-line reason.
/// Every new entry requires a concrete bound or explicit maintenance scope.
#[derive(Clone, Copy, Debug)]
pub struct QueryPlanException {
    pub database: &'static str,
    pub function: &'static str,
    pub issue: &'static str,
    pub sql_contains: &'static str,
    pub reason: &'static str,
}

pub const QUERY_PLAN_EXCEPTIONS: &[QueryPlanException] = &[
    // --- Indexed-seek small-slice sorts (already use SEARCH ... USING INDEX) ---
    QueryPlanException {
        database: "control.sqlite",
        function: "big_xml_jobs",
        issue: "USE_TEMP_BTREE",
        sql_contains: "big-xml-expand:",
        reason: "seeks active big-xml-expand: queue via PK index, then sorts those few jobs FIFO by rowid",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "incoming_group_refreshes",
        issue: "USE_TEMP_BTREE",
        sql_contains: "incoming-group-pending:",
        reason: "seeks active incoming-group-pending: queue via PK index, then sorts those few jobs FIFO by rowid",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "queued_lookups",
        issue: "USE_TEMP_BTREE",
        sql_contains: "contact-remark-refresh:",
        reason: "seeks active contact/openim refresh prefixes via PK index, then sorts small bounded batch by rowid",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "media_assets",
        issue: "USE_TEMP_BTREE",
        sql_contains: "WHERE message_id=?1 ORDER BY variant,id",
        reason: "seeks 1-3 assets for one message_id via media_assets_message, tie-breaking variant/id in memory",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "pending_media_projections",
        issue: "USE_TEMP_BTREE",
        sql_contains: "FROM media_jobs WHERE kind='send'",
        reason: "seeks media_jobs_queue by terminal send states and merges small pending projection queue",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "unsaved_sticker_sends",
        issue: "USE_TEMP_BTREE",
        sql_contains: "FROM media_jobs WHERE kind='sticker_send'",
        reason: "seeks media_jobs_queue by unfinished end states and sorts the few accepted stickers not saved yet",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "pending_reliable_sync",
        issue: "USE_TEMP_BTREE",
        sql_contains: "stream IN ('contact','openim')",
        reason: "seeks apply_intents_stream by (stream,state='pending') and merges two tiny pending streams",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "pending_sticker_projections",
        issue: "USE_TEMP_BTREE",
        sql_contains: "stream='stickers'",
        reason: "seeks apply_intents_stream by stream='stickers' and sorts small pending sticker batches",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "pending_sticker_pack_projections",
        issue: "USE_TEMP_BTREE",
        sql_contains: "stream='sticker_packs'",
        reason: "seeks apply_intents_stream by stream='sticker_packs' and sorts small pending pack batches",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "recent_message_batches",
        issue: "USE_TEMP_BTREE",
        sql_contains: "FROM apply_intents WHERE stream='message'",
        reason: "seeks apply_intents_stream by stream='message' to read the bounded newest 256 message batches",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "old_blocked_batches_after",
        issue: "USE_TEMP_BTREE",
        sql_contains: "WHERE state='blocked' AND stream='message'",
        reason: "hourly compaction seeks blocked message batches via apply_intents_stream and sorts small slice",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "reusable_sticker_acquisitions_after",
        issue: "USE_TEMP_BTREE",
        sql_contains: "kind='sticker_acquire'",
        reason: "hourly compaction seeks media_jobs_queue by state='available' and partitions sticker packs",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "send_jobs_for_source_release",
        issue: "USE_TEMP_BTREE",
        sql_contains: "FROM media_jobs j WHERE j.kind='send'",
        reason: "hourly upload cleanup seeks non-download media_jobs via media_jobs_queue and sorts by id",
    },
    // --- O(1) unfiltered EXISTS & single-row partial unique index ---
    QueryPlanException {
        database: "control.sqlite",
        function: "pagination_views_exist",
        issue: "SCAN",
        sql_contains: "SELECT EXISTS(SELECT 1 FROM pagination_views)",
        reason: "unfiltered EXISTS stops after reading at most 1 index entry (O(1))",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "protected_state_exists",
        issue: "SCAN",
        sql_contains: "OR EXISTS(SELECT 1 FROM outbox)",
        reason: "short-circuiting EXISTS stops at the first matching row across tables during initial setup",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "unresolved_call",
        issue: "SCAN",
        sql_contains: "FROM call_sessions WHERE state!='ended'",
        reason: "partial unique index one_unresolved_call guarantees at most 1 row where state!='ended'",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "unresolved_call",
        issue: "USE_TEMP_BTREE",
        sql_contains: "FROM call_sessions WHERE state!='ended'",
        reason: "partial unique index one_unresolved_call guarantees at most 1 row to sort",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "recover_call_sessions",
        issue: "SCAN",
        sql_contains: "FROM call_sessions WHERE state!='ended'",
        reason: "startup-only recovery over partial unique index one_unresolved_call and tiny call_actions table",
    },
    // --- Hourly maintenance & startup-only recovery without extra v18 indexes ---
    // Note: `retention_step` `SCAN` exceptions are enforced per-table in
    // `RETENTION_SCAN_TABLES` / `is_allowed_retention_scan` (never allowing
    // `runtime`, `apply_intents`, `events`, or correlated `media_jobs` scans).
    QueryPlanException {
        database: "control.sqlite",
        function: "retention_step",
        issue: "USE_TEMP_BTREE",
        sql_contains: "FROM apply_intents WHERE stream IN",
        reason: "hourly retention_step merges 6 indexed apply_intents_stream seeks in created_at order",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "retention_step",
        issue: "USE_TEMP_BTREE",
        sql_contains: "ROW_NUMBER() OVER",
        reason: "hourly bounded retention_step ROW_NUMBER window over small review/pack slices",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "retention_step",
        issue: "USE_TEMP_BTREE",
        sql_contains: "ORDER BY a.updated_at ASC",
        reason: "hourly LRU eviction sort over bounded sidecar-only media_assets",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "retention_step",
        issue: "USE_TEMP_BTREE",
        sql_contains: "ORDER BY updated_at ASC",
        reason: "hourly bounded retention sort over aged small-table slices",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "retention_step",
        issue: "USE_TEMP_BTREE",
        sql_contains: "ORDER BY created_at ASC",
        reason: "hourly bounded retention sort over aged small-table slices",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "embedded_media_payloads",
        issue: "SCAN",
        sql_contains: "SELECT 'asset' AS family,id FROM media_assets WHERE payload IS NOT NULL",
        reason: "hourly legacy-BLOB externalization check (schema v18 has no partial index on payload IS NOT NULL)",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "embedded_media_payloads",
        issue: "USE_TEMP_BTREE",
        sql_contains: "SELECT 'asset' AS family,id FROM media_assets WHERE payload IS NOT NULL",
        reason: "hourly legacy-BLOB externalization check sorts its small result set by (family,id)",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "sweep_media_files",
        issue: "SCAN",
        sql_contains: "SELECT payload_file FROM media_assets WHERE payload_file IS NOT NULL",
        reason: "hourly orphan-file sweep enumerates referenced payload_file names across bounded media rows",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "count_sweepable_media_files_in",
        issue: "SCAN",
        sql_contains: "SELECT payload_file FROM media_assets WHERE payload_file IS NOT NULL",
        reason: "offline read-only trim preview enumerates referenced payload_file names on its temp copy to count sweepable files",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "recover_interrupted_operations",
        issue: "SCAN",
        sql_contains: "FROM operations WHERE kind IN ('login','metadata','sync','media-writeback')",
        reason: "startup-only crash recovery over operations (no state index in schema v18; pruned after 7d)",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "native_profile_creation_receipt",
        issue: "SCAN",
        sql_contains: "WHERE key='native-profile-origin'",
        reason: "short-circuits on runtime PK lookup; fallback login-op check stops on first row",
    },
    // --- User-initiated action / recall tables (not driven by incoming traffic; no state index in schema v18) ---
    QueryPlanException {
        database: "control.sqlite",
        function: "queued_sends",
        issue: "SCAN",
        sql_contains: "FROM outbox WHERE state='queued'",
        reason: "outbox holds only own outgoing text sends (90d retention; no state index in schema v18)",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "queued_sends",
        issue: "USE_TEMP_BTREE",
        sql_contains: "FROM outbox WHERE state='queued'",
        reason: "sorts own queued text sends FIFO by created_at,id",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "pending_text_projections",
        issue: "SCAN",
        sql_contains: "FROM outbox WHERE state='accepted'",
        reason: "outbox holds only own outgoing text sends (90d retention; no state index in schema v18)",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "pending_text_projections",
        issue: "USE_TEMP_BTREE",
        sql_contains: "FROM outbox WHERE state='accepted'",
        reason: "sorts own unprojected text sends FIFO by created_at,id",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "recover_uncertain_sends",
        issue: "SCAN",
        sql_contains: "FROM outbox WHERE state='submitting'",
        reason: "startup-only crash recovery over own outgoing text sends",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "recover_uncertain_sends",
        issue: "USE_TEMP_BTREE",
        sql_contains: "FROM outbox WHERE state='submitting'",
        reason: "startup-only crash recovery sorts own submitting text sends",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "stage_cursor_projection",
        issue: "SCAN",
        sql_contains: "FROM message_recalls WHERE projection_state='pending'",
        reason: "message_recalls and outgoing_recalls hold only recalled messages (no state index in schema v18)",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "finish_cursor_projection",
        issue: "SCAN",
        sql_contains: "FROM message_recalls WHERE projection_state='pending'",
        reason: "message_recalls and outgoing_recalls hold only recalled messages (no state index in schema v18)",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "pending_recall_projections",
        issue: "SCAN",
        sql_contains: "FROM message_recalls WHERE projection_state='pending'",
        reason: "message_recalls holds only recalled messages (no projection_state index in schema v18)",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "pending_recall_markers",
        issue: "SCAN",
        sql_contains: "FROM message_recalls WHERE projection_state='pending'",
        reason: "message_recalls holds only recalled messages (no projection_state index in schema v18)",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "pending_message_recalls",
        issue: "SCAN",
        sql_contains: "FROM outgoing_recalls WHERE phase IN",
        reason: "outgoing_recalls holds only own outgoing recalls (no phase index in schema v18)",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "accepted_message_recalls",
        issue: "SCAN",
        sql_contains: "FROM outgoing_recalls r JOIN operations o",
        reason: "outgoing_recalls holds only own outgoing recalls; joins operations by PK",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "recover_message_recalls",
        issue: "SCAN",
        sql_contains: "FROM outgoing_recalls WHERE phase IN",
        reason: "startup-only crash recovery over own outgoing recalls",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "projecting_group_mutations",
        issue: "SCAN",
        sql_contains: "FROM group_mutations WHERE",
        reason: "group_mutations holds only own group edits (no phase index in schema v18)",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "recover_group_mutations",
        issue: "SCAN",
        sql_contains: "FROM group_mutations WHERE phase IN",
        reason: "startup-only crash recovery over own group edits",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "projecting_contact_mutations",
        issue: "SCAN",
        sql_contains: "FROM contact_mutations WHERE",
        reason: "contact_mutations holds only own contact edits (no phase index in schema v18)",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "pending_contact_relationships",
        issue: "SCAN",
        sql_contains: "FROM contact_mutations WHERE",
        reason: "contact_mutations holds only own contact edits (no phase index in schema v18)",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "recover_contact_mutations",
        issue: "SCAN",
        sql_contains: "FROM contact_mutations WHERE phase IN",
        reason: "startup-only crash recovery over own contact edits",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "projecting_message_forwards",
        issue: "SCAN",
        sql_contains: "FROM message_forwards WHERE",
        reason: "message_forwards holds only own message forwards (no phase index in schema v18)",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "recover_message_forwards",
        issue: "SCAN",
        sql_contains: "FROM message_forwards WHERE phase IN",
        reason: "startup-only crash recovery over own message forwards",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "recorded_moment_comment_ids",
        issue: "SCAN",
        sql_contains: "FROM moment_comments c CROSS JOIN operations o",
        reason: "drives from tiny 7-day moment_comments table via CROSS JOIN and seeks operations by PK",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "recover_moment_comments",
        issue: "SCAN",
        sql_contains: "FROM moment_comments WHERE phase IN",
        reason: "startup-only crash recovery over own 7-day Moments comments",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "unfinished_moment_posts",
        issue: "SCAN",
        sql_contains: "FROM moment_posts m JOIN operations o",
        reason: "moment_posts holds only own Moments posts; joins operations by PK",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "unfinished_moment_posts",
        issue: "USE_TEMP_BTREE",
        sql_contains: "FROM moment_posts m JOIN operations o",
        reason: "sorts tiny list of own unfinished Moments posts",
    },
    QueryPlanException {
        database: "control.sqlite",
        function: "moment_post_sources_for_release",
        issue: "SCAN",
        sql_contains: "FROM moment_posts m JOIN operations o",
        reason: "hourly upload cleanup over own Moments posts; joins operations by PK",
    },
];
