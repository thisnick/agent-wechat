// Count-based retention assertions for scripts/smoke/soak.mjs.
//
// Validates that after simulated retention passes (+0d, +2d, +9d, +35d, +95d,
// +370d) on the stopped simulator store, every `runtime` key family (using the
// `runtimeFamilies` naming from `wx store usage`) and every sidecar table
// (`media_assets`, `media_jobs`, `apply_intents`, `operations`, `outbox`,
// `group_mutations`, `moment_comments`, `moment_posts`, `retired_keys`) stay
// within bounds derived from the soak workload rather than wall-clock time.
// Every finding names the offending table or runtime family and the code that
// writes it.

import * as counted from "./soak-counts.mjs";

export const RETENTION_ADVANCE_DAYS = [0, 1, 3, 9, 35, 95, 370];

// Workload-independent caps enforced by wechat-store retention.
export const RETENTION_LIMITS = {
  recentMessageBatches: 256,
  skippedControlPerForm: 32,
  skippedControlTotal: 512,
  sidecarMediaMaxCount: 1000,
  eventLimit: 10_000,
};

// Post-projection intra-batch/contact phase markers shortened to 1 day.
const PHASE_MARKER_FAMILIES = new Set([
  "apply-origin",
  "blocked-control",
  "contact-fields",
  "contact-mute",
  "contact-pin",
  "contact-notifications",
  "contact-pinning",
  "contact-pinning-time",
  "contact-privacy-observation",
  "partial-thread-entry-read",
  "partial-thread-exit-read",
  "friend-message-stage",
  "friend-attention-stage",
  "openim-flag-change",
]);

const TERMINAL_DOWNLOAD_STATES = new Set(["available", "failed", "cancelled", "expired", "unsupported"]);
const IDLE_OR_FAILED_ASSET_STATES = new Set(["pending", "expired", "failed", "cancelled", "unsupported"]);
const KEYLESS_OPERATION_KINDS = new Set(["sync", "metadata", "media-writeback"]);

const RUNTIME_WRITERS = {
  "event:thread-fold": "crates/wechat-core/src/groups.rs (project_group_mutation / GroupMutation::Fold)",
  "event:openim-contact": "crates/wechat-core/src/openim_projection.rs (project_openim_contact)",
  "event:thread-openim": "crates/wechat-core/src/openim_projection.rs (project_openim_thread)",
  "openim-flag-change": "crates/wechat-core/src/openim_projection.rs (set_openim_flag_change)",
  projected: "crates/wechat-core/src/sync_commands.rs (apply_sync_command)",
  "apply-origin": "crates/wechat-store/src/operations.rs (stage_sync_if_new)",
  "event:message": "crates/wechat-core/src/message_commit.rs (commit_message)",
  "job-event": "crates/wechat-store/src/media.rs (job_event)",
  "incoming-group-receipt": "crates/wechat-core/src/incoming_groups.rs (sealed_receipt)",
  "incoming-group-superseded": "crates/wechat-core/src/incoming_groups.rs (apply_incoming_groups)",
  "incoming-group-done": "crates/wechat-core/src/incoming_groups.rs (finish_incoming_group)",
  "incoming-group-held": "crates/wechat-core/src/incoming_groups.rs (apply_incoming_groups)",
  "incoming-group-pending": "crates/wechat-core/src/incoming_groups.rs (queue_incoming_group)",
  "metadata-wire": "crates/wechat-core/src/metadata.rs (retain_contact_wire)",
  "skipped-control": "crates/wechat-core/src/sync_projection.rs (record_skipped_control)",
  "sync-control": "crates/wechat-core/src/sync_projection.rs (retain_sync_control)",
  "favorite-skipped": "crates/wechat-core/src/favorites.rs (record_skipped_favorite)",
  "sticker-send": "crates/wechat-core/src/sticker_send.rs",
  "contact-notifications": "crates/wechat-core/src/metadata.rs (project_contact_notifications)",
  "contact-pinning": "crates/wechat-core/src/metadata.rs (project_contact_pinning)",
  "contact-pinning-time": "crates/wechat-core/src/metadata.rs (project_contact_pinning)",
  "contact-privacy-observation": "crates/wechat-core/src/metadata.rs (project_contact_privacy)",
  "contact-fields": "crates/wechat-core/src/sync_commands.rs (project_contact_record)",
  "contact-mute": "crates/wechat-core/src/sync_commands.rs (project_contact_record)",
  "contact-pin": "crates/wechat-core/src/sync_commands.rs (project_contact_record)",
  "event:thread-pin": "crates/wechat-core/src/groups.rs (project_group_mutation)",
  "event:group-mutation": "crates/wechat-core/src/groups.rs (project_group_mutation)",
  "event:group-fields": "crates/wechat-core/src/incoming_groups.rs",
  "event:group-refreshed": "crates/wechat-core/src/incoming_groups.rs",
  "event:contact": "crates/wechat-core/src/sync_commands.rs",
};

