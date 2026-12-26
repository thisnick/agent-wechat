import test from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { dirname } from "node:path";
import { NativeApiError, type NativeMessage, WECHAT_APP_SUBTYPE, WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import { NativeConsumerState } from "./native-consumer-state.ts";
import { acceptNativeEvent, dispatchNativeMessage, nativeMayAnswer, nativeWasMentioned, projectNativeRead, startNativeReadPump } from "./native-monitor.ts";
import { prepareNativeAttachment } from "./native-media.ts";
import { fixture } from "./native-monitor.test-helpers.ts";
test("structured self mentions use exact facts, unknown and display text do not activate", (t) => {
  const value = fixture(t);
  value.message.body = "@Self Name fixture";
  assert.equal(nativeWasMentioned(value.message), false);
  value.message.mentions = { state: "known", userIds: ["different"], self: false, all: null, source: "msgsource.atuserlist" };
  assert.equal(nativeWasMentioned(value.message), false);
  value.message.mentions.all = true;
  assert.equal(nativeWasMentioned(value.message), true);
  value.message.mentions.state = "unknown";
  assert.equal(nativeWasMentioned(value.message), false);
});
test("group mention gate runs before model dispatch and leaves ignored messages unread", async (t) => {
  const value = fixture(t, { group: true });
  assert.equal(await dispatchNativeMessage(value), "ignored");
  assert.equal(value.runs.length, 0);
  assert.equal(value.state.readPending(value.message.threadId), false);
});
test("a known all-members mention satisfies the group gate without a direct self mention", async (t) => {
  const value = fixture(t, { group: true, mention: false });
  value.message.mentions.state = "known";
  value.message.mentions.source = "msgsource.atuserlist";
  value.message.mentions.all = true;
  value.state.accept("2", value.message, "live");
  assert.equal(await dispatchNativeMessage(value), "completed");
  assert.equal(value.runs.length, 1);
  assert.equal(value.runs[0].ctx.WasMentioned, true);
});
test("prepared model harness records exact input custody and read projection separately", async (t) => {
  const value = fixture(t, { readPolicy: "on_model_dispatch" });
  assert.equal(await dispatchNativeMessage(value), "completed");
  assert.equal(value.runs.length, 1);
  assert.equal(value.state.get("m1"), undefined);
  assert.equal(value.state.readPending(value.message.threadId), true);
  assert.match(value.runs[0].ctx.MessageSid, /^wechat-native:a:m1:[a-f0-9]{64}$/);
});
test("application text shares reach model input without media access", async (t) => {
  const value = fixture(t, { readPolicy: "on_model_dispatch" });
  const text = "https://example.invalid/shared?a=1&b=2";
  Object.assign(value.message, { type: 49, appMessageType: 1, body: text });
  await dispatchNativeMessage(value);
  assert.equal(value.runs.length, 1);
  assert.ok(value.runs[0].ctx.BodyForAgent.includes(text));
  assert.equal(value.state.readPending(value.message.threadId), true);
});
test("upload progress notices do not start model work before a final attachment", async (t) => {
  const value = fixture(t);
  Object.assign(value.message, { type: 49, appMessageType: 74, body: "[File uploading] report.pdf" });
  assert.equal(await dispatchNativeMessage(value), "ignored");
  assert.equal(value.runs.length, 0);
  assert.equal(value.state.readPending(value.message.threadId), false);
});
test("upload notices, Relative Cards and transfer variants (131, 2002, 2011) never start model work", async (t) => {
  for (const appMessageType of [131, 2002, 2011]) {
    const value = fixture(t);
    Object.assign(value.message, { type: 49, appMessageType, body: null, summary: undefined });
    assert.equal(await dispatchNativeMessage(value), "ignored", String(appMessageType));
    assert.equal(value.runs.length, 0, String(appMessageType));
    assert.equal(value.state.readPending(value.message.threadId), false, String(appMessageType));
    const params = { account: value.account, cfg: value.cfg, core: value.core };
    assert.equal(await nativeMayAnswer({ ...value.message, threadId: "u" }, params), false, String(appMessageType));
  }
});
test("pats stay in history and never start model work", async (t) => {
  const value = fixture(t);
  const summary = { kind: "pat" as const, fromId: "wxid_alice", pattedId: "self", targetsSelf: true, template: `"\${wxid_alice}" tickled me` };
  Object.assign(value.message, { type: 49, appMessageType: 62, body: '"Alice" tickled me', summary });
  assert.equal(await dispatchNativeMessage(value), "ignored");
  assert.equal(value.runs.length, 0);
});
test("transfers and red packets do not auto-start model work, while rich summaries reach the model", async (t) => {
  for (const [appMessageType, summary] of [
    [2000, { kind: "transfer", status: "pending", amountText: "¥0.01", isGroup: false }],
    [2001, { kind: "red_packet", scene: "ordinary", status: "unknown", greeting: "Best wishes" }],
  ] as const) {
    const value = fixture(t);
    Object.assign(value.message, { type: 49, appMessageType, body: null, summary });
    assert.equal(await dispatchNativeMessage(value), "ignored");
    assert.equal(value.runs.length, 0);
  }
  const mp = fixture(t, { readPolicy: "on_model_dispatch" });
  const summary = { kind: "mini_program" as const, appName: "Coffee Express", title: "Group order", isProfileCard: false };
  const miniProgram = {
    appId: "wx0123456789abcdef",
    appUsername: "gh_0123456789ab@app",
    pagePath: "pages/detail/index.html?waybillCode=DEMO123",
    hasShareToken: true,
  };
  Object.assign(mp.message, { type: 49, appMessageType: 33, body: "[Mini Program]\nCoffee Express\nGroup order", summary, miniProgram });
  assert.equal(await dispatchNativeMessage(mp), "completed");
  assert.match(mp.runs[0].ctx.BodyForAgent, /\[Mini Program · Coffee Express\]/);
  const inboundContext = JSON.stringify(mp.runs[0].ctx);
  for (const hidden of ["wx0123456789abcdef", "gh_0123456789ab@app", "pages/detail/index.html", "DEMO123", "hasShareToken", "miniProgram"]) {
    assert.ok(!mp.runs[0].ctx.BodyForAgent.includes(hidden), `inbound model text leaked ${hidden}`);
    assert.ok(!inboundContext.includes(hidden), `inbound model context leaked ${hidden}`);
  }
  assert.equal(mp.state.readPending(mp.message.threadId), true);
  // List read omitting single-read `miniProgram` still matches single-message recheck carrying it
  // because `summary` stays identical (preserving compatibility with already released extensions),
  // including when a Mini Program card enters group history before a mention.
  const group = fixture(t, { group: true, mention: true, readPolicy: "on_model_dispatch" });
  const mpInHistory: NativeMessage = {
    ...group.message,
    id: "mp-hist",
    serverId: "9007199254740998",
    type: 49,
    appMessageType: 33,
    body: "[Mini Program]\nCoffee Express\nGroup order",
    summary,
    mentions: { state: "unknown", userIds: [], self: null, all: null, source: null },
  };
  group.store.set(mpInHistory.id, mpInHistory);
  group.store.delete(group.message.id);
  group.store.set(group.message.id, { ...group.message, body: "What was that link?" });
  const baseMessage = group.client.message;
  group.client.message = async (accountId, id) => {
    const found = await baseMessage(accountId, id);
    return id === mpInHistory.id ? { ...found, miniProgram } : found;
  };
  assert.equal(await dispatchNativeMessage(group), "completed");
  assert.equal(group.runs.length, 1);
  assert.match(group.runs[0].ctx.BodyForAgent, /\[Mini Program · Coffee Express\]/);
  for (const hidden of ["wx0123456789abcdef", "gh_0123456789ab@app", "pages/detail/index.html", "DEMO123", "hasShareToken", "miniProgram"]) {
    assert.ok(!JSON.stringify(group.runs[0].ctx).includes(hidden), `group history context leaked ${hidden}`);
  }
  const stale = fixture(t);
  Object.assign(stale.message, { type: 49, appMessageType: 33, body: "[Mini Program]\nCoffee Express\nGroup order", summary });
  stale.client.message = async () => ({ ...stale.message, summary: { ...summary, title: "Changed" } });
  assert.equal(await dispatchNativeMessage(stale), "needs_review");
});

test("incoming contact cards reach the model, survive recipientRef rotation, and enter group history", async (t) => {
  for (const [type, summary, expected] of [
    [
      42,
      {
        kind: "contact_card" as const,
        cardKind: "personal" as const,
        nickname: "Alice Lin",
        username: "wxid_alice",
        alias: "alice_wx",
        region: "Shanghai",
        contactId: "wxid_alice",
        avatarAvailable: true,
        recipientRef: "tok_1",
      },
      "[Contact card (Personal)] Alice Lin (WeChat ID: alice_wx · Username: wxid_alice · Region: Shanghai)",
    ],
    [
      42,
      {
        kind: "contact_card" as const,
        cardKind: "official_account" as const,
        nickname: "WeChat Team",
        username: "gh_example",
        verified: true,
        certInfo: "Official support",
      },
      "[Contact card (Official Account)] WeChat Team (Verified · Official support · Username: gh_example)",
    ],
    [
      66,
      { kind: "contact_card" as const, cardKind: "wecom" as const, nickname: "Chen Wei", username: "chenwei@openim", organization: "Acme Corp" },
      "[Contact card (WeCom)] Chen Wei (Acme Corp · Username: chenwei@openim)",
    ],
    [
      67,
      {
        kind: "contact_card" as const,
        cardKind: "customer_support" as const,
        nickname: "Support Desk",
        username: "desk@kefu.openim",
        organization: "Help Center",
      },
      "[Contact card (Customer Support)] Support Desk (Help Center · Username: desk@kefu.openim)",
    ],
  ] as const) {
    const value = fixture(t, { readPolicy: "on_model_dispatch" });
    Object.assign(value.message, { type, body: `[Shared contact]\n${summary.nickname}`, summary });
    assert.equal(await nativeMayAnswer(value.message, value), true);
    let reads = 0;
    value.client.message = async () => ({
      ...value.message,
      summary: { ...summary, ...(summary.cardKind === "personal" ? { recipientRef: `tok_${++reads}`, avatarAvailable: reads % 2 === 0 } : {}) },
    });
    assert.equal(await dispatchNativeMessage(value), "completed");
    assert.equal(value.runs.length, 1);
    assert.equal(value.runs[0].ctx.BodyForAgent, expected);
    assert.ok(!value.runs[0].ctx.BodyForAgent.includes("tok_"));
    assert.equal(value.state.readPending(value.message.threadId), true);
  }

  // Genuine card payload changes still hold delivery for review.
  const tampered = fixture(t);
  const personal = { kind: "contact_card" as const, cardKind: "personal" as const, nickname: "Alice Lin", alias: "alice_wx", recipientRef: "tok_a" };
  Object.assign(tampered.message, { type: 42, body: "[Shared contact]\nAlice Lin", summary: personal });
  tampered.client.message = async () => ({ ...tampered.message, summary: { ...personal, nickname: "Different Person" } });
  assert.equal(await dispatchNativeMessage(tampered), "needs_review");
  assert.equal(tampered.runs.length, 0);

  // Malformed contact cards without a parsed contact_card summary remain ignored.
  for (const type of [42, 66, 67]) {
    const malformed = fixture(t);
    Object.assign(malformed.message, { type, body: null, summary: undefined });
    assert.equal(await nativeMayAnswer(malformed.message, malformed), false);
    assert.equal(await dispatchNativeMessage(malformed), "ignored");
    assert.equal(malformed.runs.length, 0);
  }

  // Unmentioned contact cards in a group stay unread until a mention, then appear in group history
  // even when the list read omits recipientRef and the single-message recheck adds one.
  const group = fixture(t, { group: true, mention: true, readPolicy: "on_model_dispatch" });
  const cardInHistory: NativeMessage = {
    ...group.message,
    id: "card-hist",
    serverId: "9007199254740998",
    type: 42,
    body: "[Shared contact]\nLin Mei",
    summary: { kind: "contact_card", cardKind: "personal", nickname: "Lin Mei", region: "San Francisco, California" },
    mentions: { state: "unknown", userIds: [], self: null, all: null, source: null },
  };
  assert.equal(await nativeMayAnswer(cardInHistory, group), false);
  group.store.set(cardInHistory.id, cardInHistory);
  group.store.delete(group.message.id);
  group.store.set(group.message.id, { ...group.message, body: "Who is this?" });
  const baseMessage = group.client.message;
  group.client.message = async (accountId, id) => {
    const found = await baseMessage(accountId, id);
    if (id === cardInHistory.id && found.summary?.kind === "contact_card") {
      return { ...found, summary: { ...found.summary, recipientRef: "fresh_single_read_token" } };
    }
    return found;
  };
  assert.equal(await dispatchNativeMessage({ ...group, message: group.store.get(group.message.id)! }), "completed");
  assert.equal(group.runs.length, 1);
  assert.match(group.runs[0].ctx.BodyForAgent, /\[Contact card \(Personal\)\] Lin Mei \(Region: San Francisco, California\)/);
  assert.match(group.runs[0].ctx.BodyForAgent, /Who is this\?/);
  assert.ok(!group.runs[0].ctx.BodyForAgent.includes("fresh_single_read_token"));
});

test("forwarded chat history batches (49/19 and 49/40) reach the model and confirm read receipts", async (t) => {
  for (const appMessageType of [19, 40]) {
    const body = "[Chat History] Team chat\nAlice: First message\nBob: Second message";
    for (const group of [false, true]) {
      const value = fixture(t, { group, readPolicy: "on_model_dispatch" });
      Object.assign(value.message, { type: 49, appMessageType, body });
      assert.equal(await nativeMayAnswer(value.message, value), !group);
      assert.equal(await dispatchNativeMessage(value), group ? "ignored" : "completed");
      assert.equal(value.runs.length, group ? 0 : 1);
      if (!group) {
        assert.equal(value.runs[0].ctx.BodyForAgent, body);
        assert.equal(value.state.readPending(value.message.threadId), true);
      }
    }
  }
  const empty40 = fixture(t, { readPolicy: "on_model_dispatch" });
  Object.assign(empty40.message, { type: 49, appMessageType: 40, body: null });
  assert.equal(await dispatchNativeMessage(empty40), "completed");
  assert.match(empty40.runs[0].ctx.BodyForAgent, /Unsupported WeChat app message subtype 40/);
  assert.equal(empty40.state.readPending(empty40.message.threadId), false);
});

test("location context respects mention gates, read policy and source rechecks", async (t) => {
  const location = {
    latitude: 12.5,
    longitude: -45.25,
    wechatLatitude: 12.5,
    wechatLongitude: -45.25,
    name: "Example park",
    address: null,
    scale: null,
    mapType: null,
    poiId: null,
    coordinateSystem: "wgs84" as const,
  };
  const body = "[Location]\nExample park\nLatitude: 12.5\nLongitude: -45.25\nCoordinate system: WGS-84";
  for (const group of [false, true]) {
    const value = fixture(t, { group, readPolicy: "on_model_dispatch" });
    Object.assign(value.message, { type: 48, location, body });
    assert.equal(await dispatchNativeMessage(value), group ? "ignored" : "completed");
    assert.equal(value.runs.length, group ? 0 : 1);
    if (!group) {
      assert.ok(value.runs[0].ctx.BodyForAgent.includes(body));
      assert.equal(value.state.readPending(value.message.threadId), true);
    }
  }
  const stale = fixture(t);
  Object.assign(stale.message, { type: 48, location, body });
  stale.client.message = async () => ({ ...stale.message, location: { ...location, latitude: 13 } });
  assert.equal(await dispatchNativeMessage(stale), "needs_review");
  assert.equal(stale.runs.length, 0);
  const malformed = fixture(t);
  Object.assign(malformed.message, { type: 48, body });
  assert.equal(await dispatchNativeMessage(malformed), "ignored");
});

test("location-sharing subtype 17 supplies a passive notice to the model", async (t) => {
  const value = fixture(t, { readPolicy: "on_model_dispatch" });
  const body = "[Location sharing notice]\nSharing location";
  Object.assign(value.message, { type: 49, appMessageType: 17, body });
  assert.equal(await dispatchNativeMessage(value), "completed");
  assert.ok(value.runs[0].ctx.BodyForAgent.includes(body));
  assert.equal(value.state.readPending(value.message.threadId), true);
});
test("embedded quoted links reach prepared model input without original resolution", async (t) => {
  const value = fixture(t, { readPolicy: "on_model_dispatch" });
  const link = "[Link] Article title\nArticle description\nhttps://example.com/article?a=1&b=2";
  Object.assign(value.message, {
    type: 49,
    appMessageType: 57,
    body: "Explain this article",
    quote: { serverId: "42", type: 49, appMessageType: 5, state: "embedded", senderId: "u", embeddedText: link },
  });
  assert.equal(await dispatchNativeMessage(value), "completed");
  assert.ok(value.runs[0].ctx.BodyForAgent.includes(link));
  assert.ok(value.runs[0].ctx.BodyForAgent.includes("Explain this article"));
  assert.equal(value.state.readPending(value.message.threadId), true);
});
test("unsupported embedded media quotes dispatch their comment instead of requiring review", async (t) => {
  for (const type of [34, 43, 49]) {
    const value = fixture(t);
    Object.assign(value.message, {
      type: 49,
      appMessageType: 57,
      body: "Explain this attachment",
      quote: { serverId: "42", type, appMessageType: type === 49 ? 6 : undefined, state: "unsupported", senderId: "u" },
    });
    assert.equal(await dispatchNativeMessage(value), "completed");
    assert.match(value.runs[0].ctx.BodyForAgent, /Explain this attachment/);
    assert.match(value.runs[0].ctx.BodyForAgent, /attachment unavailable/);
  }
});
test("media replies still dispatch when the original disappears during preparation", async (t) => {
  for (const type of [WECHAT_MESSAGE_TYPE.IMAGE, WECHAT_MESSAGE_TYPE.VIDEO, WECHAT_MESSAGE_TYPE.STICKER]) {
    const value = fixture(t);
    const quote = { serverId: "42", type: WECHAT_MESSAGE_TYPE.TEXT, state: "missing", senderId: "author", direction: "incoming" };
    const message = value.add("2", { ...value.message, id: "reply", type, quote });
    const result = await dispatchNativeMessage({
      ...value,
      message,
      prepareAttachment: async () => {
        value.store.set(message.id, { ...message, quote: undefined });
        return { body: "prepared media", pending: false };
      },
    });
    assert.equal(result, "completed");
    assert.equal(value.runs.length, 1);
    assert.match(value.runs[0].ctx.BodyForAgent, /prepared media/);
  }
});
test("a recall of a media reply's original during the model run does not stop the reply's turn", async (t) => {
  const value = fixture(t);
  const quote = { serverId: "42", type: WECHAT_MESSAGE_TYPE.TEXT, state: "missing", senderId: "author", direction: "incoming" };
  const message = value.add("2", { ...value.message, id: "reply", type: WECHAT_MESSAGE_TYPE.STICKER, quote });
  value.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher = async (params: {
    replyOptions: { onPreparedAgentRunStart?: (runId: string) => void };
  }) => {
    value.runs.push(params);
    params.replyOptions.onPreparedAgentRunStart?.("run_1");
    value.state.noteRecall({ threadId: message.threadId, serverId: "42", observedAt: "2026-10-21T12:00:00Z" });
  };
  const result = await dispatchNativeMessage({
    ...value,
    message,
    prepareAttachment: async () => ({ body: "[Reply to text from author]\nprepared sticker", pending: false }),
  });
  assert.equal(result, "completed");
  assert.equal(value.runs.length, 1);
});
test("media rechecks still hold changed targets, lost embedded content and lost app quotes", async (t) => {
  const quote = { serverId: "42", type: WECHAT_MESSAGE_TYPE.TEXT, state: "missing" };
  for (const [type, stored, current] of [
    [WECHAT_MESSAGE_TYPE.IMAGE, quote, { ...quote, serverId: "43" }],
    [WECHAT_MESSAGE_TYPE.STICKER, { ...quote, embeddedText: "excerpt" }, undefined],
    [WECHAT_MESSAGE_TYPE.APP, quote, undefined],
  ] as const) {
    const value = fixture(t);
    const message = value.add("2", {
      ...value.message,
      id: "reply",
      type,
      appMessageType: type === WECHAT_MESSAGE_TYPE.APP ? WECHAT_APP_SUBTYPE.QUOTE_REPLY : undefined,
      quote: stored,
    });
    value.store.set(message.id, { ...message, quote: current });
    assert.equal(await dispatchNativeMessage({ ...value, message }), "needs_review");
    assert.equal(value.runs.length, 0);
  }
});
test("inline quoted recall prevents stale embedded text from reaching the model", async (t) => {
  const value = fixture(t);
  Object.assign(value.message, {
    type: 49,
    appMessageType: 57,
    body: "Current comment",
    quote: { serverId: "42", type: 1, state: "embedded", senderId: "u", embeddedText: "Stale excerpt" },
  });
  let reads = 0;
  value.client.message = async () => (++reads === 1 ? value.message : { ...value.message, quote: { serverId: "42", type: 1, state: "recalled" } });
  await dispatchNativeMessage(value);
  assert.ok(reads >= 2);
  assert.equal(value.runs.length, 0);
  assert.equal(value.state.get("m1")?.dispatchManifest, undefined);
});
test("catchup/import messages are not new automatic model turns or read projections", async (t) => {
  for (const origin of ["catchup", "import", "unknown"]) {
    const value = fixture(t, { origin });
    assert.equal(await dispatchNativeMessage(value), "ignored");
    assert.equal(value.runs.length, 0);
  }
});
test("self-sends from another device or this hub never start a model or mark a chat read", async (t) => {
  for (const origin of ["live", "local_send"]) {
    for (const threadId of ["u", "filehelper"]) {
      const value = fixture(t, { origin });
      const own = value.add("2", { ...value.message, id: "own", serverId: "2", direction: "outgoing", senderId: "sim_self", threadId }, origin);
      assert.equal(await dispatchNativeMessage({ ...value, message: own }), "ignored");
      assert.equal(value.runs.length, 0);
      assert.equal(value.state.readPending(threadId), false);
    }
  }
});
test("released SDK missing prepared hook leaves read unchanged and records uncertainty", async (t) => {
  const value = fixture(t, { readPolicy: "on_model_dispatch" });
  value.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher = async () => {};
  assert.equal(await dispatchNativeMessage(value), "completed");
  assert.equal(value.state.readPending(value.message.threadId), false);
  assert.equal(value.state.get("m1")?.handoffUnconfirmed, true);
});
test("default inbound read is durable after normal handling without any model callback", async (t) => {
  const value = fixture(t);
  value.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher = async (params: any) => {
    assert.equal(params.replyOptions.onPreparedAgentRunStart, undefined);
    assert.equal(value.state.readPending(value.message.threadId), false);
    value.runs.push(params);
  };
  assert.equal(await dispatchNativeMessage(value), "completed");
  const reopened = new NativeConsumerState(dirname(value.state.file), "s", "a");
  assert.equal(reopened.readPending("u"), true);
  assert.equal(reopened.get("m1"), undefined);
  let requests = 0;
  value.client.threads = async () => ({ items: [{ id: "u", readStateVersion: "1" } as any], nextCursor: null, sourceGeneration: "g", coverage: {} });
  value.client.markRead = async () => {
    requests++;
    return { phoneNotification: { state: "accepted" } };
  };
  await projectNativeRead(value.client, "a", reopened);
  await projectNativeRead(value.client, "a", reopened);
  assert.equal(reopened.readPending("u"), false);
  assert.equal(await dispatchNativeMessage({ ...value, state: reopened }), "needs_review");
  assert.equal(requests, 1);
  assert.equal(value.runs.length, 1);
});
test("inbound commands queue a thread read without starting a model", async (t) => {
  const value = fixture(t, { readPolicy: "on_inbound" });
  value.message.body = "/status";
  value.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher = async (params: any) => {
    assert.equal(params.ctx.CommandBody, "/status");
    assert.equal(params.replyOptions.onPreparedAgentRunStart, undefined);
  };
  assert.equal(await dispatchNativeMessage(value), "completed");
  assert.equal(value.state.readPending(value.message.threadId), true);
  assert.equal(value.state.get("m1"), undefined);
});
test("never policy does not queue an inbound read", async (t) => {
  const value = fixture(t, { readPolicy: "never" });
  value.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher = async () => {};
  assert.equal(await dispatchNativeMessage(value), "completed");
  assert.equal(value.state.readPending(value.message.threadId), false);
  assert.equal(value.state.get("m1"), undefined);
});
test("failed or interrupted inbound handling stays unread without automatic replay", async (t) => {
  for (const throws of [false, true]) {
    const value = fixture(t);
    value.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher = async (params: any) => {
      value.runs.push(params);
      if (throws) throw Error("fixture handler failure");
      params.dispatcherOptions.onError();
    };
    assert.equal(await dispatchNativeMessage(value), "needs_review");
    assert.equal(value.state.readPending(value.message.threadId), false);
    assert.equal(await dispatchNativeMessage(value), "needs_review");
    assert.equal(value.runs.length, 1);
  }
});
test("a command rejected by access checks does not gain an inbound read from its denial reply", async (t) => {
  const value = fixture(t);
  value.core.channel.inbound.ingress.resolveStable = async () => ({
    ingress: { admission: "skip", reasonCode: "control_command_unauthorized" },
    activationAccess: {},
    commandAccess: { authorized: false },
  });
  assert.equal(await dispatchNativeMessage(value), "completed");
  assert.equal(value.runs.length, 1);
  assert.equal(value.state.readPending(value.message.threadId), false);
});
test("failure after prepared handoff retains read receipt and prevents model replay", async (t) => {
  const value = fixture(t, { readPolicy: "on_model_dispatch" });
  value.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher = async (params: any) => {
    params.replyOptions.onPreparedAgentRunStart("run_1");
    throw new Error("provider failed after handoff");
  };
  assert.equal(await dispatchNativeMessage(value), "needs_review");
  assert.equal(value.state.readPending(value.message.threadId), true);
  assert.equal(await dispatchNativeMessage(value), "needs_review");
});
test("queued native reply waits for accepted without submitting a second send", async (t) => {
  const value = fixture(t, { readPolicy: "on_model_dispatch" });
  let submissions = 0;
  let inspections = 0;
  value.client.sendText = async () => {
    submissions++;
    return { id: "send_1", state: "queued" } as any;
  };
  value.client.send = async (_account, sendId, signal) => {
    assert.equal(sendId, "send_1");
    assert.equal(signal?.aborted, false);
    return { id: "send_1", state: ++inspections === 1 ? "submitting" : "accepted" } as any;
  };
  value.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher = async (params: any) => {
    params.replyOptions.onPreparedAgentRunStart("run_1");
    await params.dispatcherOptions.deliver({ text: "reply fixture" });
  };
  assert.equal(await dispatchNativeMessage(value), "completed");
  assert.equal(submissions, 1);
  assert.equal(inspections, 2);
  assert.equal(value.state.get("m1"), undefined);
});
test("queued native reply ending needs_review retains uncertainty without resend", async (t) => {
  const value = fixture(t, { readPolicy: "on_model_dispatch" });
  let submissions = 0;
  let inspections = 0;
  value.client.sendText = async () => {
    submissions++;
    return { id: "send_1", state: "queued" } as any;
  };
  value.client.send = async () => {
    inspections++;
    return { id: "send_1", state: "needs_review" } as any;
  };
  value.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher = async (params: any) => {
    params.replyOptions.onPreparedAgentRunStart("run_1");
    await params.dispatcherOptions.deliver({ text: "reply fixture" });
  };
  assert.equal(await dispatchNativeMessage(value), "needs_review");
  assert.equal(await dispatchNativeMessage(value), "needs_review");
  assert.equal(submissions, 1);
  assert.equal(inspections, 1);
  assert.equal(value.state.readPending(value.message.threadId), true);
});
test("buffered group replies retain structured mention IDs instead of dropping them", async (t) => {
  const value = fixture(t, { group: true, mention: true }),
    calls: unknown[][] = [];
  value.client.sendText = (async (...args: unknown[]) => {
    calls.push(args);
    return { id: "send_mentions", accountId: "a", destination: value.message.threadId, state: "accepted" };
  }) as any;
  value.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher = async (params: any) => {
    await params.dispatcherOptions.deliver({ text: "please check", channelData: { "agent-wechat": { mentions: { userIds: ["wxid_member"] } } } });
  };
  assert.equal(await dispatchNativeMessage(value), "completed");
  assert.equal(calls.length, 1);
  assert.deepEqual(calls[0][4], { mentions: { userIds: ["wxid_member"] } });
  assert.match(calls[0][3] as string, /^[a-f0-9]{64}$/);
});
test("buffered quoted group replies retain both the source identity and mention recipients", async (t) => {
  const value = fixture(t, { group: true, mention: true }),
    calls: unknown[][] = [];
  value.client.sendText = (async (...args: unknown[]) => {
    calls.push(args);
    return { id: "send_quoted_mentions", accountId: "a", destination: value.message.threadId, state: "accepted" };
  }) as any;
  value.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher = async (params: any) => {
    await params.dispatcherOptions.deliver({
      text: "please check",
      replyToId: value.message.id,
      channelData: { "agent-wechat": { mentions: { userIds: ["wxid_member"] } } },
    });
  };
  assert.equal(await dispatchNativeMessage(value), "completed");
  assert.equal(calls.length, 1);
  assert.deepEqual(calls[0][4], { quote: { messageId: value.message.id, serverId: value.message.serverId }, mentions: { userIds: ["wxid_member"] } });
});
test("buffered reply mention conflicts fail before any message or attachment send", async (t) => {
  for (const payload of [
    { text: "hi", mediaUrl: "/fixture/a.png" },
    { text: "hi", audioAsVoice: true },
  ]) {
    const value = fixture(t, { group: true, mention: true });
    let sends = 0;
    value.client.sendText = async () => {
      sends++;
      throw Error("must not send");
    };
    value.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher = async (params: any) => {
      await params.dispatcherOptions.deliver({ ...payload, channelData: { "agent-wechat": { mentions: { all: true } } } });
    };
    assert.equal(await dispatchNativeMessage(value), "needs_review");
    assert.equal(sends, 0);
  }
});
test("whole-thread read CAS refreshes version without sending message IDs", async (t) => {
  const value = fixture(t);
  value.add("2", { ...value.message, id: "gap", serverId: "2" });
  await dispatchNativeMessage(value);
  const requests: any[] = [];
  let attempt = 0;
  value.client.threads = async () => ({
    items: [{ id: "u", readStateVersion: String(attempt) } as any],
    nextCursor: null,
    sourceGeneration: "g",
    coverage: {},
  });
  value.client.markRead = async (_account, threadId, expectedVersion) => {
    requests.push({ threadId, expectedVersion });
    if (attempt++ === 0) throw new NativeApiError(409, "conflict");
    return {};
  };
  await projectNativeRead(value.client, "a", value.state);
  assert.deepEqual(requests, [
    { threadId: "u", expectedVersion: "0" },
    { threadId: "u", expectedVersion: "1" },
  ]);
  assert.equal(value.state.get("gap")?.state, "received");
  assert.equal(value.state.readPending(value.message.threadId), false);
});
test("one thread read settles every request in the thread and retains remote uncertainty without retry", async (t) => {
  const value = fixture(t);
  await dispatchNativeMessage(value);
  const second = value.add("2", { ...value.message, id: "m2", serverId: "2" });
  assert.equal(await dispatchNativeMessage({ ...value, message: second }), "completed");
  let requests = 0;
  value.client.threads = async () => ({ items: [{ id: "u", readStateVersion: "v" } as any], nextCursor: null, sourceGeneration: "g", coverage: {} });
  value.client.markRead = async (_account, threadId, expectedVersion) => {
    requests++;
    assert.equal(threadId, "u");
    assert.equal(expectedVersion, "v");
    return { phoneReceiptSent: false, phoneNotification: { state: "needs_review", retryable: false } };
  };
  await projectNativeRead(value.client, "a", value.state);
  await projectNativeRead(value.client, "a", value.state);
  assert.equal(requests, 1);
  assert.equal(value.state.readPending("u"), false);
});
test("rejected group media never reaches retrieval, transcription or the model", async (t) => {
  const value = fixture(t, { group: true });
  value.message.type = 34;
  value.message.body = null;
  let preparations = 0;
  assert.equal(
    await dispatchNativeMessage({
      ...value,
      prepareAttachment: async () => {
        preparations++;
        throw Error("must not prepare");
      },
    }),
    "ignored",
  );
  assert.equal(preparations, 0);
  assert.equal(value.runs.length, 0);
  assert.equal(value.state.readPending(value.message.threadId), false);
});
test("pending native media keeps dispatch custody without model or read receipt", async (t) => {
  const value = fixture(t);
  value.message.type = 3;
  value.message.body = "<private transport XML>";
  assert.equal(await dispatchNativeMessage({ ...value, prepareAttachment: async () => ({ body: "image pending", pending: true }) }), "pending");
  assert.equal(value.runs.length, 0);
  assert.equal(value.state.get("m1")?.state, "received");
  assert.equal(value.state.readPending(value.message.threadId), false);
});
test("incoming download status failures recover after ten minutes and media.ready without a second transfer", async (t) => {
  let clock = 0;
  t.mock.method(Date, "now", () => clock);
  for (const failureStage of ["initial", "later"]) {
    clock = 0;
    const value = fixture(t);
    value.message.type = 49;
    value.message.appMessageType = 6;
    value.message.body = null;
    const source = Buffer.from("%PDF-synthetic-small-file"),
      sha256 = createHash("sha256").update(source).digest("hex");
    let transfers = 0,
      polls = 0,
      attached = false,
      ready = false,
      failStatus = true;
    Object.assign(value.client, {
      mediaAssets: async () => ({
        items: [
          {
            id: "file-asset",
            accountId: "a",
            messageId: value.message.id,
            kind: "file",
            variant: "original",
            actualVariant: ready ? "original" : null,
            state: ready ? "available" : "pending",
            byteLength: source.length,
            sha256,
            filename: "synthetic.pdf",
            jobId: attached ? "download-job" : null,
          },
        ],
      }),
      transferMedia: async () => {
        transfers++;
        attached = true;
        return { id: "download-job", accountId: "a", assetId: "file-asset", kind: "download", state: "running" };
      },
      job: async (_account: string, id: string) => {
        polls++;
        assert.equal(id, "download-job");
        if (failStatus) {
          failStatus = false;
          throw new TypeError("synthetic network interruption");
        }
        return { id, accountId: "a", assetId: "file-asset", kind: "download", state: ready ? "available" : "running" };
      },
      mediaContentStream: async () => ({
        contentType: "application/pdf",
        stream: (async function* () {
          yield new Uint8Array(source);
        })(),
        cancel: async () => {},
      }),
    });
    const saveMediaStream: any = async (stream: AsyncIterable<Uint8Array>) => {
      let size = 0;
      for await (const chunk of stream) size += chunk.byteLength;
      return { id: "pdf", path: "/managed/synthetic.pdf", size };
    };
    const params = {
      ...value,
      prepareAttachment: (input: Parameters<typeof prepareNativeAttachment>[0]) =>
        prepareNativeAttachment({ ...input, saveMediaStream, ...(failureStage === "later" && transfers === 0 ? { waitMs: 0 } : {}) }),
    };
    assert.equal(await dispatchNativeMessage(params), "pending");
    if (failureStage === "later") assert.equal(await dispatchNativeMessage(params), "pending");
    assert.equal(polls, 1);
    assert.equal(transfers, 1);
    assert.equal(value.runs.length, 0);
    assert.equal(value.state.get(value.message.id)?.state, "received");
    assert.equal(value.state.readPending(value.message.threadId), false);
    clock = 10 * 60000;
    assert.equal(await dispatchNativeMessage(params), "pending");
    assert.equal(polls, 2);
    assert.equal(transfers, 1);
    assert.equal(value.state.get(value.message.id)?.state, "received");
    ready = true;
    await acceptNativeEvent(value.client, "a", value.state, {
      cursor: "2",
      kind: "media.ready",
      data: { accountId: "a", assetId: "file-asset", jobId: "download-job" },
      createdAt: "2026-10-22T12:10:00Z",
    });
    assert.equal(await dispatchNativeMessage(params), "completed");
    assert.equal(transfers, 1);
    assert.equal(value.runs.length, 1);
    assert.equal(value.state.get(value.message.id), undefined);
    assert.deepEqual(
      value.runs[0].ctx.Attachments.map((attachment: any) => attachment.path),
      ["/managed/synthetic.pdf"],
    );
  }
});
test("verified native media path is included in the correlated prepared model input", async (t) => {
  const value = fixture(t, { readPolicy: "on_model_dispatch" });
  value.message.type = 3;
  value.message.body = "<private transport XML>";
  assert.equal(
    await dispatchNativeMessage({
      ...value,
      prepareAttachment: async () => ({
        body: "<media:image>",
        pending: false,
        mediaPath: "/managed/fixture.png",
        mediaMime: "image/png",
        attachment: { kind: "image", status: "ready", filename: "fixture.png", path: "/managed/fixture.png", mime: "image/png" },
        suppliedAssets: [
          {
            id: "asset",
            sha256: "0".repeat(64),
            byteLength: 10,
            mime: "image/png",
            path: "/managed/fixture.png",
            role: "model_image",
            kind: "image",
            runtimeMedia: true,
            contextRole: "trigger",
          },
        ],
      }),
    }),
    "completed",
  );
  assert.equal(value.runs[0].ctx.MediaPath, undefined);
  assert.equal(value.runs[0].ctx.BodyForAgent, "<media:image>");
  assert.deepEqual(
    value.runs[0].ctx.media.map((fact: any) => [fact.path, fact.url, fact.contentType, fact.kind, fact.fileName, fact.messageId, fact.hydrationSuppressed]),
    [["/managed/fixture.png", "/managed/fixture.png", "image/png", "image", "fixture.png", "m1", undefined]],
  );
  assert.equal(value.state.readPending(value.message.threadId), true);
  assert.equal(value.state.get("m1"), undefined);
});
test("a received document reaches OpenClaw as a media fact and is named, not pathed, in the text", async (t) => {
  const value = fixture(t);
  value.message.type = 49;
  value.message.appMessageType = 6;
  value.message.body = "招标文件.doc";
  const source = Buffer.from("synthetic word document"),
    sha256 = createHash("sha256").update(source).digest("hex");
  Object.assign(value.client, {
    mediaAssets: async () => ({
      items: [
        {
          id: "doc-asset",
          accountId: "a",
          messageId: "m1",
          kind: "file",
          variant: "original",
          actualVariant: "original",
          state: "available",
          byteLength: source.length,
          sha256,
          filename: "招标文件.doc",
          jobId: null,
        },
      ],
    }),
    mediaContentStream: async () => ({
      contentType: "application/msword",
      stream: (async function* () {
        yield new Uint8Array(source);
      })(),
      cancel: async () => {},
    }),
  });
  const saveMediaStream: any = async (stream: AsyncIterable<Uint8Array>) => {
    let size = 0;
    for await (const chunk of stream) size += chunk.byteLength;
    return { id: "doc", path: "/managed/招标文件---1.doc", size };
  };
  assert.equal(await dispatchNativeMessage({ ...value, prepareAttachment: (input) => prepareNativeAttachment({ ...input, saveMediaStream }) }), "completed");
  const ctx = value.runs[0].ctx;
  assert.equal(ctx.BodyForAgent, "[File: 招标文件.doc]");
  assert.equal(ctx.MediaPath, undefined);
  assert.deepEqual(
    ctx.media.map((fact: any) => [fact.path, fact.url, fact.contentType, fact.kind, fact.fileName, fact.messageId, fact.hydrationSuppressed]),
    [["/managed/招标文件---1.doc", "/managed/招标文件---1.doc", "application/msword", "document", "招标文件.doc", "m1", undefined]],
  );
});
test("a voice note is marked transcribed only when its transcript is in the text", async (t) => {
  for (const transcript of ["synthetic transcript", ""]) {
    const value = fixture(t);
    value.message.type = 34;
    value.message.body = null;
    value.core.mediaUnderstanding = { transcribeAudioFile: async () => ({ text: transcript }) };
    const prepareAttachment: any = async () => ({
      body: "<media:audio>",
      pending: false,
      attachment: { kind: "audio", status: "ready", filename: "voice.mp3", path: "/managed/voice.mp3", mime: "audio/mpeg" },
      suppliedAssets: [
        {
          id: "voice",
          sha256: "0".repeat(64),
          byteLength: 10,
          mime: "audio/mpeg",
          path: "/managed/voice.mp3",
          role: "file_reference",
          kind: "audio",
          runtimeMedia: false,
          contextRole: "trigger",
        },
      ],
    });
    assert.equal(await dispatchNativeMessage({ ...value, prepareAttachment }), "completed");
    const ctx = value.runs[0].ctx;
    assert.equal(ctx.BodyForAgent, `<media:audio>\n${transcript ? `[Voice transcript: ${transcript}]` : "[Voice transcription unavailable]"}`);
    // Without a transcript OpenClaw keeps the voice note listed and may transcribe it itself.
    assert.deepEqual(
      ctx.media.map((fact: any) => [fact.kind, fact.transcribed, fact.path]),
      [["audio", !!transcript, "/managed/voice.mp3"]],
    );
  }
});
test("512 MiB file metadata reaches correlated dispatch and one excess byte stops before model handoff", async (t) => {
  for (const excess of [0, 1]) {
    const value = fixture(t, { readPolicy: "on_model_dispatch" });
    value.message.type = 49;
    value.message.appMessageType = 6;
    value.message.body = null;
    const byteLength = 512 * 1024 * 1024 + excess;
    // The turn record is removed when the turn finishes; look at it during the run.
    let custody: any;
    const run = value.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher;
    value.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher = async (params: any) => {
      await run(params);
      custody = structuredClone(value.state.get(value.message.id));
    };
    const result = await dispatchNativeMessage({
      ...value,
      prepareAttachment: async () => ({
        body: "[File: large.pdf]",
        pending: false,
        attachment: { kind: "file", status: "ready", filename: "large.pdf", path: "/managed/large.pdf", mime: "application/pdf" },
        suppliedAssets: [
          {
            id: "large-file-asset",
            sha256: "0".repeat(64),
            byteLength,
            mime: "application/pdf",
            path: "/managed/large.pdf",
            role: "file_reference",
            kind: "file",
            runtimeMedia: false,
            contextRole: "trigger",
          },
        ],
      }),
    });
    assert.equal(result, excess ? "needs_review" : "completed");
    assert.equal(value.runs.length, excess ? 0 : 1);
    assert.equal(value.state.readPending(value.message.threadId), !excess);
    if (!excess) {
      const asset = custody.dispatchManifest.assets[0];
      assert.equal(asset.byteLength, byteLength);
      assert.equal(asset.role, "file_reference");
      assert.equal(asset.runtimeMedia, false);
      assert.equal(custody.runId, "run_1");
    }
  }
});
test("media preparation failure cannot record a prepared input or mark read", async (t) => {
  const value = fixture(t);
  value.message.type = 3;
  assert.equal(
    await dispatchNativeMessage({
      ...value,
      prepareAttachment: async () => {
        throw Error("integrity failure");
      },
    }),
    "needs_review",
  );
  assert.equal(value.runs.length, 0);
  assert.equal(value.state.readPending(value.message.threadId), false);
});

test("late media receipt retries its whole-thread read during quiet SSE without another model turn", async (t) => {
  const value = fixture(t);
  value.state.update("m1", { state: "dispatching" });
  let requests = 0,
    failures = 0;
  value.client.threads = async () => ({ items: [{ id: "u", readStateVersion: "1" } as any], nextCursor: null, sourceGeneration: "g", coverage: {} });
  value.client.markRead = async (_account, threadId, expectedVersion) => {
    assert.equal(threadId, "u");
    assert.equal(expectedVersion, "1");
    if (++requests === 1) throw Error("lost response");
    return {};
  };
  const stop = startNativeReadPump(
    () => projectNativeRead(value.client, "a", value.state),
    () => {
      failures++;
    },
    5,
  );
  t.after(stop);
  await new Promise((resolve) => setTimeout(resolve, 15));
  assert.equal(requests, 0);
  value.state.preparedCallback(["m1"], "on_model_dispatch")("late-media-run");
  for (let attempt = 0; attempt < 50 && value.state.readPending("u"); attempt++) await new Promise((resolve) => setTimeout(resolve, 5));
  assert.equal(requests, 2);
  assert.equal(failures, 1);
  assert.equal(value.state.readPending(value.message.threadId), false);
  assert.equal(value.runs.length, 0);
  stop();
  const before = requests;
  await new Promise((resolve) => setTimeout(resolve, 15));
  assert.equal(requests, before);
});

test("buffered replies put quote on photo/video and batch sends, quote text for file replies, and refuse uncaptioned file replies", async (t) => {
  const { mkdtemp, rm, writeFile } = await import("node:fs/promises");
  const { tmpdir } = await import("node:os");
  const { join } = await import("node:path");
  const dir = await mkdtemp(join(tmpdir(), "wechat-monitor-media-reply-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const photo = join(dir, "photo.png");
  const clip = join(dir, "clip.mp4");
  const doc = join(dir, "report.pdf");
  const doc2 = join(dir, "appendix.pdf");
  const voice = join(dir, "note.opus");
  const voice2 = join(dir, "note2.opus");
  await writeFile(photo, Buffer.from("synthetic-png"));
  await writeFile(clip, Buffer.from("synthetic-mp4"));
  await writeFile(doc, Buffer.from("%PDF-1.4"));
  await writeFile(doc2, Buffer.from("%PDF-1.4-2"));
  await writeFile(voice, Buffer.from("OggS-1"));
  await writeFile(voice2, Buffer.from("OggS-2"));

  const attachMediaMocks = (
    value: ReturnType<typeof fixture>,
    record: {
      media: Array<import("@agent-wechat/shared").MediaSendRequest>;
      batches: Array<Omit<import("@agent-wechat/shared").MediaBatchSendRequest, "kind">>;
      texts: Array<{ text: string; options?: import("@agent-wechat/shared").NativeTextSendOptions | import("@agent-wechat/shared").QuoteSendReference }>;
    },
    options: { dropFirstReceipt?: boolean } = {},
  ) => {
    let uploads = 0;
    let dropNextReceipt = options.dropFirstReceipt === true;
    const stored = new Map<string, NativeMessage>([
      ["msg_out_1", { ...value.message, id: "msg_out_1", direction: "outgoing", serverId: "9007199254741201" }],
      ["msg_out_2", { ...value.message, id: "msg_out_2", direction: "outgoing", serverId: "9007199254741202" }],
    ]);
    const originalMessage = value.client.message.bind(value.client);
    value.client.message = async (accountId, messageId) => {
      const found = stored.get(messageId);
      if (found) return found;
      return originalMessage(accountId, messageId);
    };
    value.client.upload = async () => {
      uploads++;
      return { id: `src_${uploads}`, byteLength: 16, sha256: "0".repeat(64) } as unknown as import("@agent-wechat/shared").OwnedMediaSource;
    };
    value.client.sendMedia = async (_accountId, input) => {
      record.media.push(input);
      const drop = dropNextReceipt;
      dropNextReceipt = false;
      return {
        id: "job_single",
        accountId: "a",
        kind: "send",
        state: "accepted",
        phase: "completed",
        attempts: 1,
        cancelRequested: false,
        retryable: false,
        reason: null,
        assetId: null,
        sourceId: input.sourceId,
        threadId: input.threadId,
        serverMessageId: "9007199254741201",
        completedBytes: 16,
        totalBytes: 16,
        result: drop
          ? { profileProjection: "unknown" }
          : input.kind === "voice"
            ? { messageIds: ["msg_out_1"], chunks: [{ state: "accepted", serverMessageId: "9007199254741201" }] }
            : { messageIds: ["msg_out_1"] },
        createdAt: "2026-12-15T00:00:00Z",
        updatedAt: "2026-12-15T00:00:00Z",
      };
    };
    value.client.sendMediaBatch = async (_accountId, input) => {
      record.batches.push(input);
      const batchResult: import("@agent-wechat/shared").MediaBatchResult = {
        messageIds: ["msg_out_1", "msg_out_2"],
        mediaGroup: null,
        items: input.items.map((item, index) => ({
          index,
          kind: item.kind,
          sourceId: item.sourceId,
          jobId: `child_${index}`,
          state: "accepted",
          serverMessageId: index === 0 ? "9007199254741201" : "9007199254741202",
          messageId: index === 0 ? "msg_out_1" : "msg_out_2",
          reason: null,
          retryable: false,
        })),
      };
      return {
        id: "job_batch",
        accountId: "a",
        kind: "send_batch",
        state: "accepted",
        phase: "completed",
        attempts: 1,
        cancelRequested: false,
        retryable: false,
        reason: null,
        assetId: null,
        sourceId: null,
        threadId: input.threadId,
        serverMessageId: null,
        completedBytes: 32,
        totalBytes: 32,
        result: batchResult,
        createdAt: "2026-12-15T00:00:00Z",
        updatedAt: "2026-12-15T00:00:00Z",
      };
    };
    value.client.sendText = async (_accountId, threadId, text, _key, options) => {
      record.texts.push({ text, options });
      return {
        id: "send_txt",
        accountId: "a",
        destination: threadId,
        state: "accepted",
        clientId: "cid_txt",
        localMessageId: "msg_txt",
        serverId: "9007199254741299",
        errorCode: null,
        createdAt: "2026-12-15T00:00:00Z",
      };
    };
  };

  type MonitorSendRecord = {
    media: Array<import("@agent-wechat/shared").MediaSendRequest>;
    batches: Array<Omit<import("@agent-wechat/shared").MediaBatchSendRequest, "kind">>;
    texts: Array<{
      text: string;
      options?: import("@agent-wechat/shared").NativeTextSendOptions | import("@agent-wechat/shared").QuoteSendReference;
    }>;
  };
  const makeRecord = (): MonitorSendRecord => ({ media: [], batches: [], texts: [] });

  // 1. Photo + text reply quotes the photo and sends text unquoted.
  const photoTurn = fixture(t);
  const photoRec = makeRecord();
  attachMediaMocks(photoTurn, photoRec);
  photoTurn.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher = async (params: {
    dispatcherOptions: { deliver: (payload: unknown) => Promise<void> };
  }) => {
    await params.dispatcherOptions.deliver({ text: "Look here", mediaUrl: photo, replyToId: photoTurn.message.id });
  };
  assert.equal(await dispatchNativeMessage(photoTurn), "completed");
  assert.equal(photoRec.media.length, 1);
  assert.deepEqual(photoRec.media[0].quote, { messageId: photoTurn.message.id, serverId: photoTurn.message.serverId });
  assert.deepEqual(photoRec.texts, [{ text: "Look here", options: undefined }]);

  // 2. Photo+video batch reply sends one media_batch with quote and text unquoted.
  const batchTurn = fixture(t);
  const batchRec = makeRecord();
  attachMediaMocks(batchTurn, batchRec);
  batchTurn.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher = async (params: {
    dispatcherOptions: { deliver: (payload: unknown) => Promise<void> };
  }) => {
    await params.dispatcherOptions.deliver({ text: "Both", mediaUrls: [photo, clip], replyToId: batchTurn.message.id });
  };
  assert.equal(await dispatchNativeMessage(batchTurn), "completed");
  assert.equal(batchRec.media.length, 0);
  assert.equal(batchRec.batches.length, 1);
  assert.deepEqual(batchRec.batches[0].quote, { messageId: batchTurn.message.id, serverId: batchTurn.message.serverId });
  assert.deepEqual(batchRec.texts, [{ text: "Both", options: undefined }]);

  // 3. Multi-voice reply without text quotes only the first voice note (no media_batch).
  const voiceTurn = fixture(t);
  const voiceRec = makeRecord();
  attachMediaMocks(voiceTurn, voiceRec);
  voiceTurn.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher = async (params: {
    dispatcherOptions: { deliver: (payload: unknown) => Promise<void> };
  }) => {
    await params.dispatcherOptions.deliver({ text: "", mediaUrls: [voice, voice2], audioAsVoice: true, replyToId: voiceTurn.message.id });
  };
  assert.equal(await dispatchNativeMessage(voiceTurn), "completed");
  assert.equal(voiceRec.batches.length, 0);
  assert.equal(voiceRec.media.length, 2);
  assert.equal(voiceRec.media[0].kind, "voice");
  assert.deepEqual(voiceRec.media[0].quote, { messageId: voiceTurn.message.id, serverId: voiceTurn.message.serverId });
  assert.equal(voiceRec.media[1].kind, "voice");
  assert.equal(voiceRec.media[1].quote, undefined);
  assert.equal(voiceRec.texts.length, 0);

  // 4. Multi-file reply with unconfirmed first receipt still sends remaining file and quoted text.
  const fileTurn = fixture(t);
  const fileRec = makeRecord();
  attachMediaMocks(fileTurn, fileRec, { dropFirstReceipt: true });
  fileTurn.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher = async (params: {
    dispatcherOptions: { deliver: (payload: unknown) => Promise<void> };
  }) => {
    await params.dispatcherOptions.deliver({ text: "Reports attached", mediaUrls: [doc, doc2], replyToId: fileTurn.message.id });
  };
  assert.equal(await dispatchNativeMessage(fileTurn), "completed");
  assert.equal(fileRec.media.length, 2);
  assert.equal(fileRec.media[0].kind, "file");
  assert.equal(fileRec.media[0].quote, undefined);
  assert.equal(fileRec.media[1].kind, "file");
  assert.equal(fileRec.media[1].quote, undefined);
  assert.deepEqual(fileRec.texts, [{ text: "Reports attached", options: { quote: { messageId: fileTurn.message.id, serverId: fileTurn.message.serverId } } }]);

  // 5. Ordinary multi-media without replyTo stays sequential (no media_batch).
  const plainTurn = fixture(t);
  const plainRec = makeRecord();
  attachMediaMocks(plainTurn, plainRec);
  plainTurn.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher = async (params: {
    dispatcherOptions: { deliver: (payload: unknown) => Promise<void> };
  }) => {
    await params.dispatcherOptions.deliver({ text: "Plain both", mediaUrls: [photo, clip] });
  };
  assert.equal(await dispatchNativeMessage(plainTurn), "completed");
  assert.equal(plainRec.batches.length, 0);
  assert.equal(plainRec.media.length, 2);
  assert.deepEqual(plainRec.texts, [{ text: "Plain both", options: undefined }]);

  // 6. File without text refuses before sending anything.
  const badTurn = fixture(t);
  const badRec = makeRecord();
  attachMediaMocks(badTurn, badRec);
  badTurn.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher = async (params: {
    dispatcherOptions: { deliver: (payload: unknown) => Promise<void> };
  }) => {
    await params.dispatcherOptions.deliver({ text: "", mediaUrl: doc, replyToId: badTurn.message.id });
  };
  assert.equal(await dispatchNativeMessage(badTurn), "needs_review");
  assert.equal(badRec.media.length, 0);
  assert.equal(badRec.texts.length, 0);
});

test("unsafe_local projected events advance the cursor without reading the message or replying", async (t) => {
  const value = fixture(t);
  let reads = 0;
  value.client.message = async () => {
    reads++;
    throw Error("unsafe_local event must not fetch or dispatch message");
  };
  const nowIso = new Date().toISOString();
  const committed = await acceptNativeEvent(value.client, value.state.accountId, value.state, {
    cursor: "10",
    kind: "message.committed",
    createdAt: nowIso,
    data: {
      messageId: "m_unsafe_1",
      threadId: "u",
      direction: "incoming",
      origin: "unsafe_local",
    },
  });
  assert.equal(committed, undefined);
  assert.equal(value.state.cursor, "10");
  assert.equal(value.state.get("m_unsafe_1"), undefined);

  const updated = await acceptNativeEvent(value.client, value.state.accountId, value.state, {
    cursor: "11",
    kind: "message.updated",
    createdAt: nowIso,
    data: {
      messageId: "m_unsafe_1",
      threadId: "u",
      direction: "incoming",
      origin: "unsafe_local",
    },
  });
  assert.equal(updated, undefined);
  assert.equal(value.state.cursor, "11");

  const undone = await acceptNativeEvent(value.client, value.state.accountId, value.state, {
    cursor: "12",
    kind: "thread.updated",
    createdAt: nowIso,
    data: {
      threadId: "u",
      origin: "unsafe_local",
      source: "unsafe_projection_undo",
    },
  });
  assert.equal(undone, undefined);
  assert.equal(value.state.cursor, "12");
  assert.equal(reads, 0);
  assert.equal(value.runs.length, 0);
});
