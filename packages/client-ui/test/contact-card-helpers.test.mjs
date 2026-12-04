import test from "node:test";
import assert from "node:assert/strict";
import { NativeApiError } from "@agent-wechat/shared";
import {
  ContactCardSendError,
  contactCardSubline,
  contactToCardSummary,
  isOfficialAccountContact,
  isShareableContact,
  isShareableContactId,
  messageSenderCardTarget,
  officialAccountCardKind,
  shareCardAttemptKey,
  shouldResetContactCardSendKey,
  waitContactCardSend,
} from "../src/contact-card-helpers.ts";
import { CardAvatarCache } from "../src/card-avatar-cache.ts";

test("isShareableContactId allows ordinary personal and official account IDs only", () => {
  for (const ok of ["wxid_alice", "gh_example", "weixin", "custom_id"]) {
    assert.equal(isShareableContactId(ok), true, ok);
  }
  for (const bad of [
    null,
    undefined,
    "",
    "   ",
    "filehelper",
    "room@chatroom",
    "room@im.chatroom",
    "worker@openim",
    "support@kefu.openim",
    "v3_token@stranger",
    "has space",
  ]) {
    assert.equal(isShareableContactId(bad), false, String(bad));
  }
});

test("isShareableContact filters out non-friends, groups, system, and OpenIM rows", () => {
  assert.equal(
    isShareableContact({ id: "wxid_alice", relation: "friend" }),
    true,
  );
  assert.equal(
    isShareableContact({
      id: "gh_news",
      relation: "friend",
      classification: { category: "business", namespace: "wechat" },
    }),
    true,
  );
  assert.equal(
    isOfficialAccountContact({
      id: "gh_news",
      classification: { category: "business", namespace: "wechat" },
    }),
    true,
  );
  assert.equal(
    isShareableContact({ id: "wxid_stranger", relation: "non_contact" }),
    false,
  );
  assert.equal(
    isShareableContact({
      id: "worker@openim",
      relation: "friend",
      classification: { category: "openim", namespace: "openim" },
    }),
    false,
  );
  assert.equal(
    isShareableContact({
      id: "filehelper",
      relation: "friend",
      classification: { category: "system", namespace: "wechat" },
    }),
    false,
  );
});

test("officialAccountCardKind distinguishes official accounts, photo accounts, and personal contacts", () => {
  assert.equal(officialAccountCardKind({ id: "gh_news" }), "official_account");
  assert.equal(
    officialAccountCardKind({
      id: "biz_news",
      classification: { category: "business", namespace: "wechat", businessKind: "official_account" },
    }),
    "official_account",
  );
  assert.equal(
    officialAccountCardKind({
      id: "gh_photo",
      classification: { category: "business", namespace: "wechat", businessKind: "photo_account" },
    }),
    "photo_account",
  );
  assert.equal(
    officialAccountCardKind({
      id: "biz_photo",
      classification: { category: "business", namespace: "wechat", businessKind: "photo_account" },
    }),
    "photo_account",
  );
  assert.equal(officialAccountCardKind({ id: "weixin" }), "official_account");
  assert.equal(
    officialAccountCardKind({
      id: "wxid_alice",
      classification: { category: "personal", namespace: "wechat" },
    }),
    null,
  );
});

test("contactCardSubline hides @stranger tokens and prefers certInfo, alias, region", () => {
  assert.equal(
    contactCardSubline({
      kind: "contact_card",
      cardKind: "official_account",
      nickname: "Example News",
      certInfo: "Verified publisher",
      alias: "examplenews",
      region: "New York",
    }),
    "Verified publisher",
  );
  assert.equal(
    contactCardSubline({
      kind: "contact_card",
      cardKind: "personal",
      nickname: "Lin Mei",
      username: "v3_opaque@stranger",
      region: "San Francisco, California",
    }),
    "San Francisco, California",
  );
  assert.equal(
    contactCardSubline({
      kind: "contact_card",
      cardKind: "personal",
      nickname: "Lin Mei",
      username: "v3_opaque@stranger",
    }),
    undefined,
  );
});

test("contactToCardSummary prefers public nickname over private remark and does not assume OA verification", () => {
  const card = contactToCardSummary({
    id: "wxid_mei",
    displayName: "Mei (private remark)",
    nickname: "Mei Chen",
    alias: "meichen",
  });
  assert.equal(card.nickname, "Mei Chen");
  assert.equal(card.alias, "meichen");
  assert.equal(card.contactId, "wxid_mei");
  assert.equal(card.cardKind, "personal");
  assert.equal(card.verified, undefined);

  const official = contactToCardSummary({
    id: "gh_news",
    displayName: "Example News",
    classification: { category: "business", namespace: "wechat" },
  });
  assert.equal(official.cardKind, "official_account");
  assert.equal(official.verified, undefined);
});