const TABLE_WRITERS = {
  media_assets:
    "crates/wechat-core/src/media_listing.rs (list_planned_asset) & media_auto.rs (queue_received_media); pruned by crates/wechat-store/src/retention_steps.rs",
  media_jobs: "crates/wechat-core/src/media.rs (start_media_transfer_owned / send_media); pruned by crates/wechat-store/src/retention_steps.rs",
  apply_intents: "crates/wechat-store/src/operations.rs (stage_sync_if_new); pruned by crates/wechat-store/src/retention_steps.rs",
  operations: "crates/wechat-store/src/operations.rs (create_operation); pruned by crates/wechat-store/src/retention_steps.rs",
  outbox: "crates/wechat-store/src/outbox.rs; pruned by crates/wechat-store/src/retention_steps.rs",
  group_mutations: "crates/wechat-store/src/group_mutations.rs; pruned by crates/wechat-store/src/retention_steps.rs",
  contact_mutations: "crates/wechat-store/src/contact_mutations.rs; pruned by crates/wechat-store/src/retention_steps.rs",
  message_forwards: "crates/wechat-store/src/message_forwards.rs; pruned by crates/wechat-store/src/retention_steps.rs",
  moment_comments: "crates/wechat-store/src/moment_comments.rs; pruned by crates/wechat-store/src/retention_steps.rs",
  moment_posts: "crates/wechat-store/src/moment_posts.rs; pruned by crates/wechat-store/src/retention_steps.rs",
  outgoing_recalls: "crates/wechat-store/src/outgoing_recall.rs; pruned by crates/wechat-store/src/retention_steps.rs",
  events: "crates/wechat-store/src/operations.rs (append_event / trim_events)",
  retired_keys: "crates/wechat-store/src/retention.rs (retire)",
};

export function runtimeFamilyName(pattern) {
  if (pattern.startsWith("event:")) {
    const rest = pattern.slice("event:".length);
    const head = rest.split(":")[0];
    return `event:${head}`;
  }
  return pattern.split(":")[0];
}

export function writerForRuntimeFamily(family) {
  return (
    RUNTIME_WRITERS[family] ??
    `unmapped runtime family '${family}' (register in crates/wechat-store/src/runtime_keys.rs and locate writer via git grep "${family}:")`
  );
}

export function formatUnknownFamilies(store) {
  const byFamily = store.unknownByFamily ?? {};
  const entries = Object.entries(byFamily);
  if (entries.length === 0) {
    return (store.unknownSamples ?? []).map(
      (sample) =>
        `runtime family '${runtimeFamilyName(sample)}': unregistered key sample=${sample} — writer: ${writerForRuntimeFamily(runtimeFamilyName(sample))}`,
    );
  }
  return entries.map(
    ([family, info]) =>
      `runtime family '${family}': ${info.rows} unregistered rows (${info.bytes} B, sample=${info.sample}) — writer: ${writerForRuntimeFamily(family)}`,
  );
}

