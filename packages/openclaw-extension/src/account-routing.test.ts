import { createServer } from "node:http";
import { once } from "node:events";
import { mkdtempSync, rmSync } from "node:fs";
import { readdir } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { stopNativeHost } from "./native-host.ts";
import assert from "node:assert/strict";
import test from "node:test";
import type { OpenClawConfig, OpenClawPluginApi, OpenClawPluginToolContext, PluginRuntime } from "openclaw/plugin-sdk/core";
import { NativeWeChatClient } from "@agent-wechat/shared";
import { resolveWeChatToolAccount } from "./account-routing.ts";
import { suppressWeChatPair, initializeWeChatPairGuard, trackWeChatIdentity } from "./account-loop.ts";
import { NativeCallService } from "./calls-service.ts";
import { registerNativeCallTool } from "./calls-tool.ts";
import { startNativeMonitor } from "./native-monitor-service.ts";
import { setWeChatRuntime } from "./runtime.ts";
import { listWeChatAccountIds, resolveWeChatAccount, type WeChatConfig } from "./types.ts";
import { nativeConfigurationKey, nativeConnectionKey } from "./native-secrets.ts";
import { wechatPlugin } from "./channel.ts";
import manifest from "../openclaw.plugin.json" with { type: "json" };
import pkg from "../package.json" with { type: "json" };

function fixture() {
  const accounts = {
    personal: { native: { accountId: "native-a" }, groups: { "*": { requireMention: false } } },
    work: { native: { accountId: "native-b", readPolicy: "never" as const }, allowFrom: [], mediaMaxMb: 5 },
  };
  const channel: WeChatConfig = {
    dmPolicy: "allowlist",
    allowFrom: ["common"],
    groups: { room: { requireMention: true } },
    mediaMaxMb: 10,
    native: { mode: "managed", dataDir: "/unused", token: "synthetic".repeat(5), consumerStateDir: "/unused", readPolicy: "on_inbound" },
    accounts,
  };
  const cfg: OpenClawConfig = { channels: { "agent-wechat": channel } };
  return { cfg, channel, accounts };
}

test("channel runtime and both discovery manifests publish the same account schema", () => {
  const channel = manifest.channelConfigs["agent-wechat"];
  assert.deepEqual(wechatPlugin.configSchema, channel);
  assert.deepEqual(pkg.openclaw.channelConfigs["agent-wechat"], channel);
  assert.deepEqual(channel.schema.else.properties.native.required, ["accountId"]);
  assert.equal(channel.schema.else.properties.defaultAccount.const, "default");
  assert.deepEqual(Object.keys(channel.schema.properties.accounts.additionalProperties.properties.native.properties), ["accountId", "readPolicy"]);
});

test("named accounts share managed startup while keeping policy, read and mutation identity separate", () => {
  const { cfg, channel } = fixture();
  assert.deepEqual(listWeChatAccountIds(cfg), ["personal", "work"]);
  const a = resolveWeChatAccount(cfg);
  const b = resolveWeChatAccount(cfg, "work");
  assert.ok(a?.native && b?.native);
  assert.equal(a.accountId, "personal");
  assert.equal(nativeConnectionKey(a.native), nativeConnectionKey(b.native));
  assert.notEqual(nativeConfigurationKey(a.native), nativeConfigurationKey(b.native));
  assert.equal(b.native.readPolicy, "never");
  assert.equal(a.native.readPolicy, "on_inbound");
  assert.deepEqual(a.allowFrom, ["common"]);
  assert.deepEqual(b.allowFrom, []);
  assert.equal(b.dmPolicy, "allowlist");
  assert.deepEqual(a.groups, { "*": { requireMention: false } });
  assert.deepEqual(b.groups, channel.groups);
  assert.deepEqual([a.mediaMaxMb, b.mediaMaxMb], [10, 5]);
  assert.equal(resolveWeChatAccount(cfg, "missing"), null);
  channel.defaultAccount = "work";
  assert.equal(resolveWeChatAccount(cfg)?.accountId, "work");
  assert.equal(resolveWeChatToolAccount(cfg, { agentAccountId: "personal" })?.accountId, "personal");
  assert.equal(resolveWeChatToolAccount(cfg, {}), null);
  assert.equal(resolveWeChatToolAccount(cfg, { agentAccountId: "personal", messageChannel: "other" }), null);
});

