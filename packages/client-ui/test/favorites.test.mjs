import test from "node:test";
import assert from "node:assert/strict";
import { NativeApiError } from "@agent-wechat/shared";
import { readableError } from "../src/session.ts";
import { DetailRequestTracker, fetchFavoritePages, removeFavoriteDetail } from "../src/favorites/favorites-state.ts";
import {
  FavoriteActionError,
  NOTE_LINE_MAX_CHARS,
  NOTE_MAX_CHARS,
  TAG_MAX_CHARS,
  TEXT_MAX_BYTES,
  apiStarredForFilter,
  apiTypeForFilter,
  favoriteCopyText,
  favoriteDisplaySubtitle,
  favoriteDisplayTitle,
  formatQuotaBytes,
  groupChatHistoryMessages,
  isNoteHtmlDataItem,
  isPlainTextNote,
  matchesFavoriteFilter,
  matchesLocalSearch,
  noteBodyText,
  noteVisibleAttachments,
  parseFavoriteRouteId,
  shouldRefreshAfterFavoritesSync,
  validateFavoriteNote,
  validateFavoriteTagName,
  validateFavoriteText,
} from "../src/favorites/favorites-helpers.ts";

test("parseFavoriteRouteId accepts positive 32-bit decimal IDs and rejects invalid segments", () => {
  assert.equal(parseFavoriteRouteId("1001"), 1001);
  assert.equal(parseFavoriteRouteId("4294967295"), 4294967295);
  assert.equal(parseFavoriteRouteId("0"), null);
  assert.equal(parseFavoriteRouteId("-1"), null);
  assert.equal(parseFavoriteRouteId("new"), null);
  assert.equal(parseFavoriteRouteId("1001a"), null);
  assert.equal(parseFavoriteRouteId("4294967296"), null);
  assert.equal(parseFavoriteRouteId(null), null);
});

test("filter helpers map server types, starred filter, and group media items client-side", () => {
  assert.equal(apiTypeForFilter("all"), undefined);
  assert.equal(apiTypeForFilter("starred"), undefined);
  assert.equal(apiTypeForFilter("media"), undefined);
  assert.equal(apiTypeForFilter("note"), "note");
  assert.equal(apiTypeForFilter("chat_history"), "chat_history");

  assert.equal(apiStarredForFilter("all"), undefined);
  assert.equal(apiStarredForFilter("starred"), true);
  assert.equal(apiStarredForFilter("note"), undefined);

  assert.equal(matchesFavoriteFilter({ type: "image", starred: false }, "media"), true);
  assert.equal(matchesFavoriteFilter({ type: "video", starred: null }, "media"), true);
  assert.equal(matchesFavoriteFilter({ type: "sight", starred: true }, "media"), true);
  assert.equal(matchesFavoriteFilter({ type: "file", starred: false }, "media"), false);
  assert.equal(matchesFavoriteFilter({ type: "note", starred: null }, "all"), true);
  assert.equal(matchesFavoriteFilter({ type: "link", starred: false }, "link"), true);
  assert.equal(matchesFavoriteFilter({ type: "note", starred: true }, "link"), false);
  assert.equal(matchesFavoriteFilter({ type: "note", starred: true }, "starred"), true);
  assert.equal(matchesFavoriteFilter({ type: "note", starred: false }, "starred"), false);
  assert.equal(matchesFavoriteFilter({ type: "note", starred: null }, "starred"), false);
});

test("note and text validators enforce WeChat character, line and UTF-8 byte limits", () => {
  assert.equal(validateFavoriteNote("Line 1\n\nLine 2"), null);
  assert.equal(validateFavoriteNote("   \n\n  "), "empty");
  assert.equal(validateFavoriteNote("abc\0def"), "nul");
  assert.equal(validateFavoriteNote("a".repeat(NOTE_LINE_MAX_CHARS + 1)), "line_too_long");
  const manyLines = Array.from({ length: 12 }, () => "x".repeat(9_000)).join("\n");
  assert.ok(Array.from(manyLines).length > NOTE_MAX_CHARS);
  assert.equal(validateFavoriteNote(manyLines), "too_long");

  assert.equal(validateFavoriteText("Saved text"), null);
  assert.equal(validateFavoriteText("   "), "empty");
  assert.equal(validateFavoriteText("bad\0text"), "nul");
  assert.equal(validateFavoriteText("é".repeat(TEXT_MAX_BYTES / 2 + 1)), "too_long");
});