function tableRows(audit, name) {
  const entry = (audit.storage?.tables ?? []).find((t) => t.name === name);
  return entry?.rows ?? 0;
}

function runtimeFamilyRows(audit, familyName) {
  let total = 0;
  for (const [pattern, info] of Object.entries(audit.families ?? {})) {
    if (runtimeFamilyName(pattern) === familyName) total += info.rows;
  }
  total += audit.unknownByFamily?.[familyName]?.rows ?? 0;
  return total;
}

function checkTableZero(findings, stage, audit, table) {
  const rows = tableRows(audit, table);
  if (rows > 0) {
    findings.push(`${stage} table '${table}': ${rows} rows > bound 0 — writer: ${TABLE_WRITERS[table]}`);
  }
}

function checkUnknownRuntime(findings, stage, audit) {
  if ((audit.unknownRows ?? 0) > 0) {
    for (const line of formatUnknownFamilies(audit)) {
      findings.push(`${stage} ${line}`);
    }
  }
}

function checkSkippedControlCap(findings, stage, audit) {
  const skippedForms = audit.storage?.skippedControls ?? [];
  for (const form of skippedForms) {
    if (form.commands > RETENTION_LIMITS.skippedControlPerForm) {
      findings.push(
        `${stage} runtime family 'skipped-control': form (cmd=${form.commandId}, type=${form.messageType}, class=${form.classification}, ops=${form.operationIds}) has ${form.commands} rows > per-form bound ${RETENTION_LIMITS.skippedControlPerForm} — writer: ${writerForRuntimeFamily("skipped-control")}`,
      );
    }
  }
  const skippedTotal = runtimeFamilyRows(audit, "skipped-control");
  if (skippedTotal > RETENTION_LIMITS.skippedControlTotal) {
    findings.push(
      `${stage} runtime family 'skipped-control': ${skippedTotal} rows > total bound ${RETENTION_LIMITS.skippedControlTotal} — writer: ${writerForRuntimeFamily("skipped-control")}`,
    );
  }
}

function checkDay2(findings, audit, days) {
  const stage = `[+${days}d]`;
  checkUnknownRuntime(findings, stage, audit);
  for (const family of PHASE_MARKER_FAMILIES) {
    const rows = runtimeFamilyRows(audit, family);
    if (rows > 0) {
      findings.push(`${stage} runtime family '${family}': ${rows} post-projection phase rows > bound 0 — writer: ${writerForRuntimeFamily(family)}`);
    }
  }
}

