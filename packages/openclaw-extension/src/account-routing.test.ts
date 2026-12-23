import { createServer } from "node:http";
import { once } from "node:events";
import { stopNativeHost } from "./native-host.ts";
import assert from "node:assert/strict";
import test from "node:test";
import type { OpenClawConfig } from "openclaw/plugin-sdk/core";
import { NativeWeChatClient } from "@agent-wechat/shared";
import { resolveWeChatToolAccount } from "./account-routing.ts";
import { suppressWeChatPair, initializeWeChatPairGuard, trackWeChatIdentity } from "./account-loop.ts";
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
