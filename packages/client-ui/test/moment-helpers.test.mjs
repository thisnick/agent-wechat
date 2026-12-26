import assert from "node:assert/strict";
import test from "node:test";
import { NativeApiError } from "@agent-wechat/shared";
import { isMomentNotFoundError, isRetryableMediaError, momentCodeMessage, momentErrorMessage } from "../src/moments/moment-errors.ts";
import {
  combineAlbumMoments,
  formatLikesSummary,
  formatMomentDetailTime,
  formatMomentDuration,
  formatMomentLocation,
  formatMomentTime,
  groupMomentsByMonth,
  momentUnixSeconds,
  photoCollageLayout,
  resolveMomentAuthor,
  safeMomentShareTarget,
  shouldCollapseCopy,
} from "../src/moments/moment-helpers.ts";

test("typed Moments error code mapping never branches on error message text", () => {
  const certErr = new NativeApiError(502, "moments_media_certificate_mismatch", true);
  assert.match(momentErrorMessage(certErr), /security check/i);
  assert.equal(isRetryableMediaError(certErr), true);

  const notFound = new NativeApiError(404, "moment_not_found", false);
  assert.equal(isMomentNotFoundError(notFound), true);
  assert.equal(isRetryableMediaError(notFound), false);

  const replyBlocked = new NativeApiError(403, "moment_reply_not_allowed", false);
  assert.match(momentErrorMessage(replyBlocked), /mutual friends/i);

  const notOffered = new NativeApiError(404, "moment_media_full_not_offered", false);
  assert.equal(isRetryableMediaError(notOffered), false);

  assert.match(momentCodeMessage("moments_media_download_failed") ?? "", /download/i);
  assert.equal(momentCodeMessage("unrecognized_code"), null);
});

test("momentUnixSeconds normalizes bigint, number, and numeric string timestamps", () => {
  assert.equal(momentUnixSeconds(1700000000n), 1700000000);
  assert.equal(momentUnixSeconds(1700000000), 1700000000);
  assert.equal(momentUnixSeconds("1700000000"), 1700000000);
  assert.equal(momentUnixSeconds(null), 0);
});

test("resolveMomentAuthor prefers saved contact displayName, then own alias, then fallback", () => {
  const contacts = [{ id: "sim_mei", username: "sim_mei", displayName: "Mei Chen" }];
  assert.equal(resolveMomentAuthor("sim_mei", "Raw Mei", contacts), "Mei Chen");
  assert.equal(resolveMomentAuthor("sim_personal", "sim_personal", contacts, { id: "personal", alias: "Personal", ownUsername: "sim_personal" }), "Personal");
  assert.equal(resolveMomentAuthor("wxid_other", "Other Person", contacts), "Other Person");
  assert.equal(resolveMomentAuthor("wxid_bare", "", contacts), "wxid_bare");
});

test("relative time, detail time, duration, location, and likes formatting", () => {
  const nowMs = Date.parse("2023-11-14T22:30:00Z");
  const nowSec = Math.floor(nowMs / 1000);
  assert.equal(formatMomentTime(nowSec - 20, nowMs), "Just now");
  assert.equal(formatMomentTime(nowSec - 300, nowMs), "5m ago");
  assert.equal(formatMomentTime(nowSec - 7200, nowMs), "2h ago");
  assert.equal(formatMomentTime(nowSec - 86_400, nowMs), "Yesterday");
  assert.ok(formatMomentDetailTime(nowSec - 60, nowMs).startsWith("Today "));

  assert.equal(formatMomentDuration(21), "0:21");
  assert.equal(formatMomentDuration(96), "1:36");
  assert.equal(formatMomentDuration(0), "");

  assert.equal(formatMomentLocation({ name: "Marin Headlands", city: "San Francisco", address: "CA" }), "Marin Headlands");
  assert.equal(formatMomentLocation({ name: "", city: "San Francisco", address: "CA" }), "San Francisco");
  assert.equal(formatMomentLocation(null), "");

  const contacts = [
    { id: "a", username: "a", displayName: "Alice" },
    { id: "b", username: "b", displayName: "Bob" },
    { id: "c", username: "c", displayName: "Cara" },
    { id: "d", username: "d", displayName: "Dan" },
  ];
  assert.equal(formatLikesSummary([{ user: "a", name: "a", at: 1n }], contacts), "Alice");
  assert.equal(
    formatLikesSummary(
      [
        { user: "a", name: "a", at: 1n },
        { user: "b", name: "b", at: 1n },
      ],
      contacts,
    ),
    "Alice and Bob",
  );
  assert.equal(
    formatLikesSummary(
      [
        { user: "a", name: "a", at: 1n },
        { user: "b", name: "b", at: 1n },
        { user: "c", name: "c", at: 1n },
        { user: "d", name: "d", at: 1n },
      ],
      contacts,
    ),
    "Alice, Bob, and 2 others",
  );
});

