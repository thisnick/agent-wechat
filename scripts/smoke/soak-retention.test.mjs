import assert from "node:assert/strict";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { formatUnknownFamilies, queryScanFindings, retentionFindings, runtimeFamilyName } from "./soak-retention.mjs";

function emptyAudit(overrides = {}) {
  return {
    unknownRows: 0,
    unknownSamples: [],
    unknownByFamily: {},
    families: {},
    storage: { tables: [], runtimeFamilies: [], skippedControls: [], retiredKeys: 0 },
    tableBreakdown: { mediaAssets: [], mediaJobs: [], operations: [] },
    ...overrides,
  };
}

test("runtimeFamilyName matches wx store usage runtimeFamilies grouping", () => {
  assert.equal(runtimeFamilyName("event:thread-fold:op-123:1"), "event:thread-fold");
  assert.equal(runtimeFamilyName("event:openim-contact:projected:b:0"), "event:openim-contact");
  assert.equal(runtimeFamilyName("projected:<…>"), "projected");
  assert.equal(runtimeFamilyName("desired"), "desired");
});

test("retentionFindings reports unregistered runtime families, download jobs, and media assets with writers", () => {
  const leaky = emptyAudit({
    unknownRows: 4,
    unknownByFamily: {
      "event:thread-fold": { rows: 4, bytes: 200, sample: "event:thread-fold:op-1:1" },
    },
    families: {
      "skipped-control:<…>": { rows: 48, bytes: 12000, growth: "archive", retention: "Keep" },
      "sync-control:<…>": { rows: 48, bytes: 10000, growth: "perTraffic", retention: "Remove(7)" },
    },
    storage: {
      tables: [
        { name: "media_assets", rows: 16, bytes: 20000 },
        { name: "media_jobs", rows: 16, bytes: 2000 },
      ],
      runtimeFamilies: [],
      skippedControls: [
        {
          commandId: 5,
          messageType: 51,
          classification: "status_notification",
          operationIds: "[2]",
          commands: 48,
          batches: 16,
        },
      ],
      retiredKeys: 0,
    },
    tableBreakdown: {
      mediaAssets: [
        { kind: "image", variant: "original", state: "available", storage: "profile", officialWriteback: "complete", hasMessage: true, rows: 10, bytes: 14000 },
        { kind: "sticker", variant: "original", state: "available", storage: "file", officialWriteback: "unsupported", hasMessage: true, rows: 6, bytes: 6000 },
      ],
      mediaJobs: [{ kind: "download", state: "available", rows: 16, bytes: 2000 }],
      operations: [{ kind: "metadata", state: "succeeded", rows: 8, bytes: 800 }],
    },
  });
  const findings = retentionFindings(
    [
      { days: 0, finished: true, steps: 1, audit: leaky },
      { days: 9, finished: true, steps: 1, audit: leaky },
      { days: 35, finished: true, steps: 1, audit: leaky },
    ],
    { sidecarOnlyMedia: 6, operations: 20 },
  );
  assert.ok(findings.some((f) => f.includes("event:thread-fold") && f.includes("groups.rs")));
  assert.ok(findings.some((f) => f.includes("table 'media_jobs'") && f.includes("media.rs")));
  assert.ok(findings.some((f) => f.includes("table 'media_assets'") && f.includes("media_listing.rs")));
  assert.ok(findings.some((f) => f.includes("skipped-control") && f.includes("sync_projection.rs")));
  assert.ok(findings.some((f) => f.includes("table 'operations'") && f.includes("operations.rs")));
});

test("retentionFindings passes on a clean aged store", () => {
  const clean9 = emptyAudit({
    storage: { tables: [{ name: "media_assets", rows: 2, bytes: 2400 }], runtimeFamilies: [], skippedControls: [], retiredKeys: 0 },
    tableBreakdown: {
      mediaAssets: [
        { kind: "sticker", variant: "original", state: "available", storage: "file", officialWriteback: "unsupported", hasMessage: true, rows: 2, bytes: 2400 },
      ],
      mediaJobs: [],
      operations: [],
    },
  });
  const clean35 = emptyAudit();
  const clean370 = emptyAudit({
    tableBreakdown: { mediaAssets: [], mediaJobs: [], operations: [{ kind: "login", state: "succeeded", rows: 1, bytes: 800 }] },
  });
  assert.deepEqual(
    retentionFindings(
      [
        { days: 0, finished: true, steps: 1, audit: clean9 },
        { days: 2, finished: true, steps: 1, audit: clean9 },
        { days: 9, finished: true, steps: 1, audit: clean9 },
        { days: 35, finished: true, steps: 1, audit: clean35 },
        { days: 95, finished: true, steps: 1, audit: clean35 },
        { days: 370, finished: true, steps: 1, audit: clean370 },
      ],
      { sidecarOnlyMedia: 2, operations: 20 },
    ),
    [],
  );
});

test("formatUnknownFamilies names family and writer", () => {
  const lines = formatUnknownFamilies({
    unknownByFamily: { "event:thread-fold": { rows: 2, bytes: 100, sample: "event:thread-fold:op:1" } },
  });
  assert.equal(lines.length, 1);
  assert.match(lines[0], /event:thread-fold/);
  assert.match(lines[0], /groups\.rs/);
});

test("queryScanFindings flags unallowlisted full scans and any autoindex rows with caller", async () => {
  const fixtureRoot = await mkdtemp(join(tmpdir(), "soak-retention-"));
  try {
    const srcDir = join(fixtureRoot, "crates/wechat-store/src");
    await mkdir(srcDir, { recursive: true });
    await writeFile(join(srcDir, "operations.rs"), "pub fn runtime_prefix() {\n  query();\n}\npub fn queued_sends() {\n  query();\n}\n");
    const runtimePrefixLabel = "control.sqlite from crates/wechat-store/src/operations.rs:2:3";
    const queuedSendsLabel = "control.sqlite from crates/wechat-store/src/operations.rs:5:3";
    const findings = queryScanFindings(
      {
        store: {
          statements: [
            { label: runtimePrefixLabel, count: 2 },
            { label: queuedSendsLabel, count: 1 },
          ],
          queries: {
            fullscanSteps: [
              { label: runtimePrefixLabel, count: 400_000 },
              { label: queuedSendsLabel, count: 4 },
            ],
            autoindexRows: [{ label: runtimePrefixLabel, count: 12 }],
          },
        },
      },
      fixtureRoot,
    );
    assert.equal(findings.length, 2, JSON.stringify(findings));
    assert.match(findings[0], /AUTOINDEX.*runtime_prefix.*12/);
    assert.match(findings[1], /FULLSCAN_STEP.*runtime_prefix.*400000/);
  } finally {
    await rm(fixtureRoot, { recursive: true, force: true });
  }
});
