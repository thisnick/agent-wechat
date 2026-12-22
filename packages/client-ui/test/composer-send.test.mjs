import test from "node:test";
import assert from "node:assert/strict";
import { useRef, useState, useSyncExternalStore } from "react";
import { NativeApiError, WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import { AttachmentDrafts } from "../src/attachment-drafts.ts";
import { useComposerSend } from "../src/composer-send.ts";
import { MediaOutbox } from "../src/media-outbox.ts";
import { mountHook } from "./fixtures/react-dom-harness.mjs";

const supported = ["image", "video", "file"];
const photo = (name) => new File([`img:${name}`], name, { type: "image/jpeg" });
const deferred = () => {
  let resolve;
  let reject;
  const promise = new Promise((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
};

const msg = (id, serverId, overrides = {}) => ({
  id,
  accountId: "acc",
  threadId: "mei",
  serverId,
  senderId: "sim_mei",
  direction: "incoming",
  type: WECHAT_MESSAGE_TYPE.TEXT,
  body: `Message ${id}`,
  createdAt: "1700000100",
  ...overrides,
});

const draftOf = (message, partial) => (partial ? { message, partial } : { message });

function useTestComposer({ harness, account = "acc", selected = "mei", initialReply, initialSticker, initialDraft = "" }) {
  const { attachmentDrafts, connection, session, sessionState } = harness;
  const draftKey = `${account}:${selected}`;
  const draftKeyNow = useRef(draftKey);
  draftKeyNow.current = draftKey;
  const [drafts, setDrafts] = useState(() => (initialDraft ? { [draftKey]: initialDraft } : {}));
  const draftsNow = useRef(drafts);
  draftsNow.current = drafts;
  const [mentionDrafts, setMentionDrafts] = useState({});
  const [replyDrafts, setReplyDrafts] = useState(() => (initialReply ? { [draftKey]: "message" in initialReply ? initialReply : draftOf(initialReply) } : {}));
  const [stickerDrafts, setStickerDrafts] = useState(() => (initialSticker ? { [draftKey]: initialSticker } : {}));
  const pendingQuote = useRef(undefined);
  const [, setQuoteRestoring] = useState(false);
  const [attachmentSendError, setAttachmentSendError] = useState(null);
  const stickerDraftsNow = useRef(stickerDrafts);
  stickerDraftsNow.current = stickerDrafts;
  const contactCardDraftsNow = useRef({});
  useSyncExternalStore(attachmentDrafts.subscribe, attachmentDrafts.snapshot);
  const attachments = attachmentDrafts.get(account, selected);
  const reply = replyDrafts[draftKey];
  const draft = drafts[draftKey] ?? "";
  const stickerDraft = stickerDrafts[draftKey];
  const changeDraft = (next) => {
    draftsNow.current = { ...draftsNow.current, [draftKey]: next };
    setDrafts((values) => ({ ...values, [draftKey]: next }));
  };
  const clearReply = () => {
    setReplyDrafts((values) => {
      const next = { ...values };
      delete next[draftKey];
      return next;
    });
  };
  const send = useComposerSend({
    connection,
    session,
    state: { ...sessionState, account, selected },
    active: true,
    draftKey,
    draftKeyNow,
    draft,
    draftsNow,
    draftMentions: mentionDrafts[draftKey] ?? [],
    attachments,
    stickerDraft,
    stickerDraftsNow,
    contactCardDraft: undefined,
    contactCardDraftsNow,
    reply,
    replyInvalid: false,
    canQuoteText: true,
    canQuoteMedia: true,
    pendingQuote,
    setQuoteRestoring,
    setReplyDrafts,
    setDrafts,
    setMentionDrafts,
    changeDraft,
    clearReply,
    focusMessage() {},
    name: () => "Mei Chen",
    mentionProblems: {},
    allMentionBlocked: false,
    setAttachmentSendError,
    onTypingMessageSent() {},
    onSupportMessageSent() {},
    sendStagedSticker: harness.sendStagedSticker,
    sendStagedContactCard: async () => {},
  });
  return {
    send,
    reply,
    replyDrafts,
    setReplyDrafts,
    setStickerDrafts,
    changeDraft,
    attachments,
    attachmentSendError,
  };
}

function createHarness(t, client, { sendStagedSticker, sendText } = {}) {
  const attachmentDrafts = new AttachmentDrafts();
  const outbox = new MediaOutbox(client, "acc", { read: () => [], write() {} });
  t.after(() => outbox.close());
  const cachedDrafts = new Map();
  const cache = {
    readState: (account, thread, kind) => cachedDrafts.get(`${account}:${thread}:${kind}`) ?? null,
    writeState: (account, thread, value, kind) => {
      const k = `${account}:${thread}:${kind}`;
      if (value === null) cachedDrafts.delete(k);
      else cachedDrafts.set(k, value);
    },
  };
  const textSends = [];
  const stickerSends = [];
  const sessionState = {
    account: "acc",
    selected: "mei",
    accounts: [{ id: "acc", authenticated: true }],
    messages: [msg("m1", "9000000000000000001"), msg("m2", "9000000000000000002")],
    sends: [],
    selectedGroup: null,
  };
  const session = {
    snapshot: () => sessionState,
    readOnInteraction: async () => {},
    send: async (text, reply) => {
      textSends.push({ text, reply });
      return sendText ? sendText(text, reply) : true;
    },
  };
  const connection = {
    attachmentDrafts,
    cache,
    mediaOutbox: () => outbox,
  };

  return {
    attachmentDrafts,
    connection,
    outbox,
    cache,
    cachedDrafts,
    session,
    sessionState,
    textSends,
    stickerSends,
    sendStagedSticker:
      sendStagedSticker ??
      (async (_account, _target, _conversation, _draft, quote) => {
        stickerSends.push({ quote });
        return { sent: true, quotedMessageId: quote?.messageId };
      }),
  };
}

test("useComposerSend clears the reply at Send so a second send during upload does not quote again", async (t) => {
  const firstUpload = deferred();
  const sentMedia = [];
  let uploadCount = 0;
  const harness = createHarness(t, {
    upload: (_account, _bytes, name) => {
      uploadCount += 1;
      if (name === "slow-1.jpg") return firstUpload.promise;
      return Promise.resolve({ id: `src-${uploadCount}` });
    },
    sendMedia: async (_account, request) => {
      sentMedia.push(request);
      return { id: `job-${sentMedia.length}`, accountId: "acc", kind: "send", state: "accepted", phase: "completed", result: {} };
    },
  });

  const target = harness.sessionState.messages[0];
  harness.cache.writeState("acc", "mei", { text: "", quote: { messageId: target.id, serverId: target.serverId } }, "drafts");
  harness.attachmentDrafts.add("acc", "mei", [photo("slow-1.jpg")], supported);

  const mounted = await mountHook(useTestComposer, { harness, initialReply: target });
  t.after(() => mounted.unmount());
  assert.equal(mounted.current().reply?.message.id, target.id);

  // Pressing Send consumes the reply from both composer state and cached drafts immediately.
  await mounted.flush(() => {
    mounted.current().send();
  });
  assert.equal(mounted.current().reply, undefined, "composer reply clears immediately on Send");
  assert.equal(harness.cache.readState("acc", "mei", "drafts"), null, "persisted reply quote clears immediately on Send");

  // While slow-1.jpg is still uploading, sending text sends unquoted.
  await mounted.flush(() => {
    mounted.current().changeDraft("Follow-up while uploading");
  });
  await mounted.flush(() => {
    mounted.current().send();
  });
  assert.equal(harness.textSends.length, 1);
  assert.equal(harness.textSends[0].text, "Follow-up while uploading");
  assert.equal(harness.textSends[0].reply, undefined, "text sent during upload must not quote again");

  // Staging and sending a second photo while slow-1.jpg is still uploading also sends unquoted.
  await mounted.flush(() => {
    harness.attachmentDrafts.add("acc", "mei", [photo("fast-2.jpg")], supported);
  });
  await mounted.flush(() => {
    mounted.current().send();
  });
  await mounted.flush(async () => {
    await new Promise((resolve) => setTimeout(resolve, 10));
  });
  assert.equal(sentMedia.length, 1);
  assert.equal("quote" in sentMedia[0], false, "second photo sent during upload must not quote again");

  // Finishing the first upload submits the single original quote.
  await mounted.flush(async () => {
    firstUpload.resolve({ id: "src-slow-1" });
    await new Promise((resolve) => setTimeout(resolve, 10));
  });
  assert.equal(sentMedia.length, 2);
  assert.deepEqual(sentMedia[1].quote, { messageId: target.id, serverId: target.serverId });
  assert.equal(mounted.current().reply, undefined);
});

test("useComposerSend restores only the reply draft when uploads fail, and never restores on quote refusal or after navigation/unmount", async (t) => {
  const target = msg("m1", "9000000000000000001");
  const otherReply = msg("m2", "9000000000000000002");

  // 1. All uploads fail while staying in same account/thread -> reply restores; attachments stay consumed.
  {
    const harness = createHarness(t, {
      upload: async () => {
        throw new Error("network down");
      },
      sendMedia: async () => {
        throw new Error("should not submit");
      },
    });
    harness.attachmentDrafts.add("acc", "mei", [photo("a.jpg"), photo("b.jpg")], supported);
    const mounted = await mountHook(useTestComposer, { harness, initialReply: target });
    await mounted.flush(async () => {
      mounted.current().send();
      await new Promise((resolve) => setTimeout(resolve, 20));
    });
    assert.equal(mounted.current().reply?.message.id, target.id, "reply restores when all uploads fail on same thread");
    assert.equal(harness.attachmentDrafts.get("acc", "mei").files.length, 0, "items are never restored into the composer");
    await mounted.unmount();
  }

  // 2. Quote 4xx refusal on item-by-item sends remaining photos unquoted and does NOT restore the reply.
  {
    let uploads = 0;
    const requests = [];
    const harness = createHarness(t, {
      upload: async () => ({ id: `src-${++uploads}` }),
      sendMedia: async (_account, request) => {
        requests.push(request);
        if (requests.length === 1) throw new NativeApiError(409, "message_recalled", false);
        return { id: `job-${requests.length}`, accountId: "acc", kind: "send", state: "accepted", phase: "completed", result: {} };
      },
    });
    harness.attachmentDrafts.add("acc", "mei", [photo("a.jpg"), photo("b.jpg")], supported);
    const mounted = await mountHook(useTestComposer, { harness, initialReply: target });
    await mounted.flush(async () => {
      mounted.current().send();
      await new Promise((resolve) => setTimeout(resolve, 20));
    });
    assert.equal(requests.length, 2, "remaining photo still sends unquoted");
    assert.deepEqual(requests[0].quote, { messageId: target.id, serverId: target.serverId });
    assert.equal("quote" in requests[1], false);
    assert.equal(mounted.current().reply, undefined, "quote refusal does not restore reply");
    assert.equal(harness.attachmentDrafts.get("acc", "mei").files.length, 0, "quote refusal does not restore items");
    await mounted.unmount();
  }

  // 3. Set (`asSet: true`): quote refusal drops reply; upload failure restores reply.
  {
    let batchErr = new NativeApiError(409, "message_recalled", false);
    let failUpload = false;
    let uploads = 0;
    const harness = createHarness(t, {
      upload: async () => {
        if (failUpload) throw new Error("offline");
        return { id: `src-${++uploads}` };
      },
      sendMediaBatch: async () => {
        if (batchErr) throw batchErr;
        return { id: "job-batch", accountId: "acc", kind: "send_batch", state: "accepted", phase: "completed", result: { messageIds: [], items: [] } };
      },
    });
    harness.attachmentDrafts.add("acc", "mei", [photo("1.jpg"), photo("2.jpg"), photo("3.jpg")], supported);
    harness.attachmentDrafts.asSet("acc", "mei", true);
    const mounted = await mountHook(useTestComposer, { harness, initialReply: target });
    await mounted.flush(async () => {
      mounted.current().send();
      await new Promise((resolve) => setTimeout(resolve, 20));
    });
    assert.equal(mounted.current().reply, undefined, "set quote refusal does not restore reply");

    // Now test set upload failure restoring reply.
    failUpload = true;
    batchErr = null;
    await mounted.flush(() => {
      mounted.current().setReplyDrafts({ "acc:mei": draftOf(target) });
      harness.attachmentDrafts.add("acc", "mei", [photo("1.jpg"), photo("2.jpg"), photo("3.jpg")], supported);
      harness.attachmentDrafts.asSet("acc", "mei", true);
    });
    await mounted.flush(async () => {
      mounted.current().send();
      await new Promise((resolve) => setTimeout(resolve, 20));
    });
    assert.equal(mounted.current().reply?.message.id, target.id, "set upload failure restores reply on same thread");
    await mounted.unmount();
  }

  // 4. Guards: switching threads, selecting another reply, typing/staging new input, recalling target, or unmounting drops reply restoration.
  for (const mode of ["switch_thread", "new_reply", "typed_text", "staged_file", "unmount", "target_recalled"]) {
    const uploadGate = deferred();
    const harness = createHarness(t, {
      upload: () => uploadGate.promise,
      sendMedia: async () => {
        throw new Error("should not submit");
      },
    });
    harness.attachmentDrafts.add("acc", "mei", [photo("slow.jpg")], supported);
    const mounted = await mountHook(useTestComposer, { harness, initialReply: target });
    await mounted.flush(() => {
      mounted.current().send();
    });
    assert.equal(mounted.current().reply, undefined);

    if (mode === "switch_thread") {
      harness.sessionState.selected = "dan";
      await mounted.rerender({ harness, selected: "dan" });
    } else if (mode === "new_reply") {
      await mounted.flush(() => {
        mounted.current().setReplyDrafts({ "acc:mei": draftOf(otherReply) });
      });
    } else if (mode === "typed_text") {
      await mounted.flush(() => {
        mounted.current().changeDraft("See you at 7");
      });
    } else if (mode === "staged_file") {
      await mounted.flush(() => {
        harness.attachmentDrafts.add("acc", "mei", [new File(["doc"], "report.pdf", { type: "application/pdf" })], supported);
      });
    } else if (mode === "target_recalled") {
      harness.sessionState.messages = [msg("m1", "9000000000000000001", { type: WECHAT_MESSAGE_TYPE.RECALLED_SYSTEM })];
    } else if (mode === "unmount") {
      await mounted.unmount();
    }

    uploadGate.reject(new Error("upload failed"));
    await new Promise((resolve) => setTimeout(resolve, 25));

    if (mode === "switch_thread") {
      assert.equal(mounted.current().replyDrafts["acc:mei"], undefined, "thread switch drops reply restore");
      await mounted.unmount();
    } else if (mode === "new_reply") {
      assert.equal(mounted.current().reply?.message.id, otherReply.id, "newly selected reply is preserved");
      await mounted.unmount();
    } else if (mode === "typed_text") {
      assert.equal(mounted.current().reply, undefined, "newly typed text is not hijacked by restored reply");
      await mounted.unmount();
    } else if (mode === "staged_file") {
      assert.equal(mounted.current().reply, undefined, "newly staged file is not hijacked by restored reply");
      await mounted.unmount();
    } else if (mode === "target_recalled") {
      assert.equal(mounted.current().reply, undefined, "recalled original is not restored");
      await mounted.unmount();
    }
  }

  // 5. Uncertain submission errors (item-by-item and set) never restore the reply.
  for (const asSet of [false, true]) {
    let uploads = 0;
    const harness = createHarness(t, {
      upload: async () => ({ id: `src-${++uploads}` }),
      sendMedia: async () => {
        throw new NativeApiError(503, "service_unavailable", true);
      },
      sendMediaBatch: async () => {
        throw new Error("lost response");
      },
    });
    harness.attachmentDrafts.add("acc", "mei", asSet ? [photo("1.jpg"), photo("2.jpg"), photo("3.jpg")] : [photo("1.jpg")], supported);
    if (asSet) harness.attachmentDrafts.asSet("acc", "mei", true);
    const mounted = await mountHook(useTestComposer, { harness, initialReply: target });
    await mounted.flush(async () => {
      mounted.current().send();
      await new Promise((resolve) => setTimeout(resolve, 20));
    });
    assert.equal(mounted.current().reply, undefined, `uncertain submission (asSet=${asSet}) never restores reply`);
    await mounted.unmount();
  }
});

test("useComposerSend prevents duplicate quotes on rapid double-Send and sticker remount/refusal", async (t) => {
  const target = msg("m1", "9000000000000000001");
  const sticker = { key: "stk-1", label: "Wave", source: { kind: "saved", id: "1" }, asset: { id: "a1" } };

  // 1. Same-tick rapid double-Send with text + reply + sticker must not quote the sticker too.
  {
    const textGate = deferred();
    const harness = createHarness(
      t,
      {},
      {
        sendText: () => textGate.promise,
      },
    );
    const mounted = await mountHook(useTestComposer, { harness, initialReply: target, initialSticker: sticker, initialDraft: "Hi" });
    await mounted.flush(() => {
      const sendNow = mounted.current().send;
      sendNow();
      sendNow();
    });
    textGate.resolve(true);
    await new Promise((resolve) => setTimeout(resolve, 20));
    assert.equal(harness.textSends.length, 1);
    assert.equal(harness.textSends[0].reply?.message.id, target.id);
    for (const call of harness.stickerSends) {
      assert.equal(call.quote, undefined, "second same-tick send must not quote the sticker");
    }
    await mounted.unmount();
  }

  // 2. Quoted sticker clears cache and reply immediately; mounted non-quote failure restores reply, quote refusal and unmount do not.
  for (const scenario of ["restore_on_network_error", "drop_on_quote_refusal", "drop_on_unmount"]) {
    const stickerGate = deferred();
    const harness = createHarness(
      t,
      {},
      {
        sendStagedSticker: async (_account, _target, _conversation, _draft, quote) => {
          harness.stickerSends.push({ quote });
          return stickerGate.promise;
        },
      },
    );
    harness.cache.writeState("acc", "mei", { text: "", quote: { messageId: target.id, serverId: target.serverId } }, "drafts");
    const mounted = await mountHook(useTestComposer, { harness, initialReply: target, initialSticker: sticker });
    await mounted.flush(() => {
      mounted.current().send();
    });
    assert.equal(mounted.current().reply, undefined, `${scenario}: sticker reply clears immediately on Send`);
    assert.equal(harness.cache.readState("acc", "mei", "drafts"), null, `${scenario}: cached quote clears immediately on Send`);

    if (scenario === "drop_on_unmount") await mounted.unmount();
    stickerGate.resolve({ sent: false, quoteRefused: scenario === "drop_on_quote_refusal" });
    await new Promise((resolve) => setTimeout(resolve, 20));

    if (scenario === "restore_on_network_error") {
      assert.equal(mounted.current().reply?.message.id, target.id, "mounted non-quote sticker failure restores reply for bound retry");
      await mounted.unmount();
    } else if (scenario === "drop_on_quote_refusal") {
      assert.equal(mounted.current().reply, undefined, "quote-refused sticker does not restore reply");
      await mounted.unmount();
    }
  }
});
