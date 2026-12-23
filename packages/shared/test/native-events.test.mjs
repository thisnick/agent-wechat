import test from "node:test";
import assert from "node:assert/strict";
import { NATIVE_CONSUMER_EVENT_KINDS, NATIVE_DIAGNOSTIC_EVENT_KINDS, isEventKind, knownEvent } from "../src/native-events.ts";

const event = (kind, data = {}) => ({ cursor: "1", kind, data, createdAt: "2026-01-01T00:00:00Z" });

test("known kinds narrow and unknown kinds are left to the caller", () => {
  assert.ok(NATIVE_CONSUMER_EVENT_KINDS.includes("message.committed"));
  assert.ok(NATIVE_CONSUMER_EVENT_KINDS.includes("moment_notice.read"));
  assert.ok(NATIVE_CONSUMER_EVENT_KINDS.includes("moment_feed.updated"));
  assert.ok(NATIVE_CONSUMER_EVENT_KINDS.includes("moment_feed.read"));
  assert.ok(NATIVE_CONSUMER_EVENT_KINDS.includes("moment.published"));
  assert.ok(NATIVE_DIAGNOSTIC_EVENT_KINDS.includes("account.push"));
  assert.ok(!NATIVE_CONSUMER_EVENT_KINDS.some((kind) => NATIVE_DIAGNOSTIC_EVENT_KINDS.includes(kind)));
  const committed = event("message.committed", { messageId: "m", threadId: "t", origin: "live", direction: "incoming" });
  const noticeRead = event("moment_notice.read", { origin: "local", upTo: 1_700_000_050, updated: 2 });
  const feedUpdated = event("moment_feed.updated", {
    latestMomentId: "15078812808890716707",
    author: "wxid_friend",
    authorName: "Alice",
    createdAt: 1_790_000_500,
  });
  const feedRead = event("moment_feed.read", { origin: "remote", upTo: 1_790_000_500, cleared: true });
  const publishedLocal = event("moment.published", {
    momentId: "15082035442189021782",
    author: "wxid_self",
    authorName: "Owner",
    createdAt: 1_790_000_800,
    origin: "local",
    operationId: "op-moment-1",
  });
  const publishedRemote = event("moment.published", {
    momentId: "15082035442189021783",
    author: "wxid_self",
    authorName: null,
    createdAt: 1_790_000_900,
    origin: "remote",
  });
  assert.equal(knownEvent(committed), committed);
  assert.equal(knownEvent(noticeRead), noticeRead);
  assert.equal(knownEvent(feedUpdated), feedUpdated);
  assert.equal(knownEvent(feedRead), feedRead);
  assert.equal(knownEvent(publishedLocal), publishedLocal);
  assert.equal(knownEvent(publishedRemote), publishedRemote);
  assert.equal(knownEvent(event("account.push")).kind, "account.push");
  assert.equal(knownEvent(event("a.kind.from.a.newer.daemon")), undefined);
  assert.ok(isEventKind(committed, "message.committed"));
  assert.ok(isEventKind(noticeRead, "moment_notice.read"));
  assert.ok(isEventKind(feedUpdated, "moment_feed.updated"));
  assert.ok(isEventKind(feedRead, "moment_feed.read"));
  assert.ok(isEventKind(publishedLocal, "moment.published"));
  assert.ok(isEventKind(publishedRemote, "moment.published"));
  assert.ok(!isEventKind(committed, "message.updated"));
});