function makeIntent(state, errorCode = null) {
  return {
    id: "send_1",
    accountId: "acc_1",
    destination: "wxid_bob",
    state,
    clientId: null,
    serverId: state === "accepted" ? "9001" : null,
    errorCode,
    createdAt: "2026-12-01T00:00:00Z",
  };
}

test("waitContactCardSend polls queued -> submitting -> accepted", async () => {
  const states = [makeIntent("submitting"), makeIntent("accepted")];
  let polls = 0;
  const result = await waitContactCardSend(
    {
      send: async () => states[polls++],
    },
    "acc_1",
    makeIntent("queued"),
    { pause: async () => {}, pollMs: 1 },
  );
  assert.equal(polls, 2);
  assert.equal(result.state, "accepted");
  assert.equal(result.serverId, "9001");
});

test("waitContactCardSend marks failed and cancelled retryable and needs_review/timeout non-retryable", async () => {
  await assert.rejects(
    () =>
      waitContactCardSend(
        { send: async () => makeIntent("failed", "contact_not_found") },
        "acc_1",
        makeIntent("submitting"),
        {
          pause: async () => {},
          formatErrorCode: (code) => `mapped:${code}`,
          fallbackMessage: "fallback",
        },
      ),
    (err) => {
      assert.ok(err instanceof ContactCardSendError);
      assert.equal(err.retryable, true);
      assert.equal(err.code, "contact_not_found");
      assert.equal(err.message, "mapped:contact_not_found");
      return true;
    },
  );

  await assert.rejects(
    () =>
      waitContactCardSend(
        { send: async () => makeIntent("cancelled") },
        "acc_1",
        makeIntent("queued"),
        { pause: async () => {}, fallbackMessage: "fallback" },
      ),
    (err) => err instanceof ContactCardSendError && err.retryable === true,
  );

  await assert.rejects(
    () =>
      waitContactCardSend(
        { send: async () => makeIntent("needs_review", "timeout") },
        "acc_1",
        makeIntent("submitting"),
        {
          pause: async () => {},
          formatErrorCode: (code) => `mapped:${code}`,
          fallbackMessage: "fallback",
        },
      ),
    (err) =>
      err instanceof ContactCardSendError &&
      err.retryable === false &&
      err.message === "fallback",
  );

  await assert.rejects(
    () =>
      waitContactCardSend(
        { send: async () => makeIntent("submitting") },
        "acc_1",
        makeIntent("submitting"),
        { timeoutMs: -1, fallbackMessage: "fallback" },
      ),
    (err) => err instanceof ContactCardSendError && err.retryable === false,
  );
});

test("shouldResetContactCardSendKey distinguishes definitive failures from uncertain sends", () => {
  assert.equal(
    shouldResetContactCardSendKey(new ContactCardSendError("nope", true), true),
    true,
  );
  assert.equal(
    shouldResetContactCardSendKey(new ContactCardSendError("wait", false), true),
    false,
  );
  assert.equal(
    shouldResetContactCardSendKey(
      new NativeApiError(409, "unsupported_contact_card_target"),
      false,
    ),
    true,
  );
  assert.equal(
    shouldResetContactCardSendKey(
      new NativeApiError(409, "unsupported_contact_card_target"),
      true,
    ),
    false,
  );
  assert.equal(
    shouldResetContactCardSendKey(
      new NativeApiError(409, "idempotency_conflict"),
      false,
    ),
    false,
  );
  assert.equal(
    shouldResetContactCardSendKey(
      new NativeApiError(503, "unavailable"),
      false,
    ),
    false,
  );
  assert.equal(shouldResetContactCardSendKey(new Error("network"), false), false);
});

test("shareCardAttemptKey separates accounts, threads, and contact targets", () => {
  const k1 = shareCardAttemptKey("acct_a", "wxid_bob", { contactId: "wxid_alice" });
  const k2 = shareCardAttemptKey("acct_a", "wxid_bob", { contactId: "wxid_alice" });
  const k3 = shareCardAttemptKey("acct_a", "wxid_bob", { contactId: "self" });
  const k4 = shareCardAttemptKey("acct_b", "wxid_bob", { contactId: "wxid_alice" });
  const k5 = shareCardAttemptKey("acct_a", "room@chatroom", { contactId: "wxid_alice" });
  assert.equal(k1, k2);
  assert.notEqual(k1, k3);
  assert.notEqual(k1, k4);
  assert.notEqual(k1, k5);
});