test("reject duplicate consumers and unknown defaults before startup", () => {
  const { cfg, accounts, channel } = fixture();
  channel.defaultAccount = "absent";
  assert.throws(() => listWeChatAccountIds(cfg), /defaultAccount/);
  channel.defaultAccount = "work";
  accounts.work.native.accountId = accounts.personal.native.accountId;
  assert.throws(() => resolveWeChatAccount(cfg, "personal"), /distinct/);
});

test("only a named account can enable calls in a multi-account channel", () => {
  const { cfg, channel } = fixture();
  assert.ok(channel.accounts);
  channel.calls = { video: { enabled: true } };
  assert.throws(() => listWeChatAccountIds(cfg), /accounts.<id>.calls/);
  channel.accounts.work.calls = channel.calls;
  delete channel.calls;
  channel.defaultAccount = "personal";
  assert.ok(resolveWeChatAccount(cfg, "work")?.calls);
  assert.equal(resolveWeChatAccount(cfg, "personal")?.calls, undefined);
  channel.accounts.personal.calls = {};
  assert.throws(() => listWeChatAccountIds(cfg), /only one/);
});

test("account keys, default selection and secret hints match discovery", () => {
  const { schema, uiHints } = manifest.channelConfigs["agent-wechat"];
  assert.deepEqual(schema.then.not.required, ["calls"]);
  const { accounts, defaultAccount } = schema.properties;
  assert.equal(accounts.propertyNames.pattern, defaultAccount.pattern);
  const pattern = new RegExp(defaultAccount.pattern);
  for (const key of ["sales-1", "a_b", "a".repeat(64), "a".repeat(65), "BAD", "constructor", "prototype", "_bad", "bad.id"]) {
    const { cfg, channel } = fixture();
    channel.accounts = { [key]: { native: { accountId: "wx" } } };
    if (pattern.test(key)) assert.deepEqual(listWeChatAccountIds(cfg), [key]);
    else assert.throws(() => listWeChatAccountIds(cfg));
  }
  for (const [key, hint] of Object.entries(manifest.uiHints)) {
    assert.deepEqual(Object.entries(uiHints).find(([path]) => path === key)?.[1], hint);
  }
});

test("configured senders share a two-way loop budget per room and DM, other senders are unaffected", async () => {
  const client = new NativeWeChatClient({ baseUrl: "http://127.0.0.1:6174", token: "fixture".repeat(6) });
  await Promise.all([initializeWeChatPairGuard(client).then(() => trackWeChatIdentity(client, "a", "alice")), initializeWeChatPairGuard(client)]);
  trackWeChatIdentity(client, "b", "bob");
  const cfg = { channels: { defaults: { botLoopProtection: { maxEventsPerWindow: 1 } } } };
  const input = { accountId: "a", senderId: "bob", threadId: "room", id: "1" };
  assert.equal(suppressWeChatPair(client, cfg, input, true), false);
  assert.equal(suppressWeChatPair(client, cfg, { ...input, senderId: "alice", accountId: "b" }, true), true);
  assert.equal(suppressWeChatPair(client, cfg, { ...input, senderId: "other" }, true), false);
  assert.equal(suppressWeChatPair(client, cfg, { ...input, threadId: "bob" }, false), false);
  assert.equal(suppressWeChatPair(client, cfg, { ...input, senderId: "alice", accountId: "b", threadId: "alice" }, false), true);
});

test("legacy calls work only for flat configurations", () => {
  const { cfg, channel } = fixture();
  assert.ok(channel.accounts);

  cfg.plugins = { entries: { "agent-wechat": { config: { calls: { video: { enabled: true } } } } } };
  assert.throws(() => listWeChatAccountIds(cfg), /accounts.<id>.calls/);
  delete channel.accounts;
  assert.ok(channel.native);
  channel.native.accountId = "flat";
  assert.ok(resolveWeChatAccount(cfg)?.calls);
  channel.defaultAccount = "work";
  assert.throws(() => listWeChatAccountIds(cfg), /flat/);
});