test("tag validator guards against empty, over-long, duplicate and no-op renames", () => {
  const existing = [
    { id: 1, name: "Travel" },
    { id: 2, name: "Design" },
  ];
  assert.deepEqual(validateFavoriteTagName("  Receipts  ", existing), { ok: true, name: "Receipts" });
  assert.deepEqual(validateFavoriteTagName("   ", existing), { ok: false, reason: "empty" });
  assert.deepEqual(validateFavoriteTagName("😀".repeat(TAG_MAX_CHARS), existing), { ok: true, name: "😀".repeat(TAG_MAX_CHARS) });
  assert.deepEqual(validateFavoriteTagName("😀".repeat(TAG_MAX_CHARS + 1), existing), { ok: false, reason: "too_long" });
  assert.deepEqual(validateFavoriteTagName("Travel", existing), { ok: false, reason: "duplicate" });
  // Renaming a tag to its current name must be blocked because WeChat deletes it.
  assert.deepEqual(validateFavoriteTagName("Travel", existing, existing[0]), { ok: false, reason: "unchanged" });
  assert.deepEqual(validateFavoriteTagName("Design", existing, existing[0]), { ok: false, reason: "duplicate" });
  assert.deepEqual(validateFavoriteTagName("Trips", existing, existing[0]), { ok: true, name: "Trips" });
});

test("note helpers distinguish plain-text notes with .htm wrappers from mixed-media notes", () => {
  const htm = { type: "file", typeCode: 8, title: "note.htm", description: "120B", format: ".htm", size: 120 };
  const text = { type: "text", typeCode: 1, title: null, description: "First line\nSecond line", format: null, size: null };
  const photo = { type: "image", typeCode: 2, title: "map.jpg", description: null, format: "jpg", size: 2048 };

  assert.equal(isNoteHtmlDataItem(htm), true);
  assert.equal(isNoteHtmlDataItem(photo), false);

  const plainNote = {
    id: 1,
    type: "note",
    typeCode: 18,
    title: null,
    description: null,
    tags: [],
    source: { from: null, chat: null, sourceId: null },
    createdAt: 1700000000,
    updatedAt: 1700000000,
    status: "complete",
    link: null,
    location: null,
    dataItems: [htm, text],
    chatHistory: null,
  };
  assert.equal(isPlainTextNote(plainNote), true);
  assert.equal(noteBodyText(plainNote), "First line\nSecond line");
  assert.deepEqual(noteVisibleAttachments(plainNote), []);
  assert.equal(favoriteDisplayTitle(plainNote, plainNote), "First line");
  assert.equal(favoriteDisplaySubtitle(plainNote, plainNote), "Second line");

  const mixedNote = { ...plainNote, dataItems: [htm, text, photo] };
  assert.equal(isPlainTextNote(mixedNote), false);
  assert.deepEqual(noteVisibleAttachments(mixedNote), [photo]);
});

test("local search, quota formatting, chat history grouping and copy text behave predictably", () => {
  assert.equal(formatQuotaBytes(0), "0 B");
  assert.equal(formatQuotaBytes(128 * 1024 * 1024), "128 MB");
  assert.equal(formatQuotaBytes(2 * 1024 * 1024 * 1024), "2 GB");
  assert.equal(formatQuotaBytes(1.5 * 1024 * 1024 * 1024), "1.5 GB");

  const grouped = groupChatHistoryMessages([
    { type: "text", senderName: "Mei", time: "18:10", sentAt: 1, description: "Hi" },
    { type: "image", senderName: "Daniel", time: "18:14", sentAt: 2, description: "a.jpg" },
    { type: "image", senderName: "Daniel", time: "18:14", sentAt: 3, description: "b.jpg" },
    { type: "text", senderName: "Alex", time: "18:19", sentAt: 4, description: "See you" },
  ]);
  assert.equal(grouped.length, 3);
  assert.equal(grouped[1].kind, "attachments");
  assert.equal(grouped[1].items.length, 2);

  const linkFav = {
    id: 2,
    type: "link",
    typeCode: 5,
    title: "Quiet Software",
    description: "Calm UI",
    tags: [{ id: 1, name: "Design" }],
    source: { from: "sim_daniel", chat: null, sourceId: null },
    createdAt: 1700000000,
    updatedAt: 1700000000,
    status: "complete",
    link: { url: "https://example.invalid/quiet", title: "Quiet Software", description: "Calm UI" },
    location: null,
    dataItems: [],
    chatHistory: null,
  };
  assert.equal(matchesLocalSearch(linkFav, "design", linkFav), true);
  assert.equal(matchesLocalSearch(linkFav, "example.invalid", linkFav), true);
  assert.equal(matchesLocalSearch(linkFav, "unrelated", linkFav), false);
  assert.match(favoriteCopyText(linkFav), /https:\/\/example\.invalid\/quiet/);
});