test("CardAvatarCache clears stale URLs, ref-counts LRU eviction, aborts inflight, and handles clear/invalidate", async () => {
  let nextUrlId = 0;
  const revoked = [];
  const urlOps = {
    createObjectURL: () => `blob:card-${++nextUrlId}`,
    revokeObjectURL: (url) => revoked.push(url),
  };
  const inflightCalls = [];
  const cache = new CardAvatarCache(
    {
      messageCardAvatar: (account, messageId, signal) =>
        new Promise((resolve, reject) => {
          const call = { account, messageId, signal, resolve, reject };
          inflightCalls.push(call);
          signal?.addEventListener("abort", () => reject(new Error("aborted")));
        }),
    },
    { maxEntries: 1, urlOps },
  );

  // Two consumers dedupe one fetch; unsubscribing one keeps the fetch alive.
  const seenA = [];
  const seenB = [];
  const releaseA = cache.acquire("acc_1", "msg_1", (url) => seenA.push(url));
  const releaseB = cache.acquire("acc_1", "msg_1", (url) => seenB.push(url));
  assert.deepEqual(seenA, [""]);
  assert.deepEqual(seenB, [""]);
  assert.equal(inflightCalls.length, 1);

  releaseB();
  assert.equal(inflightCalls[0].signal.aborted, false);
  inflightCalls[0].resolve({ bytes: new Uint8Array([1, 2, 3]), contentType: "image/jpeg" });
  await Promise.resolve();
  await Promise.resolve();
  assert.deepEqual(seenA, ["", "blob:card-1"]);
  assert.deepEqual(seenB, [""]);

  // Loading msg_2 while msg_1 is still pinned does NOT revoke msg_1.
  const seenC = [];
  const releaseC = cache.acquire("acc_1", "msg_2", (url) => seenC.push(url));
  inflightCalls[1].resolve({ bytes: new Uint8Array([4, 5, 6]), contentType: "image/jpeg" });
  await Promise.resolve();
  await Promise.resolve();
  assert.deepEqual(seenC, ["", "blob:card-2"]);
  assert.deepEqual(revoked, []);

  // Releasing msg_1 trims it immediately since maxEntries is 1 and msg_2 is pinned.
  releaseA();
  assert.deepEqual(revoked, ["blob:card-1"]);

  // Inflight request aborts when its only consumer unmounts.
  const releaseD = cache.acquire("acc_2", "msg_3", () => {});
  assert.equal(inflightCalls.length, 3);
  releaseD();
  assert.equal(inflightCalls[2].signal.aborted, true);

  // Invalidate notifies mounted consumer and revokes URL.
  cache.invalidate("acc_1", "msg_2");
  assert.deepEqual(seenC, ["", "blob:card-2", ""]);
  assert.deepEqual(revoked, ["blob:card-1", "blob:card-2"]);
  releaseC();

  // clear(account) clears only the target account.
  const seenE = [];
  const releaseE = cache.acquire("acc_2", "msg_4", (url) => seenE.push(url));
  inflightCalls[3].resolve({ bytes: new Uint8Array([7]), contentType: "image/png" });
  await Promise.resolve();
  await Promise.resolve();
  assert.equal(cache.peek("acc_2", "msg_4"), "blob:card-3");
  cache.clear("acc_1");
  assert.equal(cache.peek("acc_2", "msg_4"), "blob:card-3");
  cache.clear("acc_2");
  assert.equal(cache.peek("acc_2", "msg_4"), "");
  assert.deepEqual(revoked, ["blob:card-1", "blob:card-2", "blob:card-3"]);
  releaseE();
});