test("disabled accounts cannot expose directory entries or report ready", async () => {
  const { cfg, channel } = fixture();
  assert.ok(channel.accounts);
  channel.accounts.work.enabled = false;
  const context = { cfg, accountId: "work", runtime: { log: () => {}, error: () => {}, exit: () => {} } };
  const directory = wechatPlugin.directory;
  assert.ok(directory?.self && directory.listPeers && directory.listGroups && wechatPlugin.heartbeat?.checkReady);
  assert.equal(await directory.self(context), null);
  assert.deepEqual(await directory.listPeers(context), []);
  assert.deepEqual(await directory.listGroups(context), []);
  assert.equal((await wechatPlugin.heartbeat.checkReady(context)).ok, false);
});

test("flat native settings require an account ID while an unconfigured channel stays inactive", () => {
  const { channel } = fixture();
  delete channel.accounts;
  assert.ok(channel.native);
  for (const cfg of [{ channels: { "agent-wechat": channel } }, { plugins: { entries: { "agent-wechat": { config: channel } } } }]) {
    for (const accountId of [undefined, "", "   "]) {
      channel.native.accountId = accountId;
      assert.throws(() => listWeChatAccountIds(cfg), /native.accountId/);
      assert.throws(() => resolveWeChatAccount(cfg), /native.accountId/);
    }
    channel.native.accountId = "native-a";
    assert.equal(resolveWeChatAccount(cfg)?.accountId, "default");
  }
  assert.equal(resolveWeChatAccount({ channels: { "agent-wechat": { enabled: false } } }), null);
});