test("shouldRefreshAfterFavoritesSync avoids infinite loops while fetching initial usage once", () => {
  const emptyReport = {
    tagsSaved: 0,
    tagsDeleted: 0,
    itemsAdded: 0,
    itemsUpdated: 0,
    itemsDeleted: 0,
    skippedCommands: 0,
    pagesStored: 0,
    detailsApplied: 0,
    detailsPending: 0,
    pageLimitReached: false,
    detailLimitReached: false,
    searchReindex: null,
    usageError: null,
    detailsError: null,
  };
  assert.deepEqual(shouldRefreshAfterFavoritesSync({ state: "complete", scene: "opened", report: emptyReport }, false, false), {
    refresh: true,
    securityCheckRequired: false,
    retryUsage: true,
  });
  assert.deepEqual(shouldRefreshAfterFavoritesSync({ state: "complete", scene: "opened", report: emptyReport }, false, true), {
    refresh: false,
    securityCheckRequired: false,
    retryUsage: false,
  });
  assert.deepEqual(shouldRefreshAfterFavoritesSync({ state: "complete", scene: "opened", report: emptyReport }, true, false), {
    refresh: false,
    securityCheckRequired: false,
    retryUsage: false,
  });
  assert.deepEqual(shouldRefreshAfterFavoritesSync({ state: "complete", scene: "notified", report: { ...emptyReport, itemsAdded: 1 } }, true, true), {
    refresh: true,
    securityCheckRequired: false,
    retryUsage: false,
  });
  assert.deepEqual(shouldRefreshAfterFavoritesSync({ state: "failed", scene: "opened", errorCode: "favorites_security_check_required" }, false, false), {
    refresh: false,
    securityCheckRequired: true,
    retryUsage: false,
  });
});

test("readableError maps Favorites API error codes and FavoriteActionError cleanly", () => {
  assert.match(readableError(new NativeApiError(409, "favorites_security_check_required")), /security check/i);
  assert.match(readableError(new NativeApiError(404, "favorite_not_found")), /not found|wasn’t found/i);
  assert.match(readableError(new NativeApiError(400, "unsupported_favorite_message_type")), /Favorites/i);
  assert.equal(readableError(new FavoriteActionError("Custom message")), "Custom message");
});

test("DetailRequestTracker isolates concurrent requests per favorite ID", () => {
  const tracker = new DetailRequestTracker();
  const reqB = tracker.start(20);
  // A silent tag-edit refresh on favorite A (id 10) must not supersede favorite B (id 20).
  const reqA = tracker.start(10);
  assert.equal(tracker.isLatest(20, reqB), true);
  assert.equal(tracker.isLatest(10, reqA), true);

  // A newer request for the same favorite ID supersedes the older one.
  const reqB2 = tracker.start(20);
  assert.equal(tracker.isLatest(20, reqB), false);
  assert.equal(tracker.isLatest(20, reqB2), true);

  tracker.reset();
  assert.equal(tracker.isLatest(20, reqB2), false);
  assert.equal(tracker.isLatest(10, reqA), false);
});

test("fetchFavoritePages reloads multiple loaded pages on silent refresh and stops when stale", async () => {
  const mkItem = (id) => ({
    id,
    type: "note",
    typeCode: 18,
    title: `Note ${id}`,
    description: null,
    tags: [],
    source: { from: null, chat: null, sourceId: null },
    createdAt: 1700000000 + id,
    updatedAt: 1700000000 + id,
    status: "complete",
  });
  const pages = new Map([
    [undefined, { items: [mkItem(1), mkItem(2)], nextCursor: "c2", usage: { usedBytes: 100, totalBytes: 200 } }],
    ["c2", { items: [mkItem(2), mkItem(3)], nextCursor: "c3", usage: null }],
    ["c3", { items: [mkItem(4)], nextCursor: null, usage: null }],
  ]);
  const calls = [];
  const client = {
    async favorites(_account, query) {
      calls.push(query);
      return pages.get(query.cursor);
    },
  };

  const twoPages = await fetchFavoritePages(client, "acc", { starred: true, pages: 2, limit: 2 });
  assert.deepEqual(
    calls.map((c) => [c.starred, c.cursor]),
    [
      [true, undefined],
      [true, "c2"],
    ],
  );
  assert.deepEqual(
    twoPages.items.map((item) => item.id),
    [1, 2, 3],
  );
  assert.equal(twoPages.nextCursor, "c3");
  assert.equal(twoPages.pagesLoaded, 2);
  assert.deepEqual(twoPages.usage, { usedBytes: 100, totalBytes: 200 });

  let stale = false;
  const staleClient = {
    async favorites(_account, query) {
      if (query.cursor === "c2") stale = true;
      return pages.get(query.cursor);
    },
  };
  const aborted = await fetchFavoritePages(staleClient, "acc", { pages: 3, isStale: () => stale });
  assert.equal(aborted, null);
});

test("removeFavoriteDetail evicts deleted favorite IDs from the detail cache", () => {
  const fav = { id: 42, type: "text" };
  const initial = { 42: fav, 7: { id: 7, type: "note" } };
  const updated = removeFavoriteDetail(initial, 42);
  assert.equal(42 in updated, false);
  assert.equal(7 in updated, true);
  assert.equal(removeFavoriteDetail(updated, 99), updated);
});