function checkDay9(findings, audit, workload) {
  const stage = "[+9d]";
  checkUnknownRuntime(findings, stage, audit);
  checkSkippedControlCap(findings, stage, audit);
  const keptSyncControls = runtimeFamilyRows(audit, "skipped-control") + runtimeFamilyRows(audit, "recall-control");
  for (const [pattern, info] of Object.entries(audit.families ?? {})) {
    const family = runtimeFamilyName(pattern);
    if (info.rows === 0) continue;
    if (info.retention === "Remove(1)" || info.retention === "Remove(7)") {
      const bound = family === "sync-control" ? keptSyncControls : 0;
      if (info.rows > bound) {
        findings.push(
          `${stage} runtime family '${family}' (${pattern}, ${info.retention}): ${info.rows} rows > bound ${bound} — writer: ${writerForRuntimeFamily(family)}`,
        );
      }
    }
  }
  for (const bucket of audit.tableBreakdown?.mediaJobs ?? []) {
    if (bucket.kind === "download" && TERMINAL_DOWNLOAD_STATES.has(bucket.state) && bucket.rows > 0) {
      findings.push(
        `${stage} table 'media_jobs' (${bucket.kind}/${bucket.state}): ${bucket.rows} rows (${bucket.bytes} B) > bound 0 — writer: ${TABLE_WRITERS.media_jobs}`,
      );
    }
  }
  for (const bucket of audit.tableBreakdown?.mediaAssets ?? []) {
    if (!bucket.hasMessage || bucket.rows === 0) continue;
    const isProfileBacked = bucket.storage === "profile";
    const isByteLess = bucket.storage === "none" && IDLE_OR_FAILED_ASSET_STATES.has(bucket.state);
    if (isProfileBacked || isByteLess) {
      findings.push(
        `${stage} table 'media_assets' (${bucket.kind}/${bucket.variant}/${bucket.state}/${bucket.storage}): ${bucket.rows} rows (${bucket.bytes} B) > bound 0 — writer: ${TABLE_WRITERS.media_assets}`,
      );
    }
  }
  const sidecarAssets = (audit.tableBreakdown?.mediaAssets ?? [])
    .filter((b) => b.hasMessage && b.storage === "file" && b.officialWriteback === "unsupported")
    .reduce((sum, b) => sum + b.rows, 0);
  const sidecarBound = Math.min(workload.sidecarOnlyMedia ?? 0, RETENTION_LIMITS.sidecarMediaMaxCount);
  if (sidecarAssets > sidecarBound) {
    findings.push(
      `${stage} table 'media_assets' (sidecar-only payload_file): ${sidecarAssets} rows > workload bound ${sidecarBound} — writer: ${TABLE_WRITERS.media_assets}`,
    );
  }
  const intents = tableRows(audit, "apply_intents");
  // Message and Moments streams each keep up to RECENT_MESSAGE_BATCHES.
  const intentBound = RETENTION_LIMITS.recentMessageBatches * 2;
  if (intents > intentBound) {
    findings.push(`${stage} table 'apply_intents': ${intents} rows > bound ${intentBound} — writer: ${TABLE_WRITERS.apply_intents}`);
  }
  for (const bucket of audit.tableBreakdown?.operations ?? []) {
    if (KEYLESS_OPERATION_KINDS.has(bucket.kind) && bucket.rows > 0) {
      findings.push(`${stage} table 'operations' (${bucket.kind}/${bucket.state}): ${bucket.rows} rows > bound 0 — writer: ${TABLE_WRITERS.operations}`);
    }
  }
  checkTableZero(findings, stage, audit, "moment_comments");
  const events = tableRows(audit, "events");
  if (events > RETENTION_LIMITS.eventLimit) {
    findings.push(`${stage} table 'events': ${events} rows > bound ${RETENTION_LIMITS.eventLimit} — writer: ${TABLE_WRITERS.events}`);
  }
}

function checkDay35(findings, audit) {
  const stage = "[+35d]";
  checkUnknownRuntime(findings, stage, audit);
  const skippedRows = runtimeFamilyRows(audit, "skipped-control");
  if (skippedRows > 0) {
    findings.push(
      `${stage} runtime family 'skipped-control': ${skippedRows} rows > bound 0 (past 30-day archive cap) — writer: ${writerForRuntimeFamily("skipped-control")}`,
    );
  }
  const favSkipped = runtimeFamilyRows(audit, "favorite-skipped");
  if (favSkipped > 0) {
    findings.push(
      `${stage} runtime family 'favorite-skipped': ${favSkipped} rows > bound 0 (past 30-day archive cap) — writer: ${writerForRuntimeFamily("favorite-skipped")}`,
    );
  }
  const recallControls = runtimeFamilyRows(audit, "recall-control");
  const syncControls = runtimeFamilyRows(audit, "sync-control");
  if (syncControls > recallControls) {
    findings.push(
      `${stage} runtime family 'sync-control': ${syncControls} rows > recall-control bound ${recallControls} — writer: ${writerForRuntimeFamily("sync-control")}`,
    );
  }
  for (const [pattern, info] of Object.entries(audit.families ?? {})) {
    const family = runtimeFamilyName(pattern);
    if (info.rows === 0) continue;
    if (info.retention.startsWith("Remove(") || info.retention.startsWith("Retire(")) {
      const bound = family === "sync-control" ? recallControls : 0;
      if (info.rows > bound) {
        findings.push(
          `${stage} runtime family '${family}' (${pattern}, ${info.retention}): ${info.rows} rows > bound ${bound} — writer: ${writerForRuntimeFamily(family)}`,
        );
      }
    }
  }
  for (const bucket of audit.tableBreakdown?.mediaAssets ?? []) {
    if (bucket.hasMessage && bucket.rows > 0) {
      findings.push(
        `${stage} table 'media_assets' (${bucket.kind}/${bucket.variant}/${bucket.state}/${bucket.storage}): ${bucket.rows} rows (${bucket.bytes} B) > bound 0 (past 30-day sidecar cache cap) — writer: ${TABLE_WRITERS.media_assets}`,
      );
    }
  }
}