test("directory.self uses the daemon ownUsername field for the selected account", async (t) => {
  const server = createServer((req, res) => {
    res.setHeader("Content-Type", "application/json");
    if (req.url === "/v1/status")
      return res.end(
        JSON.stringify({
          version: {
            product: "agent-wechat",
            backend: "native",
            apiVersion: 1,
            version: "4.0.0",
            capabilities: ["serve", "events", "profile-read", "text-send", "native-login"],
          },
        }),
      );
    if (req.url === "/v1/accounts/native-b") return res.end(JSON.stringify({ id: "native-b", ownUsername: "wxid_work" }));
    res.writeHead(404).end();
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(async () => {
    server.close();
    await stopNativeHost();
  });
  const address = server.address();
  assert.ok(address && typeof address !== "string");
  const { cfg, channel } = fixture();
  channel.native = { mode: "external", endpoint: `http://127.0.0.1:${address.port}`, token: "synthetic".repeat(5), consumerStateDir: "/unused" };
  const self = wechatPlugin.directory?.self;
  assert.ok(self);
  assert.deepEqual(await self({ cfg, accountId: "work", runtime: { log: () => {}, error: () => {}, exit: () => {} } }), { kind: "user", id: "wxid_work" });
});

test("resolveOutboundSessionRoute handles flat, named, disabled and cross-agent targets without leaking another agent's store", async () => {
  const sdkDist = fileURLToPath(new URL("../", import.meta.resolve("openclaw/plugin-sdk/channel-outbound")));
  const sessionFile = (await readdir(sdkDist)).find((name) => /^outbound-session-.*\.mjs$/.test(name));
  assert.ok(sessionFile);
  const hostModule = await import(pathToFileURL(join(sdkDist, sessionFile)).href);
  const resolveHostOutbound = Object.values(hostModule).find((value) => typeof value === "function" && value.name === "resolveOutboundSessionRoute") as (
    params: Record<string, unknown>,
  ) => Promise<{ sessionKey: string; recipientSessionExact?: boolean; chatType: string; from: string; to: string } | null>;
  assert.equal(typeof resolveHostOutbound, "function");

  const flatCfg: OpenClawConfig = {
    session: { dmScope: "per-account-channel-peer" },
    channels: {
      "agent-wechat": {
        native: { mode: "managed", dataDir: "/unused", accountId: "flat-wx", token: "synthetic".repeat(5), consumerStateDir: "/unused" },
      },
    },
  };
  const flatDm = await resolveHostOutbound({ cfg: flatCfg, channel: "agent-wechat", agentId: "main", target: "wechat:wxid_peer", plugin: wechatPlugin });
  assert.ok(flatDm);
  assert.equal(flatDm.sessionKey, "agent:main:agent-wechat:default:direct:wxid_peer");
  assert.equal(flatDm.recipientSessionExact, true);
  assert.equal(flatDm.from, "wechat:wxid_peer");
  assert.equal(flatDm.to, "wechat:wxid_peer");

  const flatGroup = await resolveHostOutbound({ cfg: flatCfg, channel: "agent-wechat", agentId: "main", target: "room@chatroom", plugin: wechatPlugin });
  assert.ok(flatGroup);
  assert.equal(flatGroup.sessionKey, "agent:main:agent-wechat:group:room@chatroom");
  assert.equal(flatGroup.chatType, "group");
  assert.equal(flatGroup.from, "wechat:group:room@chatroom");

  const { cfg, channel } = fixture();
  cfg.session = { dmScope: "per-account-channel-peer" };
  cfg.bindings = [
    { agentId: "alice", match: { channel: "agent-wechat", accountId: "personal" } },
    { agentId: "bob", match: { channel: "agent-wechat", accountId: "work" } },
  ];
  const ownRoute = await resolveHostOutbound({
    cfg,
    channel: "agent-wechat",
    agentId: "bob",
    accountId: "work",
    target: "wxid_peer",
    plugin: wechatPlugin,
  });
  assert.ok(ownRoute);
  assert.equal(ownRoute.sessionKey, "agent:bob:agent-wechat:work:direct:wxid_peer");
  assert.equal(ownRoute.recipientSessionExact, true);

  // Sending from alice through bob's bound account keeps alice's session key and downgrades exactness.
  const crossAgent = await resolveHostOutbound({
    cfg,
    channel: "agent-wechat",
    agentId: "alice",
    accountId: "work",
    target: "wxid_peer",
    plugin: wechatPlugin,
  });
  assert.ok(crossAgent);
  assert.equal(crossAgent.sessionKey, "agent:alice:agent-wechat:work:direct:wxid_peer");
  assert.equal(crossAgent.recipientSessionExact, false);

  assert.ok(channel.accounts);
  channel.accounts.work.enabled = false;
  assert.equal(await resolveHostOutbound({ cfg, channel: "agent-wechat", agentId: "bob", accountId: "work", target: "wxid_peer", plugin: wechatPlugin }), null);
  assert.equal(
    await resolveHostOutbound({ cfg, channel: "agent-wechat", agentId: "alice", accountId: "missing", target: "wxid_peer", plugin: wechatPlugin }),
    null,
  );
  assert.equal(
    await resolveHostOutbound({ cfg, channel: "agent-wechat", agentId: "alice", accountId: "personal", target: "wechat:", plugin: wechatPlugin }),
    null,
  );
});

test("wechat_call refuses a stale calling service bound to another account after config reload", async () => {
  const voice = {
    enabled: true,
    agentId: "voice-agent",
    outboundPolicy: "allowlist" as const,
    outboundAllowTo: ["wxid_peer"],
    outboundToolAllowFrom: ["owner"],
    realtime: { provider: "openai", providers: { openai: { apiKey: "synthetic-key" } } },
  };
  const personalFixture = fixture();
  assert.ok(personalFixture.channel.accounts);
  personalFixture.channel.accounts.personal.calls = { voice };
  const personalAccount = resolveWeChatAccount(personalFixture.cfg, "personal");
  assert.ok(personalAccount);
  const personalService = new NativeCallService(personalAccount, personalFixture.cfg, {} as PluginRuntime);

  const workFixture = fixture();
  assert.ok(workFixture.channel.accounts);
  workFixture.channel.accounts.work.calls = { voice };
  const workAccount = resolveWeChatAccount(workFixture.cfg, "work");
  assert.ok(workAccount);
  const workService = new NativeCallService(workAccount, workFixture.cfg, {} as PluginRuntime);

  let activeService: NativeCallService | undefined = personalService;
  let createTool!: (ctx: OpenClawPluginToolContext<2>) => Array<{ execute(id: string, args: unknown): Promise<unknown> }>;
  registerNativeCallTool(
    {
      registerTool(factory: { create(ctx: OpenClawPluginToolContext<2>): Array<{ execute(id: string, args: unknown): Promise<unknown> }> }) {
        createTool = factory.create;
      },
    } as unknown as OpenClawPluginApi,
    () => activeService,
  );

  const workContext: OpenClawPluginToolContext<2> = {
    config: workFixture.cfg,
    messageChannel: "agent-wechat",
    agentAccountId: "work",
    agentId: "bob",
    requesterSenderId: "owner",
    senderIsOwner: true,
    assertInvocationCurrent() {},
  };
  const [workTool] = createTool(workContext);
  assert.ok(workTool);
  await assert.rejects(workTool.execute("stale-service", { action: "status" }), /Calling service unavailable/);

  activeService = workService;
  const result = (await workTool.execute("matched-service", { action: "status" })) as { details: { state: string } };
  assert.equal(result.details.state, "disabled");
});

test("startNativeMonitor keeps processing incoming messages after an unrelated secrets edit", async (t) => {
  const stateDir = mkdtempSync(join(tmpdir(), "wechat-monitor-secrets-"));
  const sent: string[] = [];
  const streams: Array<import("node:http").ServerResponse> = [];
  const now = new Date().toISOString();
  const makeMessage = (id: string, body: string) => ({
    id,
    accountId: "native-flat",
    threadId: "wxid_peer",
    senderId: "wxid_peer",
    serverId: id === "m1" ? "1001" : "1002",
    type: 1,
    direction: "incoming",
    body,
    createdAt: now,
    version: "1",
    media: [],
  });
  const messages = new Map([
    ["m1", makeMessage("m1", "hello after secrets change")],
    ["m2", makeMessage("m2", "blocked after disable")],
  ]);
  const json = (res: import("node:http").ServerResponse, body: unknown) => {
    res.setHeader("Content-Type", "application/json");
    res.end(JSON.stringify(body));
  };
  const server = createServer((req, res) => {
    if (req.url === "/v1/status")
      return json(res, {
        serverId: "monitor-secrets-fixture",
        version: {
          product: "agent-wechat",
          backend: "native",
          apiVersion: 1,
          version: "4.0.0",
          capabilities: ["serve", "events", "profile-read", "text-send", "native-login"],
        },
      });
    if (req.url === "/v1/accounts/native-flat") return json(res, { id: "native-flat", authenticated: true, connection: "online", ownUsername: "wxid_self" });
    if (req.url?.startsWith("/v1/accounts/native-flat/events/stream")) {
      res.writeHead(200, { "Content-Type": "text/event-stream", "Cache-Control": "no-cache" });
      res.write(": open\n\n");
      streams.push(res);
      return;
    }
    if (req.url === "/v1/accounts/native-flat/consumers/openclaw/ack") return json(res, {});
    if (req.url?.startsWith("/v1/accounts/native-flat/events")) return json(res, { items: [], nextCursor: "0" });
    if (req.url?.startsWith("/v1/accounts/native-flat/messages/")) {
      const msg = messages.get(req.url.slice("/v1/accounts/native-flat/messages/".length));
      if (msg) return json(res, msg);
    }
    if (req.url === "/v1/accounts/native-flat/sends" && req.method === "POST") {
      sent.push(`send-${sent.length + 1}`);
      return json(res, {
        id: `send-${sent.length}`,
        accountId: "native-flat",
        destination: "wxid_peer",
        state: "accepted",
        localMessageId: "out-1",
        serverId: "101",
      });
    }
    res.writeHead(404).end();
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const address = server.address();
  assert.ok(address && typeof address !== "string");

  let currentCfg: Record<string, unknown> = {
    channels: {
      "agent-wechat": {
        dmPolicy: "open",
        allowFrom: ["*"],
        native: {
          mode: "external",
          endpoint: `http://127.0.0.1:${address.port}`,
          accountId: "native-flat",
          token: "synthetic-native-token-".repeat(3),
          consumerStateDir: stateDir,
          readPolicy: "never",
        },
      },
    },
  };
  const account = resolveWeChatAccount(currentCfg);
  assert.ok(account);

  const dispatches: string[] = [];
  const errors: string[] = [];
  const runtime = {
    config: { current: () => currentCfg },
    channel: {
      commands: { shouldHandleTextCommands: () => false, isControlCommandMessage: () => false, shouldComputeCommandAuthorized: () => false },
      pairing: { readAllowFromStore: async () => [] },
      inbound: {
        ingress: {
          resolveStable: async () => ({ ingress: { admission: "dispatch", reasonCode: "fixture" }, activationAccess: {}, commandAccess: {} }),
        },
      },
      routing: { resolveAgentRoute: () => ({ agentId: "main", sessionKey: "agent:main:agent-wechat:default:direct:wxid_peer", accountId: "default" }) },
      session: { resolveStorePath: () => join(stateDir, "sessions.json"), recordInboundSession: async () => {} },
      reply: {
        resolveEnvelopeFormatOptions: () => ({}),
        formatAgentEnvelope: ({ body }: { body: string }) => body,
        finalizeInboundContext: (ctx: Record<string, unknown>) => ctx,
        dispatchReplyWithBufferedBlockDispatcher: async (params: {
          ctx: { Body?: string };
          dispatcherOptions: { deliver: (payload: { text?: string }) => Promise<void> };
        }) => {
          dispatches.push(String(params.ctx.Body ?? ""));
          await params.dispatcherOptions.deliver({ text: "ok" });
        },
      },
    },
  };
  setWeChatRuntime(runtime as unknown as PluginRuntime);

  const abort = new AbortController();
  t.after(async () => {
    abort.abort();
    for (const stream of streams) stream.destroy();
    server.closeAllConnections();
    await new Promise((done) => server.close(done));
    await stopNativeHost();
    rmSync(stateDir, { recursive: true, force: true });
  });

  const monitor = startNativeMonitor({
    account,
    abortSignal: abort.signal,
    runtime,
    setStatus: () => {},
    log: { error: (line: string) => errors.push(line) },
    cfg: currentCfg,
  });

  const waitUntil = async (predicate: () => boolean, label: string) => {
    const deadline = Date.now() + 5000;
    while (!predicate()) {
      if (Date.now() > deadline) throw Error(`Timed out waiting for ${label}: errors=${JSON.stringify(errors)}`);
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
  };
  const emit = (cursor: string, messageId: string) =>
    streams[0].write(
      `id: ${cursor}\ndata: ${JSON.stringify({
        accountId: "native-flat",
        cursor,
        kind: "message.committed",
        createdAt: now,
        data: { messageId, threadId: "wxid_peer", origin: "live", direction: "incoming" },
      })}\n\n`,
    );

  await waitUntil(() => streams.length === 1, "SSE stream open");
  // Unrelated top-level secrets edits do not restart channels in OpenClaw and must not stall the monitor.
  currentCfg = { ...currentCfg, secrets: { providers: { unrelated: { source: "env" } } } };
  emit("1", "m1");
  await waitUntil(() => dispatches.length === 1 && sent.length === 1, "message dispatch after secrets edit");
  assert.match(dispatches[0], /hello after secrets change/);
  assert.deepEqual(errors, []);

  // Disabling the channel still interrupts live processing until reload.
  const channel = (currentCfg.channels as Record<string, Record<string, unknown>>)["agent-wechat"];
  currentCfg = { ...currentCfg, channels: { "agent-wechat": { ...channel, enabled: false } } };
  emit("2", "m2");
  await waitUntil(() => errors.length > 0, "interruption after channel disable");
  assert.equal(dispatches.length, 1);

  abort.abort();
  await monitor;
});
