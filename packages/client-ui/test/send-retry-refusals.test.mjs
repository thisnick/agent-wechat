import assert from "node:assert/strict";
import test from "node:test";
import { NativeApiError, WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import {
  isDefiniteRetrySubmissionRefusal,
  isUploadedSourceMissing,
  POST_LOOKUP_MEDIA_QUOTE_REFUSAL_CODES,
  POST_LOOKUP_TEXT_RETRY_REFUSAL_CODES,
} from "../src/admission-errors.ts";
import { canRetryMediaSubmission, MediaOutbox } from "../src/media-outbox.ts";
import { canRetryPendingSend } from "../src/pending-send-state.ts";
import { HubSession } from "../src/session.ts";

const storage = () => {
  let value = [];
  return {
    read: () => structuredClone(value),
    write: (next) => {
      value = structuredClone(next);
    },
  };
};

const page = (items, cursor = "20", nextCursor = null) => ({
  items,
  nextCursor,
  asOfEventCursor: cursor,
  coverage: {},
  sourceGeneration: "1",
});

const job = (overrides = {}) => ({
  id: "job-1",
  accountId: "a",
  kind: "send",
  state: "accepted",
  phase: "completed",
  retryable: false,
  result: {},
  ...overrides,
});

const receipt = (state = "queued", extra = {}) => ({
  id: "send-1",
  accountId: "a",
  destination: "peer",
  state,
  clientId: "client-1",
  serverId: null,
  errorCode: null,
  createdAt: "10",
  ...extra,
});

const file = (name = "photo.jpg", type = "image/jpeg") => new File(["fixture-bytes"], name, { type });

function makeClient(overrides = {}) {
  return {
    threads: async (account) =>
      page([
        {
          id: "peer",
          accountId: account,
          peerId: "peer",
          kind: "direct",
          displayName: "Peer",
          unreadCount: 0,
          readStateVersion: "1",
          history: {},
        },
      ]),
    thread: async (account, id) => ({
      id,
      accountId: account,
      peerId: id,
      kind: "direct",
      displayName: "Peer",
      unreadCount: 0,
      readStateVersion: "1",
      history: {},
    }),
    contacts: async () => page([]),
    capabilities: async () => ({ mediaKinds: [], inlineTextMentions: true, quotedTextSend: true }),
    accounts: async () => ({
      items: [{ id: "a", authenticated: true }],
    }),
    messages: async () => page([]),
    async *watch(_account, _after, signal) {
      await new Promise((done) => {
        if (signal.aborted) done();
        else signal.addEventListener("abort", done, { once: true });
      });
    },
    ...overrides,
  };
}

function quoteStatus(code) {
  if (code === "message_recalled") return 410;
  if (code === "quote_target_unavailable") return 404;
  if (code.startsWith("quote_target_") || code === "quote_content_unavailable") return 409;
  return 400;
}

test("isDefiniteRetrySubmissionRefusal accepts only post-lookup codes and isUploadedSourceMissing matches only 404 not_found", () => {
  for (const code of POST_LOOKUP_MEDIA_QUOTE_REFUSAL_CODES) {
    const status = quoteStatus(code);
    assert.equal(isDefiniteRetrySubmissionRefusal(new NativeApiError(status, code, false), "media"), true, `media ${code}`);
    assert.equal(isDefiniteRetrySubmissionRefusal(new NativeApiError(status, code, false), "text"), true, `text ${code}`);
  }
  const textOnly = [
    [409, "quote_sender_unavailable"],
    [400, "invalid_quote_request"],
    [403, "mention_all_forbidden"],
    [409, "mention_all_permission_unavailable"],
    [409, "mention_group_membership_unavailable"],
    [409, "mention_member_unavailable"],
    [400, "invalid_mention_text"],
  ];
  assert.equal(POST_LOOKUP_TEXT_RETRY_REFUSAL_CODES.length, POST_LOOKUP_MEDIA_QUOTE_REFUSAL_CODES.length + textOnly.length);
  for (const [status, code] of textOnly) {
    assert.equal(isDefiniteRetrySubmissionRefusal(new NativeApiError(status, code, false), "text"), true, `text ${code}`);
    assert.equal(isDefiniteRetrySubmissionRefusal(new NativeApiError(status, code, false), "media"), false, `media ${code}`);
  }

  // Every code the hub or middleware can return before looking up the idempotency key must stay uncertain on Retry.
  const mustStayUncertain = [
    [409, "auth_required"],
    [401, "unauthorized"],
    [403, "forbidden"],
    [403, "owner_token_required"],
    [404, "account_not_found"],
    [404, "not_found"],
    [404, "request_failed"],
    [409, "profile_identity_unavailable"],
    [409, "account_identity_mismatch"],
    [409, "account_device_mismatch"],
    [409, "profile_keys_missing"],
    [409, "profile_keys_unavailable"],
    [409, "account_database_password_mismatch"],
    [409, "profile_database_unavailable"],
    [409, "profile_changed_during_login"],
    [409, "profile_resource_limit"],
    [409, "profile_unavailable"],
    [409, "unsupported_profile"],
    [400, "invalid_request"],
    [400, "idempotency_key_required"],
    [400, "invalid_idempotency_key"],
    [400, "invalid_quote_reference"],
    [400, "invalid_quote_partial_text"],
    [400, "invalid_mentions"],
    [400, "mentions_require_group"],
    [400, "invalid_media_batch"],
    [400, "media_set_too_small"],
    [400, "unsupported_quote_send_kind"],
    [413, "source_size_limit"],
    [408, "request_timeout"],
    [429, "rate_limited"],
    [409, "idempotency_conflict"],
    [409, "idempotency_key_expired"],
    [409, "operation_in_progress"],
  ];
  for (const [status, code] of mustStayUncertain) {
    assert.equal(isDefiniteRetrySubmissionRefusal(new NativeApiError(status, code, false), "text"), false, `text ${status} ${code}`);
    assert.equal(isDefiniteRetrySubmissionRefusal(new NativeApiError(status, code, false), "media"), false, `media ${status} ${code}`);
  }

  assert.equal(isUploadedSourceMissing(new NativeApiError(404, "not_found", false)), true);
  assert.equal(isUploadedSourceMissing(new NativeApiError(500, "media_source_missing", false)), false);
  assert.equal(isUploadedSourceMissing(new NativeApiError(404, "media_source_missing", false)), false);
  assert.equal(isUploadedSourceMissing(new NativeApiError(404, "account_not_found", false)), false);
  assert.equal(isUploadedSourceMissing(new NativeApiError(500, "operation_failed", false)), false);
});

test("Retry refused with auth_required, 401, or 403 stays uncertain, keeps source IDs, and allows retry again after later check", async (t) => {
  const authErrors = [
    new NativeApiError(409, "auth_required", false),
    new NativeApiError(401, "unauthorized", false),
    new NativeApiError(403, "forbidden", false),
  ];

  for (const authError of authErrors) {
    // Single media
    let singleSubmits = 0;
    const singleKeys = [];
    const singleOutbox = new MediaOutbox(
      {
        upload: async () => ({ id: "src-single-keep" }),
        sendMedia: async (_account, _req, key) => {
          singleSubmits++;
          singleKeys.push(key);
          if (singleSubmits === 1) throw new NativeApiError(503, "profile_busy", true);
          if (singleSubmits === 2) throw authError;
          return job({ id: "job-single-recovered" });
        },
        sendByKey: async () => {
          throw new NativeApiError(404, "not_found", false);
        },
      },
      "a",
      storage(),
    );
    t.after(() => singleOutbox.close());

    await singleOutbox.send("mei", file(), "image");
    const singleKey = singleOutbox.snapshot()[0].key;
    await singleOutbox.check(singleKey);
    await singleOutbox.retry(singleKey);
    assert.equal(singleOutbox.snapshot()[0].stage, "checking", `single ${authError.code} must stay uncertain`);
    assert.equal(singleOutbox.snapshot()[0].uncertain, true);
    assert.equal(singleOutbox.snapshot()[0].sourceId, "src-single-keep", `single ${authError.code} must keep sourceId`);
    assert.equal(canRetryMediaSubmission(singleOutbox.snapshot()[0]), false);

    await singleOutbox.check(singleKey);
    assert.equal(canRetryMediaSubmission(singleOutbox.snapshot()[0]), true, `single ${authError.code} must offer Retry after 404 check`);
    await singleOutbox.retry(singleKey);
    assert.equal(singleOutbox.snapshot()[0].job.id, "job-single-recovered");
    assert.deepEqual(singleKeys, [singleKey, singleKey, singleKey]);

    // Media batch
    let batchUploads = 0;
    let batchSubmits = 0;
    const batchKeys = [];
    const batchOutbox = new MediaOutbox(
      {
        upload: async () => ({ id: `bkeep-${++batchUploads}` }),
        sendMediaBatch: async (_account, _req, key) => {
          batchSubmits++;
          batchKeys.push(key);
          if (batchSubmits === 1) throw new NativeApiError(503, "profile_busy", true);
          if (batchSubmits === 2) throw authError;
          return job({ id: "job-batch-recovered", kind: "send_batch" });
        },
        sendByKey: async () => {
          throw new NativeApiError(404, "not_found", false);
        },
      },
      "a",
      storage(),
    );
    t.after(() => batchOutbox.close());

    await batchOutbox.sendBatch(
      "mei",
      [
        { file: file("1.jpg", "image/jpeg"), kind: "image" },
        { file: file("2.jpg", "image/jpeg"), kind: "image" },
        { file: file("3.jpg", "image/jpeg"), kind: "image" },
      ],
      "normal",
      true,
    );
    const batchKey = batchOutbox.snapshot()[0].key;
    await batchOutbox.check(batchKey);
    await batchOutbox.retry(batchKey);
    const batchUncertain = batchOutbox.snapshot()[0];
    assert.equal(batchUncertain.stage, "checking", `batch ${authError.code} must stay uncertain`);
    assert.equal(batchUncertain.uncertain, true);
    assert.equal(batchUncertain.sourceId, "bkeep-1");
    assert.deepEqual(
      batchUncertain.batch.items.map((item) => item.sourceId),
      ["bkeep-1", "bkeep-2", "bkeep-3"],
      `batch ${authError.code} must keep all uploaded sourceIds`,
    );
    assert.equal(canRetryMediaSubmission(batchUncertain), false);

    await batchOutbox.check(batchKey);
    assert.equal(canRetryMediaSubmission(batchOutbox.snapshot()[0]), true);
    await batchOutbox.retry(batchKey);
    assert.equal(batchOutbox.snapshot()[0].job.id, "job-batch-recovered");
    assert.deepEqual(batchKeys, [batchKey, batchKey, batchKey]);

    // Text
    const saved = new Map();
    const receiptStore = {
      read: (account) => structuredClone(saved.get(account) ?? []),
      write: (account, sends) => saved.set(account, structuredClone(sends)),
    };
    let textSubmits = 0;
    const textKeys = [];
    const hub = new HubSession(
      makeClient({
        sendText: async (_account, _thread, _text, key) => {
          textSubmits++;
          textKeys.push(key);
          if (textSubmits === 1) throw new NativeApiError(503, "profile_busy", true);
          if (textSubmits === 2) throw authError;
          return receipt("queued", { id: "send-text-recovered" });
        },
        send: async () => receipt("queued", { id: "send-text-recovered" }),
        sendByKey: async () => {
          throw new NativeApiError(404, "not_found", false);
        },
      }),
      receiptStore,
    );
    t.after(() => hub.close());

    await hub.activate("a");
    await hub.select("peer");
    await hub.send("Retry after auth error");
    const textKey = hub.snapshot().sends[0].key;
    await hub.checkSend(textKey);
    await hub.retrySend(textKey);
    const storedAfterAuth = saved.get("a")[0];
    assert.equal(storedAfterAuth.uncertain, true, `text ${authError.code} must stay uncertain`);
    assert.equal(storedAfterAuth.failed, false);
    assert.equal(canRetryPendingSend(storedAfterAuth), false);

    if (authError.code === "auth_required") {
      await hub.activate("a");
    }
    await hub.checkSend(textKey);
    assert.equal(canRetryPendingSend(hub.snapshot().sends[0]), true, `text ${authError.code} must offer Retry again after 404 check`);
    await hub.retrySend(textKey);
    assert.equal(hub.snapshot().sends[0].intent.id, "send-text-recovered");
    assert.deepEqual(textKeys, [textKey, textKey, textKey]);
  }
});

test("text send: 404 check -> first request lands -> account signs out -> Retry refused -> sign in again -> check finds delivered send", async (t) => {
  const saved = new Map();
  const receiptStore = {
    read: (account) => structuredClone(saved.get(account) ?? []),
    write: (account, sends) => saved.set(account, structuredClone(sends)),
  };
  let signedOut = false;
  let delivered = false;
  let textSubmits = 0;
  let deliveredIntent;
  const deliveredMessage = {
    id: "msg-delivered-1",
    accountId: "a",
    threadId: "peer",
    senderId: "me",
    direction: "outgoing",
    type: WECHAT_MESSAGE_TYPE.text,
    text: "Already delivered",
    createdAt: "2026-12-23T00:00:00Z",
    serverId: "9009001",
  };
  const api = makeClient({
    sendText: async () => {
      textSubmits++;
      if (textSubmits === 1) throw new NativeApiError(503, "profile_busy", true);
      if (signedOut) throw new NativeApiError(409, "auth_required", false);
      throw new Error("Retry must never be offered after the delivered send is found");
    },
    sendByKey: async () => {
      if (!delivered) throw new NativeApiError(404, "not_found", false);
      return deliveredIntent;
    },
    message: async (_account, id) => {
      assert.equal(id, "msg-delivered-1");
      return deliveredMessage;
    },
  });

  const first = new HubSession(api, receiptStore);
  t.after(() => first.close());
  await first.activate("a");
  await first.select("peer");
  await first.send("Already delivered");
  const key = first.snapshot().sends[0].key;

  // 1. Check status returns 404 -> Retry offered.
  await first.checkSend(key);
  assert.equal(canRetryPendingSend(first.snapshot().sends[0]), true);

  // 2. Delayed first request lands and delivers; then the account signs out.
  delivered = true;
  deliveredIntent = receipt("accepted", { id: "send-delivered-1", localMessageId: "msg-delivered-1" });
  signedOut = true;

  // 3. Retry is refused with 409 auth_required -> send stays uncertain (never permanently failed).
  await first.retrySend(key);
  assert.equal(first.snapshot().signInRequired, "a");
  assert.equal(saved.get("a")[0].uncertain, true);
  assert.equal(saved.get("a")[0].failed, false);
  assert.equal(canRetryPendingSend(saved.get("a")[0]), false);

  // 4. Sign in again (including across reload) -> activate automatically checks, finds the delivered send, and settles it.
  first.close();
  signedOut = false;
  const second = new HubSession(api, receiptStore);
  t.after(() => second.close());
  const textSettled = new Promise((resolve) => {
    const unsub = second.subscribe(() => {
      if (second.snapshot().account === "a" && second.snapshot().sends.length === 0) {
        unsub();
        resolve();
      }
    });
  });
  await second.activate("a");
  if (second.snapshot().sends.length > 0) await textSettled;
  assert.equal(second.snapshot().sends.length, 0, "delivered send must settle and leave nothing retryable");
  assert.equal(
    second.snapshot().messages.some((message) => message.id === "msg-delivered-1"),
    true,
    "delivered message must appear in the conversation",
  );
  assert.equal(textSubmits, 2, "no duplicate send may be submitted");
});

test("media and batch sends: 404 check -> first request lands -> sign out -> Retry refused -> sign in again -> check finds delivered send", async (t) => {
  const waitUntilSettled = (outbox) => {
    if (outbox.snapshot().length === 0) return Promise.resolve();
    return new Promise((resolve) => {
      const unsub = outbox.subscribe(() => {
        if (outbox.snapshot().length === 0) {
          unsub();
          resolve();
        }
      });
    });
  };

  // Single media
  const singleStore = storage();
  let singleSignedOut = false;
  let singleDelivered = false;
  let singleSubmits = 0;
  const singleLoaded = new Set();
  const deliveredSingleJob = job({
    id: "job-single-delivered",
    state: "accepted",
    retryable: false,
    result: { messageIds: ["m-single-1"] },
  });
  const singleClient = {
    upload: async () => ({ id: "src-delivered-1" }),
    sendMedia: async () => {
      singleSubmits++;
      if (singleSubmits === 1) throw new NativeApiError(503, "profile_busy", true);
      if (singleSignedOut) throw new NativeApiError(409, "auth_required", false);
      throw new Error("must not send single media twice");
    },
    sendByKey: async () => {
      if (!singleDelivered) throw new NativeApiError(404, "not_found", false);
      return deliveredSingleJob;
    },
    job: async () => deliveredSingleJob,
  };

  const singleFirst = new MediaOutbox(singleClient, "a", singleStore, async (id) => {
    singleLoaded.add(id);
  });
  t.after(() => singleFirst.close());
  await singleFirst.send("mei", file("doc.pdf", "application/pdf"), "file");
  const singleKey = singleFirst.snapshot()[0].key;

  await singleFirst.check(singleKey);
  assert.equal(canRetryMediaSubmission(singleFirst.snapshot()[0]), true);

  singleDelivered = true;
  singleSignedOut = true;
  await singleFirst.retry(singleKey);
  assert.equal(singleFirst.snapshot()[0].stage, "checking");
  assert.equal(singleFirst.snapshot()[0].uncertain, true);
  assert.equal(singleFirst.snapshot()[0].sourceId, "src-delivered-1");
  assert.equal(canRetryMediaSubmission(singleFirst.snapshot()[0]), false);

  singleFirst.close();
  singleSignedOut = false;
  const singleSecond = new MediaOutbox(singleClient, "a", singleStore, async (id) => {
    singleLoaded.add(id);
  });
  t.after(() => singleSecond.close());
  await waitUntilSettled(singleSecond);
  assert.equal(singleSecond.snapshot().length, 0, "delivered single media must settle after sign-in check");
  assert.deepEqual([...singleLoaded], ["m-single-1"]);
  assert.equal(singleSubmits, 2);

  // Media batch
  const batchStore = storage();
  let batchSignedOut = false;
  let batchDelivered = false;
  let batchUploads = 0;
  let batchSubmits = 0;
  const batchLoaded = new Set();
  const deliveredBatchJob = job({
    id: "job-batch-delivered",
    kind: "send_batch",
    state: "accepted",
    retryable: false,
    result: {
      messageIds: ["m-b1", "m-b2", "m-b3"],
      items: [
        { index: 0, kind: "image", state: "accepted", messageId: "m-b1" },
        { index: 1, kind: "image", state: "accepted", messageId: "m-b2" },
        { index: 2, kind: "image", state: "accepted", messageId: "m-b3" },
      ],
    },
  });
  const batchClient = {
    upload: async () => ({ id: `bdel-${++batchUploads}` }),
    sendMediaBatch: async () => {
      batchSubmits++;
      if (batchSubmits === 1) throw new NativeApiError(503, "profile_busy", true);
      if (batchSignedOut) throw new NativeApiError(409, "auth_required", false);
      throw new Error("must not send media batch twice");
    },
    sendByKey: async () => {
      if (!batchDelivered) throw new NativeApiError(404, "not_found", false);
      return deliveredBatchJob;
    },
    job: async () => deliveredBatchJob,
  };

  const batchFirst = new MediaOutbox(batchClient, "a", batchStore, async (id) => {
    batchLoaded.add(id);
  });
  t.after(() => batchFirst.close());
  await batchFirst.sendBatch(
    "mei",
    [
      { file: file("1.jpg", "image/jpeg"), kind: "image" },
      { file: file("2.jpg", "image/jpeg"), kind: "image" },
      { file: file("3.jpg", "image/jpeg"), kind: "image" },
    ],
    "normal",
    true,
  );
  const batchKey = batchFirst.snapshot()[0].key;

  await batchFirst.check(batchKey);
  assert.equal(canRetryMediaSubmission(batchFirst.snapshot()[0]), true);

  batchDelivered = true;
  batchSignedOut = true;
  await batchFirst.retry(batchKey);
  assert.equal(batchFirst.snapshot()[0].stage, "checking");
  assert.equal(batchFirst.snapshot()[0].uncertain, true);
  assert.deepEqual(
    batchFirst.snapshot()[0].batch.items.map((item) => item.sourceId),
    ["bdel-1", "bdel-2", "bdel-3"],
  );
  assert.equal(canRetryMediaSubmission(batchFirst.snapshot()[0]), false);

  batchFirst.close();
  batchSignedOut = false;
  const batchSecond = new MediaOutbox(batchClient, "a", batchStore, async (id) => {
    batchLoaded.add(id);
  });
  t.after(() => batchSecond.close());
  await waitUntilSettled(batchSecond);
  assert.equal(batchSecond.snapshot().length, 0, "delivered batch must settle after sign-in check");
  assert.deepEqual([...batchLoaded], ["m-b1", "m-b2", "m-b3"]);
  assert.equal(batchSubmits, 2);
});

test("a text over 64 KiB is refused before it is sent", async (t) => {
  const lengths = [];
  const hub = new HubSession(
    makeClient({
      sendText: async (_account, _thread, text) => {
        lengths.push(text.length);
        return receipt();
      },
      send: async () => receipt(),
    }),
  );
  t.after(() => hub.close());
  await hub.activate("a");
  await hub.select("peer");
  const longest = "a".repeat(65536);
  assert.equal(await hub.send(`${longest}a`), false);
  assert.equal(hub.snapshot().error, "Message is too long.");
  assert.equal(hub.snapshot().sends.length, 0);
  assert.equal(await hub.send(longest), true);
  assert.deepEqual(lengths, [65536]);
});
