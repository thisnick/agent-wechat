import test from "node:test";
import assert from "node:assert/strict";
import type { TypingMode } from "@agent-wechat/shared";
import { dispatchNativeMessage } from "./native-monitor.ts";
import { fixture } from "./native-monitor.test-helpers.ts";
import type { ensureNativeHost } from "./native-host.ts";
import { sendWeChatMedia } from "./outbound-media.ts";
import {
  clearWeChatHeartbeatTyping,
  createNativeReplyTyping,
  isOpenClawTypingDisabled,
  sendNativeTyping,
  sendWeChatHeartbeatTyping,
  sendWeChatHeartbeatTypingGuarded,
  type NativeTypingClient,
} from "./native-typing.ts";

type DispatcherInvoke = {
  dispatcherOptions: {
    onReplyStart?: () => Promise<void> | void;
    onCleanup?: () => void;
    deliver: (payload: { text?: string }) => Promise<void>;
  };
};

type ResolvedHost = Awaited<ReturnType<typeof ensureNativeHost>>;

const NATIVE_CFG = {
  channels: {
    "agent-wechat": {
      enabled: true,
      backend: "native",
      native: {
        mode: "external",
        endpoint: "http://127.0.0.1:6174",
        accountId: "acc1",
        token: "secret-token",
        consumerStateDir: "/tmp/wechat-typing-test",
      },
    },
  },
};

test("sendNativeTyping normalizes prefixes, filters unsupported peers and swallows errors", async () => {
  const calls: Array<{ accountId: string; threadId: string; active: boolean; mode?: string }> = [];
  const client = {
    setThreadTyping: async (accountId: string, threadId: string, active: boolean, options?: { mode?: "typing" | "recording" }) => {
      calls.push({ accountId, threadId, active, mode: options?.mode });
      return { threadId, active, mode: options?.mode ?? "typing", delivered: true, status: "sent" as const };
    },
  };

  assert.equal(await sendNativeTyping(client, "acc1", "wechat:wxid_peer_01", true), true);
  assert.equal(await sendNativeTyping(client, "acc1", "agent-wechat:wxid_peer_01", false, { mode: "recording" }), true);
  assert.equal(await sendNativeTyping(client, "acc1", "12345@chatroom", true), false);
  assert.equal(await sendNativeTyping(client, "acc1", "12345@openim", true), false);
  assert.equal(await sendNativeTyping(client, "acc1", "filehelper", true), false);
  assert.equal(await sendNativeTyping(client, "acc1", "gh_official", true), false);
  assert.deepEqual(calls, [
    { accountId: "acc1", threadId: "wxid_peer_01", active: true, mode: undefined },
    { accountId: "acc1", threadId: "wxid_peer_01", active: false, mode: "recording" },
  ]);

  // Transport failures return false and never reject.
  const failing = {
    setThreadTyping: async () => {
      throw new Error("daemon offline");
    },
  };
  assert.equal(await sendNativeTyping(failing, "acc1", "wxid_peer_01", true), false);
});

test("createNativeReplyTyping handles onReplyStart, recording upgrade, and idempotent cleanup", async () => {
  const calls: Array<{ active: boolean; mode?: string }> = [];
  const client = {
    setThreadTyping: async (_accountId: string, threadId: string, active: boolean, options?: { mode?: "typing" | "recording" }) => {
      calls.push({ active, mode: options?.mode });
      return { threadId, active, mode: options?.mode ?? "typing", delivered: true, status: "sent" as const };
    },
  };

  const typing = createNativeReplyTyping({ client, accountId: "acc1", threadId: "wxid_peer_01" });
  await typing.onReplyStart();
  await typing.onReplyStart();
  let beforeCount = 0;
  const guard = typing.wrapAttachmentBeforeSend(async () => {
    beforeCount++;
  }, true);
  await guard();
  await guard();
  // onCleanup + stop() share one stop call matching the active recording mode.
  typing.onCleanup();
  await typing.stop();
  await typing.stop();

  assert.equal(beforeCount, 2);
  assert.deepEqual(calls, [
    { active: true, mode: "typing" },
    { active: true, mode: "typing" },
    { active: true, mode: "recording" },
    { active: false, mode: "recording" },
  ]);

  // Late stop while onReplyStart is still in flight waits and clears, and ignores subsequent starts.
  const raceCalls: Array<{ active: boolean; mode?: string }> = [];
  let releaseStart: () => void = () => {};
  const slowClient = {
    setThreadTyping: async (_accountId: string, threadId: string, active: boolean, options?: { mode?: TypingMode }) => {
      if (active) {
        await new Promise<void>((resolve) => {
          releaseStart = resolve;
        });
      }
      raceCalls.push({ active, mode: options?.mode });
      return { threadId, active, mode: options?.mode ?? "typing", delivered: true, status: "sent" as const };
    },
  };
  const racing = createNativeReplyTyping({ client: slowClient, accountId: "acc1", threadId: "wxid_peer_01" });
  const started = racing.onReplyStart();
  const stopping = racing.stop();
  releaseStart();
  await Promise.all([started, stopping]);
  await racing.onReplyStart();
  assert.deepEqual(raceCalls, [
    { active: true, mode: "typing" },
    { active: false, mode: "typing" },
  ]);
});