function checkDay95(findings, audit) {
  const stage = "[+95d]";
  checkTableZero(findings, stage, audit, "outbox");
  checkTableZero(findings, stage, audit, "message_forwards");
  checkTableZero(findings, stage, audit, "moment_posts");
  for (const bucket of audit.tableBreakdown?.mediaJobs ?? []) {
    if (bucket.kind === "send" && bucket.rows > 0) {
      findings.push(`${stage} table 'media_jobs' (${bucket.kind}/${bucket.state}): ${bucket.rows} rows > bound 0 — writer: ${TABLE_WRITERS.media_jobs}`);
    }
  }
  for (const [pattern, info] of Object.entries(audit.families ?? {})) {
    const family = runtimeFamilyName(pattern);
    if (info.growth === "otherCleanup" && family !== "retention-day" && info.rows > 0) {
      findings.push(`${stage} runtime family '${family}' (${pattern}): ${info.rows} rows > bound 0 — writer: ${writerForRuntimeFamily(family)}`);
    }
  }
}

function checkDay370(findings, audit, workload) {
  const stage = "[+370d]";
  checkUnknownRuntime(findings, stage, audit);
  checkTableZero(findings, stage, audit, "group_mutations");
  checkTableZero(findings, stage, audit, "contact_mutations");
  checkTableZero(findings, stage, audit, "outgoing_recalls");
  for (const bucket of audit.tableBreakdown?.operations ?? []) {
    if (bucket.kind === "login") {
      if (bucket.rows > 1) {
        findings.push(`${stage} table 'operations' (login): ${bucket.rows} rows > bound 1 — writer: ${TABLE_WRITERS.operations}`);
      }
    } else if (bucket.rows > 0) {
      findings.push(`${stage} table 'operations' (${bucket.kind}/${bucket.state}): ${bucket.rows} rows > bound 0 — writer: ${TABLE_WRITERS.operations}`);
    }
  }
  // Download jobs and recreatable message assets must not inflate retired_keys.
  const retired = audit.storage?.retiredKeys ?? 0;
  const maxRetiredFromWorkload =
    (workload.operations ?? 0) * 3 + (workload.sends ?? 0) * 3 + (workload.pins ?? 0) * 3 + (workload.folds ?? 0) * 3 + (workload.mutes ?? 0) * 3 + 64;
  if (retired > maxRetiredFromWorkload) {
    findings.push(`${stage} table 'retired_keys': ${retired} rows > workload bound ${maxRetiredFromWorkload} — writer: ${TABLE_WRITERS.retired_keys}`);
  }
}

/**
 * Checks every retention pass returned by `wx-dev retain` against count-based
 * bounds derived from `workload`. Returns an array of failure descriptions
 * naming each offending table or `runtimeFamilies` prefix and its writer.
 */
export function retentionFindings(passes, workload = {}) {
  const findings = [];
  const byDay = new Map();
  for (const pass of passes) {
    if (!pass.finished) {
      findings.push(`[+${pass.days}d] retention did not finish within step cap (${pass.steps} steps)`);
    }
    byDay.set(pass.days, pass.audit);
  }
  if (byDay.has(0)) checkSkippedControlCap(findings, "[+0d]", byDay.get(0));
  if (byDay.has(3)) checkDay2(findings, byDay.get(3), 3);
  else if (byDay.has(2)) checkDay2(findings, byDay.get(2), 2);
  if (byDay.has(9)) checkDay9(findings, byDay.get(9), workload);
  if (byDay.has(35)) checkDay35(findings, byDay.get(35));
  if (byDay.has(95)) checkDay95(findings, byDay.get(95));
  if (byDay.has(370)) checkDay370(findings, byDay.get(370), workload);
  return findings;
}