test("photo collage layout, copy collapse, safe share target, and month grouping", () => {
  assert.equal(photoCollageLayout(1), "single");
  assert.equal(photoCollageLayout(2), "two");
  assert.equal(photoCollageLayout(3), "three");
  assert.equal(photoCollageLayout(4), "four");
  assert.equal(photoCollageLayout(5), "more");
  assert.equal(photoCollageLayout(9), "more");

  assert.equal(shouldCollapseCopy("Short note"), false);
  assert.equal(shouldCollapseCopy("a".repeat(281)), true);
  assert.equal(shouldCollapseCopy("1\n2\n3\n4\n5\n6"), true);

  assert.deepEqual(safeMomentShareTarget("https://example.org/post"), { href: "https://example.org/post", host: "example.org" });
  assert.equal(safeMomentShareTarget("javascript:alert(1)"), null);
  assert.equal(safeMomentShareTarget("https://user:pass@example.org/"), null);

  const grouped = groupMomentsByMonth([
    { id: "1", createdAt: Date.parse("2023-11-14T10:00:00Z") / 1000 },
    { id: "2", createdAt: Date.parse("2023-11-02T10:00:00Z") / 1000 },
    { id: "3", createdAt: Date.parse("2023-10-19T10:00:00Z") / 1000 },
  ]);
  assert.equal(grouped.length, 2);
  assert.equal(grouped[0].key, "2023-11");
  assert.equal(grouped[0].items.length, 2);
  assert.equal(grouped[1].key, "2023-10");
  assert.equal(grouped[1].items.length, 1);
});

test("combineAlbumMoments keeps dated posts chronological, floats pinned posts, deduplicates, and clears stale pins", () => {
  const oldest = { id: "100", createdAt: 1_700_000_000, pinned: true };
  const middle = { id: "200", createdAt: 1_700_000_500, pinned: false };
  const newest = { id: "300", createdAt: 1_700_001_000, pinned: false };

  // Non-authoritative combine preserves pinned flags already on datedItems.
  const initial = combineAlbumMoments([newest, middle, oldest], [], false);
  assert.deepEqual(
    initial.pinned.map((p) => p.id),
    ["100"],
  );
  assert.deepEqual(
    initial.unpinned.map((p) => p.id),
    ["300", "200"],
  );
  assert.deepEqual(
    initial.items.map((p) => p.id),
    ["100", "300", "200"],
  );

  // Separate pinnedItems deduplicate cleanly against datedItems and include older pins not on page 1.
  const merged = combineAlbumMoments([newest, middle], [oldest], true);
  assert.deepEqual(
    merged.pinned.map((p) => p.id),
    ["100"],
  );
  assert.deepEqual(
    merged.unpinned.map((p) => p.id),
    ["300", "200"],
  );

  // Authoritative empty pinnedItems clears stale pinned flags so unpinned posts return to chronological order.
  const unpinned = combineAlbumMoments([newest, middle, { ...oldest, pinned: true }], [], true);
  assert.deepEqual(unpinned.pinned, []);
  assert.deepEqual(
    unpinned.unpinned.map((p) => [p.id, p.pinned]),
    [
      ["300", false],
      ["200", false],
      ["100", false],
    ],
  );
});
