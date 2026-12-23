#!/usr/bin/env node
// An isolated Gateway, one simulated native daemon, one shared token and a local model.
import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { once } from "node:events";
import { copyFile, mkdir, mkdtemp, realpath, readdir, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { stagePluginRuntimeDependencies } from "./plugin.mjs";

const root = fileURLToPath(new URL("../../../../", import.meta.url));
const extension = join(root, "packages/openclaw-extension");
const sdk = await realpath(process.env.OPENCLAW_TEST_SDK_ROOT ?? join(extension, "node_modules/openclaw"));
const gatewayToken = "synthetic-gateway-token-".repeat(3);
const sharedToken = "shared-fixture-token-".repeat(3);
const accounts = {
  personal: { id: "native-a", agent: "alice" },
  work: { id: "native-b", agent: "bob" },
};
const modelNames = Object.values(accounts).map(({ agent }) => agent);
const peer = "wxid_shared_contact";
const room = "shared-room@chatroom";
const exec = promisify(execFile);

function json(response, value, status = 200) {
  response.writeHead(status, { "content-type": "application/json" });
  response.end(JSON.stringify(value));
}

async function listen(server) {
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  return server.address().port;
}

function simulate() {
  const streams = new Map();
  const signedIn = new Set(["native-b"]);
  const offline = new Set();
  const messages = new Map();
  const sends = [];
  const acks = new Map();
  const errors = [];
  const models = [];
  const server = createServer(async (request, response) => {
    try {
      const url = new URL(request.url, "http://fixture");
      const token = request.headers.authorization;
      const account = Object.values(accounts).find((entry) => url.pathname.split("/")[3] === entry.id);
      if (url.pathname === "/model/v1/chat/completions") {
        assert.equal(token, "Bearer local-fixture-model-key");
        const body = await readBody(request);
        models.push(body);
        return answerModel(response, body);
      }
      assert.equal(token, `Bearer ${sharedToken}`);
      if (url.pathname === "/v1/status")
        return json(response, {
          serverId: "multi-account-fixture",
          version: {
            product: "agent-wechat",
            backend: "native",
            version: "4.0.0",
            apiVersion: 1,
            capabilities: ["serve", "events", "profile-read", "text-send", "native-login"],
          },
        });
      assert.ok(account);
      const prefix = `/v1/accounts/${account.id}`;
      assert.ok(url.pathname === prefix || url.pathname.startsWith(`${prefix}/`), "Unknown account path");
      const path = url.pathname.slice(prefix.length);
      if (!path) {
        const authenticated = signedIn.has(account.id);
        return json(response, {
          id: account.id,
          authenticated,
          connection: authenticated ? "online" : "disconnected",
          ownUsername: authenticated ? `identity-${account.id}` : null,
        });
      }
      if (path === "/events/stream") {
        if (offline.has(account.id)) return json(response, { error: { code: "fixture_offline" } }, 503);
        response.writeHead(200, { "content-type": "text/event-stream" });
        response.write(": fixture\n\n");
        streams.set(account.id, response);
        request.once("close", () => {
          if (streams.get(account.id) === response) streams.delete(account.id);
        });
        return;
      }
      if (path === "/events") return json(response, { items: [], nextCursor: url.searchParams.get("after") ?? "0" });
      if (path === "/consumers/openclaw/ack") {
        acks.set(account.id, (await readBody(request)).cursor);
        return json(response, {});
      }
      if (path.startsWith("/messages/")) {
        const message = messages.get(`${account.id}/${path.slice(10)}`);
        return message ? json(response, message) : json(response, { error: { code: "not_found" } }, 404);
      }
      if (path === `/threads/${encodeURIComponent(room)}/messages`) return json(response, { items: [], nextCursor: null });
      if (path === "/sends" && request.method === "POST") {
        const body = await readBody(request);
        const id = `reply-${sends.length + 1}`;
        const serverId = String(100 + sends.length);
        sends.push({ accountId: account.id, ...body });
        messages.set(`${account.id}/${id}`, { id, accountId: account.id, threadId: body.threadId, direction: "outgoing", serverId });
        return json(response, { id: `send-${id}`, accountId: account.id, destination: body.threadId, state: "accepted", localMessageId: id, serverId });
      }
      return json(response, { error: { code: "fixture_not_found" } }, 404);
    } catch (error) {
      errors.push(error);
      if (!response.headersSent) response.writeHead(500);
      response.end("fixture failure");
    }
  });
  function emit(name, cursor, senderId, body, threadId = senderId) {
    const { id: accountId } = accounts[name];
    const id = `message-${cursor}`;
    const createdAt = new Date().toISOString();
    messages.set(`${accountId}/${id}`, {
      id,
      accountId,
      threadId,
      senderId,
      serverId: cursor,
      direction: "incoming",
      type: 1,
      body,
      createdAt,
      version: "1",
      media: [],
    });
    const event = {
      accountId,
      cursor,
      kind: "message.committed",
      createdAt,
      data: { messageId: id, threadId, origin: "live", direction: "incoming" },
    };
    streams.get(accountId).write(`id: ${cursor}\ndata: ${JSON.stringify(event)}\n\n`);
  }
  function disconnect(accountId) {
    offline.add(accountId);
    streams.get(accountId)?.destroy();
  }
  return { server, signedIn, streams, sends, errors, models, acks, emit, disconnect };
}

async function readBody(request) {
  const chunks = [];
  for await (const chunk of request) chunks.push(chunk);
  return JSON.parse(Buffer.concat(chunks));
}

function answerModel(response, body) {
  const input = body.messages.findLastIndex(({ role, content }) => role === "user" && JSON.stringify(content).includes("test-account-tool"));
  const toolMessages = body.messages.slice(input + 1).filter(({ role }) => role === "tool");
  const delta = (change, stop = null) =>
    response.write(
      `data: ${JSON.stringify({ id: `fixture-${body.model}`, object: "chat.completion.chunk", created: 1, model: body.model, choices: [{ index: 0, delta: change, finish_reason: stop }] })}\n\n`,
    );
  response.writeHead(200, { "content-type": "text/event-stream" });
  const requested = !toolMessages.length && input >= 0 ? { name: "wechat_login", args: { action: "status" } } : undefined;
  if (requested) {
    assert.ok(
      body.tools.some(({ function: fn }) => fn.name === requested.name),
      "Tool is available for this inbound turn",
    );
    delta({
      role: "assistant",
      tool_calls: [
        {
          index: 0,
          id: `fixture-tool-${toolMessages.length}`,
          type: "function",
          function: { name: requested.name, arguments: JSON.stringify(requested.args) },
        },
      ],
    });
    delta({}, "tool_calls");
  } else {
    delta({ role: "assistant", content: `reply-from-${body.model}` });
    delta({}, "stop");
  }
  response.end("data: [DONE]\n\n");
}

function config(directory, endpoint, port) {
  const model = (id) => ({ id, name: id, input: ["text"], contextWindow: 65536, maxTokens: 256, cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 } });
  return {
    gateway: { mode: "local", bind: "loopback", port, auth: { mode: "token", token: gatewayToken }, controlUi: { enabled: false } },
    session: { dmScope: "per-account-channel-peer" },
    browser: { enabled: false },
    cron: { enabled: false },
    discovery: { mdns: { mode: "off" } },
    update: { checkOnStart: false },
    models: {
      catalogRefresh: { enabled: false },
      providers: { fixture: { baseUrl: `${endpoint}/model/v1`, api: "openai-completions", apiKey: "local-fixture-model-key", models: modelNames.map(model) } },
    },
    agents: {
      ownership: "explicit",
      defaults: { systemAgent: { agentId: "bob" } },
      entries: Object.fromEntries(modelNames.map((id) => [id, { workspace: join(directory, id), model: `fixture/${id}` }])),
    },
    bindings: Object.entries(accounts).map(([accountId, { agent }]) => ({ agentId: agent, match: { channel: "agent-wechat", accountId } })),
    plugins: { allow: ["agent-wechat"], load: { paths: [join(directory, "plugin")] }, entries: { "agent-wechat": { enabled: true } } },
    channels: {
      defaults: { botLoopProtection: { enabled: true, maxEventsPerWindow: 1, windowSeconds: 60, cooldownSeconds: 60 } },
      "agent-wechat": {
        enabled: true,
        dmPolicy: "allowlist",
        groupPolicy: "allowlist",
        groupAllowFrom: [peer, "identity-native-a", "identity-native-b"],
        groups: { [room]: { requireMention: false } },
        native: {
          mode: "external",
          endpoint,
          consumerStateDir: join(directory, "consumer"),
          readPolicy: "never",
          token: { source: "env", provider: "default", id: "WECHAT_SHARED" },
        },
        accounts: Object.fromEntries(
          Object.entries(accounts).map(([name, { id }]) => [
            name,
            {
              name: `Fixture ${name}`,
              allowFrom: name === "personal" ? [peer, "personal-only"] : [peer],
              native: { accountId: id },
            },
          ]),
        ),
      },
    },
  };
}