test("messageSenderCardTarget supports incoming non-self avatars in both DM and group chats", () => {
  assert.deepEqual(
    messageSenderCardTarget(
      { threadId: "room@chatroom", senderId: "wxid_alice", direction: "incoming" },
      "wxid_self",
    ),
    { senderId: "wxid_alice", groupId: "room@chatroom" },
  );
  assert.deepEqual(
    messageSenderCardTarget(
      { threadId: "room@im.chatroom", senderId: "member@openim", direction: "incoming" },
      "wxid_self",
    ),
    { senderId: "member@openim", groupId: "room@im.chatroom" },
  );
  assert.deepEqual(
    messageSenderCardTarget(
      { threadId: "team@qy_g", senderId: "member@qy_u", direction: "incoming" },
      "wxid_self",
    ),
    { senderId: "member@qy_u", groupId: "team@qy_g" },
  );
  assert.deepEqual(
    messageSenderCardTarget(
      { threadId: "custom_group", senderId: "wxid_alice", direction: "incoming" },
      "wxid_self",
      { kind: "group" },
    ),
    { senderId: "wxid_alice", groupId: "custom_group" },
  );
  // Direct chat incoming message resolves senderId without a groupId.
  assert.deepEqual(
    messageSenderCardTarget(
      { threadId: "wxid_alice", senderId: "wxid_alice", direction: "incoming" },
      "wxid_self",
      { kind: "direct" },
    ),
    { senderId: "wxid_alice" },
  );
  // Direct chat incoming message with omitted senderId falls back to threadId.
  assert.deepEqual(
    messageSenderCardTarget(
      { threadId: "wxid_alice", senderId: null, direction: "incoming" },
      "wxid_self",
      { kind: "direct" },
    ),
    { senderId: "wxid_alice" },
  );
  assert.deepEqual(
    messageSenderCardTarget(
      { threadId: "wxid_alice", senderId: "   ", direction: "incoming" },
      "wxid_self",
    ),
    { senderId: "wxid_alice" },
  );
  // Whitespace around ownUsername is still treated as self.
  assert.equal(
    messageSenderCardTarget(
      { threadId: "wxid_alice", senderId: "wxid_self", direction: "incoming" },
      "  wxid_self  ",
      { kind: "direct" },
    ),
    null,
  );
  for (const [denied, thread] of [
    [{ threadId: "wxid_alice", senderId: "wxid_self", direction: "outgoing" }, { kind: "direct" }],
    [{ threadId: "wxid_alice", senderId: "wxid_alice", direction: null }, { kind: "direct" }],
    [{ threadId: "wxid_alice", senderId: "wxid_self", direction: "incoming" }, { kind: "direct" }],
    [{ threadId: "wxid_self", senderId: null, direction: "incoming" }, { kind: "direct" }],
    [{ threadId: "filehelper", senderId: "filehelper", direction: "incoming" }, { kind: "system" }],
    [{ threadId: "filehelper", senderId: null, direction: "incoming" }, undefined],
    [{ threadId: "weixin", senderId: "weixin", direction: "incoming" }, { kind: "system" }],
    [{ threadId: "weixin", senderId: null, direction: "incoming" }, undefined],
    [
      { threadId: "notification_messages", senderId: "notification_messages", direction: "incoming" },
      { kind: "direct", classification: { category: "system", namespace: "wechat" } },
    ],
    [{ threadId: "   ", senderId: "   ", direction: "incoming" }, undefined],
    [{ threadId: "room@chatroom", senderId: "wxid_self", direction: "outgoing" }, undefined],
    [{ threadId: "room@chatroom", senderId: "wxid_alice", direction: null }, undefined],
    [{ threadId: "room@chatroom", senderId: "wxid_alice", direction: undefined }, undefined],
    [{ threadId: "room@chatroom", senderId: "wxid_self", direction: "incoming" }, undefined],
    [{ threadId: "room@chatroom", senderId: "filehelper", direction: "incoming" }, undefined],
    [{ threadId: "room@chatroom", senderId: "weixin", direction: "incoming" }, undefined],
    [{ threadId: "room@chatroom", senderId: "room@chatroom", direction: "incoming" }, undefined],
    [{ threadId: "room@chatroom", senderId: "other@im.chatroom", direction: "incoming" }, undefined],
    [{ threadId: "room@chatroom", senderId: "team@qy_g", direction: "incoming" }, undefined],
    [{ threadId: "team@qy_g", senderId: null, direction: "incoming" }, undefined],
    [{ threadId: "custom_group", senderId: null, direction: "incoming" }, { kind: "group" }],
    [
      { threadId: "custom_group", senderId: null, direction: "incoming" },
      { kind: "direct", classification: { category: "group", namespace: "wechat" } },
    ],
    [{ threadId: "room@chatroom", senderId: null, direction: "incoming" }, undefined],
    [{ threadId: "room@chatroom", senderId: "   ", direction: "incoming" }, undefined],
  ]) {
    assert.equal(
      messageSenderCardTarget(denied, "wxid_self", thread),
      null,
      JSON.stringify({ denied, thread }),
    );
  }
});