// Per-caller fullscan_step allowance for tiny registry tables (accounts /
// access_tokens / account_settings / metadata) — bounded by a tiny multiple
// of statement count so even registry tables cannot regress unboundedly.
const TINY_REGISTRY_STEPS_PER_STATEMENT = 32;

// Explicitly allowlisted control.sqlite callers for fullscanSteps on the
// 200k-row large-store soak: only user-initiated action/mutation tables
// (`outbox`, `group_mutations`, `contact_mutations`, `outgoing_recalls`,
// `message_forwards`, `moment_posts`, `moment_comments`) that are not driven by
// incoming traffic and lack secondary state indexes in schema v18, matching
// `query_plan_allowlist.rs`. Every big table (`runtime`, `apply_intents`,
// `media_assets`, `media_jobs`, `media_sources`, `operations`, `events`) has
// bound 0.
const ALLOWED_CONTROL_FULLSCAN_FUNCTIONS = new Map([
  ["queued_sends", 64],
  ["pending_text_projections", 64],
  ["pending_outbox", 64],
  ["projecting_group_mutations", 64],
  ["pending_contact_mutations", 64],
  ["pending_recalls", 64],
  ["pending_forwards", 64],
  ["recorded_moment_comment_ids", 64],
  ["unfinished_moment_posts", 64],
  ["save_pagination_view", 64],
]);

/**
 * Checks SQLite `FULLSCAN_STEP` and `AUTOINDEX` counters from a large-store
 * soak phase. Every finding names the Rust caller function, source label, and
 * observed count.
 */
export function queryScanFindings(delta, nativeRoot) {
  const findings = [];
  const queries = delta?.store?.queries ?? { fullscanSteps: [], autoindexRows: [] };
  const statementsByLabel = new Map((delta?.store?.statements ?? []).map((entry) => [entry.label, entry.count]));

  for (const entry of queries.autoindexRows ?? []) {
    if (entry.count > 0) {
      const fnName = counted.functionOf(entry.label, nativeRoot) ?? "unknown";
      findings.push(`SQLite AUTOINDEX in ${fnName} (${entry.label}): ${entry.count} rows (bound 0)`);
    }
  }

  for (const entry of queries.fullscanSteps ?? []) {
    if (entry.count <= 0) continue;
    const fnName = counted.functionOf(entry.label, nativeRoot) ?? "unknown";
    const stmts = Math.max(1, statementsByLabel.get(entry.label) ?? 1);
    if (entry.label.startsWith("registry.sqlite")) {
      const bound = stmts * TINY_REGISTRY_STEPS_PER_STATEMENT;
      if (entry.count > bound) {
        findings.push(
          `SQLite FULLSCAN_STEP on registry.sqlite in ${fnName} (${entry.label}): ${entry.count} steps across ${stmts} statements (bound ${bound})`,
        );
      }
      continue;
    }
    const maxPerStmt = ALLOWED_CONTROL_FULLSCAN_FUNCTIONS.get(fnName);
    if (maxPerStmt === undefined) {
      findings.push(
        `SQLite FULLSCAN_STEP on control.sqlite in ${fnName} (${entry.label}): ${entry.count} steps across ${stmts} statements (bound 0 — missing index or unallowlisted scan)`,
      );
    } else if (entry.count > stmts * maxPerStmt) {
      findings.push(
        `SQLite FULLSCAN_STEP on control.sqlite in ${fnName} (${entry.label}): ${entry.count} steps across ${stmts} statements (bound ${stmts * maxPerStmt})`,
      );
    }
  }

  return findings;
}