test("dispatchNativeMessage drives onReplyStart and clears typing on reply, NO_REPLY, and failure", async (t) => {
  const calls: Array<{ threadId: string; active: boolean; mode?: string }> = [];
  const attachTypingSpy = (client: NativeTypingClient) => {
    client.setThreadTyping = async (_accountId: string, threadId: string, active: boolean, options?: { mode?: TypingMode }) => {
      calls.push({ threadId, active, mode: options?.mode });
      return { threadId, active, mode: options?.mode ?? "typing", delivered: true, status: "sent" as const };
    };
  };

  // 1. Direct message where OpenClaw invokes onReplyStart and then finishes with NO_REPLY (via onCleanup).
  const noReply = fixture(t);
  attachTypingSpy(noReply.client);
  noReply.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher = async (args: DispatcherInvoke) => {
    await args.dispatcherOptions.onReplyStart?.();
    args.dispatcherOptions.onCleanup?.();
  };
  assert.equal(await dispatchNativeMessage(noReply), "completed");
  assert.deepEqual(calls, [
    { threadId: "u", active: true, mode: "typing" },
    { threadId: "u", active: false, mode: "typing" },
  ]);

  // 2. Direct message where dispatch throws after onReplyStart without calling onCleanup: finally still clears.
  calls.length = 0;
  const errored = fixture(t);
  attachTypingSpy(errored.client);
  errored.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher = async (args: DispatcherInvoke) => {
    await args.dispatcherOptions.onReplyStart?.();
    throw new Error("model crashed");
  };
  assert.equal(await dispatchNativeMessage(errored), "needs_review");
  assert.deepEqual(calls, [
    { threadId: "u", active: true, mode: "typing" },
    { threadId: "u", active: false, mode: "typing" },
  ]);

  // 3. Group message never emits typing frames even when onReplyStart fires.
  calls.length = 0;
  const group = fixture(t, { group: true, mention: true });
  attachTypingSpy(group.client);
  group.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher = async (args: DispatcherInvoke) => {
    await args.dispatcherOptions.onReplyStart?.();
    args.dispatcherOptions.onCleanup?.();
  };
  assert.equal(await dispatchNativeMessage(group), "completed");
  assert.equal(calls.length, 0);

  // 4. Typing endpoint failures never block reply delivery.
  const failingTyping = fixture(t);
  const deliveredTexts: string[] = [];
  failingTyping.client.sendText = async (_account, _thread, text) => {
    deliveredTexts.push(text);
    return {
      id: "send_1",
      accountId: "a",
      destination: "u",
      state: "accepted",
      clientId: "c1",
      serverId: null,
      errorCode: null,
      createdAt: "2026-10-20T12:00:01Z",
    };
  };
  failingTyping.client.setThreadTyping = async () => {
    throw new Error("typing endpoint down");
  };
  failingTyping.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher = async (args: DispatcherInvoke) => {
    await args.dispatcherOptions.onReplyStart?.();
    await args.dispatcherOptions.deliver({ text: "hello back" });
    args.dispatcherOptions.onCleanup?.();
  };
  assert.equal(await dispatchNativeMessage(failingTyping), "completed");
  assert.deepEqual(deliveredTexts, ["hello back"]);
});

test("heartbeat typing helpers send, clear, skip groups, and enforce guarded cancellation/authorization", async () => {
  const calls: Array<{ accountId: string; threadId: string; active: boolean }> = [];
  const fakeClient = {
    setThreadTyping: async (accountId: string, threadId: string, active: boolean) => {
      calls.push({ accountId, threadId, active });
      return { threadId, active, mode: "typing" as const, delivered: true, status: "sent" as const };
    },
  };
  const resolveHost: typeof ensureNativeHost = async () => ({ client: fakeClient }) as unknown as ResolvedHost;

  await sendWeChatHeartbeatTyping({ cfg: NATIVE_CFG, to: "wechat:wxid_peer_02" }, { resolveHost });
  await clearWeChatHeartbeatTyping({ cfg: NATIVE_CFG, to: "wechat:wxid_peer_02" }, { resolveHost });
  await sendWeChatHeartbeatTyping({ cfg: NATIVE_CFG, to: "room@chatroom" }, { resolveHost });
  assert.deepEqual(calls, [
    { accountId: "acc1", threadId: "wxid_peer_02", active: true },
    { accountId: "acc1", threadId: "wxid_peer_02", active: false },
  ]);

  // Guarded typing rechecks authorization after host resolution and respects AbortSignal.
  calls.length = 0;
  let authChecks = 0;
  const controller = new AbortController();
  await sendWeChatHeartbeatTypingGuarded(
    {
      cfg: NATIVE_CFG,
      to: "wxid_peer_03",
      signal: controller.signal,
      assertPlatformSendAuthorized: () => {
        authChecks++;
      },
    },
    { resolveHost },
  );
  assert.equal(authChecks, 2);
  assert.deepEqual(calls, [{ accountId: "acc1", threadId: "wxid_peer_03", active: true }]);

  // Aborting during host wait prevents sending typing.
  calls.length = 0;
  const aborting = new AbortController();
  await assert.rejects(
    sendWeChatHeartbeatTypingGuarded(
      {
        cfg: NATIVE_CFG,
        to: "wxid_peer_03",
        signal: aborting.signal,
        assertPlatformSendAuthorized: () => {},
      },
      {
        resolveHost: async () => {
          aborting.abort(new Error("cancelled"));
          return { client: fakeClient } as unknown as ResolvedHost;
        },
      },
    ),
    /cancelled/,
  );
  assert.equal(calls.length, 0);

  // Failed authorization check after host wait prevents sending typing.
  let checks = 0;
  await assert.rejects(
    sendWeChatHeartbeatTypingGuarded(
      {
        cfg: NATIVE_CFG,
        to: "wxid_peer_03",
        signal: new AbortController().signal,
        assertPlatformSendAuthorized: () => {
          checks++;
          if (checks === 2) throw new Error("not authorized");
        },
      },
      { resolveHost },
    ),
    /not authorized/,
  );
  assert.equal(calls.length, 0);
});