async function stage(directory) {
  const plugin = join(directory, "plugin");
  await mkdir(join(plugin, "dist"), { recursive: true });
  await Promise.all([
    ...modelNames.map((name) => mkdir(join(directory, name))),
    ...["package.json", "openclaw.plugin.json", "dist/index.js"].map((file) => copyFile(join(extension, file), join(plugin, file))),
    stagePluginRuntimeDependencies(root, plugin),
  ]);
}

const fixture = simulate();
const directory = await mkdtemp(join(tmpdir(), "wechat-accounts-"));
let gateway;
let log = "";
try {
  await stage(directory);
  const nativePort = await listen(fixture.server);
  const probe = createServer();
  const port = await listen(probe);
  await new Promise((done) => probe.close(done));
  const configPath = join(directory, "config.json");
  await writeFile(configPath, JSON.stringify(config(directory, `http://127.0.0.1:${nativePort}`, port)), { mode: 0o600 });
  const stateDir = join(directory, "state");
  const env = {
    PATH: process.env.PATH,
    HOME: directory,
    TMPDIR: directory,
    NO_COLOR: "1",
    OPENCLAW_STATE_DIR: stateDir,
    OPENCLAW_CONFIG_PATH: configPath,
    WECHAT_SHARED: sharedToken,
  };
  const entry = join(sdk, "openclaw.mjs");
  gateway = spawn(process.execPath, [entry, "gateway", "run"], { env, stdio: ["ignore", "pipe", "pipe"] });
  for (const stream of [gateway.stdout, gateway.stderr])
    stream.on("data", (chunk) => {
      log = (log + chunk).slice(-24000);
    });
  const until = async (label, predicate) => {
    const deadline = Date.now() + 30000;
    while (!(await predicate())) {
      if (fixture.errors.length) throw fixture.errors[0];
      if (gateway.exitCode !== null || gateway.signalCode || Date.now() >= deadline) throw Error(`Timed out: ${label}`);
      await delay(50);
    }
  };
  await until("two account event streams", () => fixture.streams.size === 2);
  const originalStream = fixture.streams.get("native-a");
  fixture.emit("work", "1", peer, "work-inbound test-account-tool");
  await until("work replies while personal is logged out", () => fixture.sends.length === 1);
  fixture.signedIn.add("native-a");
  fixture.emit("personal", "1", "identity-native-b", "allowed-pair", room);
  await until("first sibling turn after login", () => fixture.sends.length === 2);
  assert.equal(fixture.streams.get("native-a"), originalStream);
  fixture.emit("work", "2", "identity-native-a", "must-not-dispatch", room);
  fixture.emit("personal", "2", peer, "personal-inbound test-account-tool");
  await until("a reply from each bound agent", () => fixture.sends.filter(({ threadId }) => threadId === peer).length === 2);
  fixture.emit("personal", "3", peer, "personal-group-inbound", room);
  fixture.emit("work", "3", peer, "work-group-inbound", room);
  await until(
    "a group reply from each bound agent",
    () => fixture.sends.some(({ accountId, threadId }) => accountId === "native-b" && threadId === room) && fixture.sends.length >= 5,
  );
  fixture.emit("work", "4", "personal-only", "must-not-dispatch");
  await until("denied account event acknowledged", () => fixture.acks.get("native-b") === "4");
  const cli = (args) => exec(process.execPath, [entry, ...args], { env, timeout: 20000 });
  const getSnapshots = async () => {
    const { stdout: status } = await cli(["gateway", "call", "channels.status", "--json"]);
    return JSON.parse(status).channelAccounts["agent-wechat"];
  };
  const snapshots = await getSnapshots();
  assert.deepEqual(snapshots.map(({ name }) => name).sort(), ["Fixture personal", "Fixture work"]);
  assert.deepEqual(snapshots.map(({ accountId, connected, linked }) => [accountId, connected, linked]).sort(), [
    ["personal", true, true],
    ["work", true, true],
  ]);
  await cli([
    "gateway",
    "call",
    "send",
    "--params",
    JSON.stringify({
      channel: "agent-wechat",
      accountId: "work",
      to: peer,
      agentId: "bob",
      message: "proactive-work",
      idempotencyKey: "fixture-proactive-work",
    }),
    "--json",
  ]);
  await cli(["message", "send", "--channel", "agent-wechat", "--account", "personal", "--target", peer, "--message", "proactive-personal", "--json"]);
  assert.deepEqual(fixture.sends.map(({ accountId, text, threadId }) => [accountId, text, threadId]).sort(), [
    ["native-a", "proactive-personal", peer],
    ["native-a", "reply-from-alice", room],
    ["native-a", "reply-from-alice", room],
    ["native-a", "reply-from-alice", peer],
    ["native-b", "proactive-work", peer],
    ["native-b", "reply-from-bob", room],
    ["native-b", "reply-from-bob", peer],
  ]);
  for (const [name, { id, agent }] of Object.entries(accounts)) {
    const turns = fixture.models.filter(({ model }) => model === agent);
    const trace = JSON.stringify(turns);
    assert.ok(trace.includes(`${name}-inbound`));
    const results = turns.flatMap(({ messages }) => messages.filter(({ role }) => role === "tool"));
    assert.ok(trace.includes(`identity-${id}`), `The actual tool result must come from ${name}: ${JSON.stringify(results)}`);
    assert.ok(!trace.includes("must-not-dispatch"));
    assert.ok(!trace.includes(name === "work" ? "personal-inbound" : "work-inbound"));
    const { stdout: listing } = await cli(["gateway", "call", "sessions.list", "--params", JSON.stringify({ agentId: agent }), "--json"]);
    const keys = JSON.parse(listing).sessions.map(({ key }) => key);
    assert.ok(keys.includes(`agent:${agent}:agent-wechat:${name}:direct:${peer}`));
    assert.ok(keys.includes(`agent:${agent}:agent-wechat:group:${room}`));
  }
  assert.equal((await readdir(join(directory, "consumer"))).filter((file) => file.endsWith(".json")).length, 2);
  assert.equal(fixture.acks.get("native-a"), "3");
  fixture.disconnect("native-b");
  await until("work account stream dropped", () => !fixture.streams.has("native-b"));
  await until("work disconnect does not affect personal", async () => {
    const status = await getSnapshots();
    return (
      status.some(({ accountId, connected }) => accountId === "personal" && connected) &&
      status.some(({ accountId, connected }) => accountId === "work" && connected === false)
    );
  });
  assert.deepEqual(fixture.errors, []);
  console.log(`OpenClaw ${sdk}: multi-account simulation passed (bindings, SSE, permissions, pair suppression, tool results, replies and proactive send)`);
} catch (error) {
  console.error(log);
  throw error;
} finally {
  if (gateway && gateway.exitCode === null && !gateway.signalCode) {
    const done = once(gateway, "exit");
    gateway.kill("SIGKILL");
    await done;
  }
  for (const stream of fixture.streams.values()) stream.destroy();
  fixture.server.closeAllConnections();
  await new Promise((done) => fixture.server.close(done));
  await rm(directory, { recursive: true, force: true });
}