test("sendWeChatMedia emits typing before attachment upload and clears it even on upload failure", async (t) => {
  const typingBodies: Array<Record<string, unknown>> = [];
  const cfg = {
    channels: {
      "agent-wechat": {
        enabled: true,
        backend: "native",
        native: {
          mode: "external",
          endpoint: "http://127.0.0.1:6174",
          accountId: "acc1",
          token: "synthetic-media-typing-token-0123456789",
          consumerStateDir: "/tmp/wechat-media-typing-test",
        },
      },
    },
  };
  t.mock.method(globalThis, "fetch", async (url: URL, init: RequestInit) => {
    const path = url.pathname;
    if (path === "/v1/status") {
      return Response.json({
        version: {
          product: "agent-wechat",
          backend: "native",
          version: "1.0.0",
          apiVersion: 1,
          capabilities: ["serve", "events", "profile-read", "text-send", "native-login"],
        },
      });
    }
    if (path.endsWith("/threads/wxid_peer_01/typing") && init.method === "PUT") {
      const body = JSON.parse(String(init.body));
      typingBodies.push(body);
      return Response.json({
        threadId: "wxid_peer_01",
        active: body.active,
        mode: body.mode ?? "typing",
        delivered: true,
        status: "sent",
      });
    }
    if (path.endsWith("/uploads") && init.method === "POST") {
      return Response.json({ error: { code: "upload_failed" } }, { status: 500 });
    }
    assert.fail(`Unexpected path: ${path}`);
  });

  await assert.rejects(
    sendWeChatMedia(cfg, "wxid_peer_01", "", "/tmp/sample.png", false, "media-typing-key", {}, undefined, {
      readFile: async () => Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    }),
  );
  assert.deepEqual(typingBodies, [
    { active: true, mode: "typing" },
    { active: false, mode: "typing" },
  ]);

  // Respects agents.defaults.typingMode: "never" and per-agent overrides.
  assert.equal(isOpenClawTypingDisabled({ agents: { defaults: { typingMode: "never" } } }), true);
  assert.equal(isOpenClawTypingDisabled({ agents: { defaults: { typingMode: "instant" } } }), false);
  assert.equal(isOpenClawTypingDisabled({ agents: { defaults: { typingMode: "instant" }, entries: { quiet: { typingMode: "never" } } } }, "quiet"), true);
  assert.equal(isOpenClawTypingDisabled({ agents: { defaults: { typingMode: "never" }, list: [{ id: "chatty", typingMode: "thinking" }] } }, "chatty"), false);

  typingBodies.length = 0;
  const disabledCfg = { ...cfg, agents: { defaults: { typingMode: "never" } } };
  await assert.rejects(
    sendWeChatMedia(disabledCfg, "wxid_peer_01", "", "/tmp/sample.png", false, "media-typing-disabled-key", {}, undefined, {
      readFile: async () => Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    }),
  );
  assert.equal(typingBodies.length, 0);

  const disabledCalls: Array<boolean> = [];
  const disabledReply = createNativeReplyTyping({
    client: {
      setThreadTyping: async (_a, threadId, active) => {
        disabledCalls.push(active);
        return { threadId, active, mode: "typing", delivered: true, status: "sent" };
      },
    },
    accountId: "acc1",
    threadId: "wxid_peer_01",
    disabled: true,
  });
  await disabledReply.onReplyStart();
  await disabledReply.wrapAttachmentBeforeSend(async () => {}, true)();
  await disabledReply.stop();
  assert.equal(disabledCalls.length, 0);
});
