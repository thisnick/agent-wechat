// WIP
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { promisify } from "node:util";
import { NativeWeChatClient } from "../../packages/shared/src/native-client.ts";
import * as counted from "./soak-counts.mjs";
import { Processes, setting, Upstream, waitFor } from "./soak-harness.mjs";
import { FlakyProxy } from "./soak-proxy.mjs";

const repository = resolve(import.meta.dirname, "../..");
const binary = resolve(process.env.WX_DEV_BINARY ?? join(repository, "packages/native-client-rust/target/debug/wx-dev"));
const execute = promisify(execFile);
const seed = setting("SOAK_SEED", 1);
const account = "personal";
const temporary = await mkdtemp(join(tmpdir(), "agent-wechat-extremes-"));
const data = join(temporary, "soak");
const processes = new Processes(binary, data);
const t0 = Date.now();
const log = (text) => console.error(`[${((Date.now() - t0) / 1000).toFixed(1)}s] ${text}`);
let upstream, proxy, hub, token, a, room;

async function wxDev(...args) {
  const { stdout } = await execute(binary, [args[0], "--data-dir", data, ...args.slice(1)], { timeout: 300000, maxBuffer: 64 << 20 });
  return JSON.parse(stdout);
}
async function startHub() {
  hub = await processes.start("hub", ["--upstream", proxy.address, "--print-counts-on-exit"]);
  token = (await readFile(hub.ready.tokenFile, "utf8")).trim();
  a = new NativeWeChatClient({ baseUrl: hub.ready.endpoint, token });
}
async function stopHub() {
  const status = await a.status();
  await a.request("v1/daemon/shutdown", {
    method: "POST",
    body: JSON.stringify({ pid: status.pid, serverId: status.serverId, ownershipGeneration: status.ownershipGeneration }),
  });
  await waitFor("hub shutdown", () => hub.child.exitCode !== null || hub.child.signalCode !== null);
}
const counts = () => counted.readCounts(hub.ready.endpoint, token);
const connected = async () => {
  try {
    await waitFor("push connected", async () => (await a.account(account)).incomingTransport === "simulator_push", Number(process.env.WAIT ?? 30000));
  } catch (error) {
    log(`STUCK ${JSON.stringify(await a.account(account))}`);
    console.error(hub.diagnostics());
    console.error(JSON.stringify((await a.request(`v1/accounts/${account}/events?limit=20`).catch((e) => String(e)))).slice(0, 1500));
    const c = await counts();
    console.error("worker", JSON.stringify(c.worker), JSON.stringify(c.loops));
    console.error("state", JSON.stringify((await upstream.state()).accounts).slice(0, 1500));
    for (const n of ["runs", "vmSteps"]) for (const e of [...c.profile[n]].sort((x, y) => y.count - x.count).slice(0, 8)) console.error(`  ${n} x${e.count} ${e.label.slice(0, 200)}`);
    throw error;
  }
};
async function cost(label, run) {
  const before = await counts();
  let result, error;
  try {
    result = await run();
  } catch (e) {
    error = e;
  }
  const work = counted.since(await counts(), before).profile;
  const t = (n) => counted.total(work[n]);
  log(
    `${label}: items ${result?.items?.length ?? "-"}, rows ${t("rows")}, fullscan ${t("fullscanSteps")}, vm ${t("vmSteps")}, runs ${t("runs")}, opens ${t("opens")}${error ? ` ERROR ${error.message}` : ""}`,
  );
  for (const [n, k] of [
    ["fullscanSteps", 3],
    ["vmSteps", 4],
  ]) {
    const top = [...work[n]]
      .sort((x, y) => y.count - x.count)
      .slice(0, k)
      .filter((e) => e.count > 2000);
    for (const e of top) console.error(`      ${n} ×${e.count} runs ${counted.countOf(work.runs, e.label)} ${e.label}`);
  }
  return result;
}
async function memberNames() {
  const names = [];
  let cursor;
  do {
    const page = await a.groupMembers(account, room, { limit: 200, cursor });
    names.push(...page.items.map((member) => member.username));
    cursor = page.nextCursor;
  } while (cursor);
  return names;
}
async function idleQueue() {
  await waitFor("work to finish", async () => Object.keys((await wxDev("queued"))[account]).length === 0, 240000);
}

try {
  const remote = await processes.start("upstream");
  upstream = new Upstream(remote.ready.upstream, (await readFile(remote.ready.controlTokenFile, "utf8")).trim());
  proxy = await new FlakyProxy(remote.ready.upstream).listen();
  await startHub();
  await a.createAccount(account);
  const operation = await a.login(account, { strategy: "qr", qrRefresh: { mode: "manual", maxRefreshes: 0 } }, "login-1");
  await waitFor("QR ready", async () => (await a.operation(account, operation.id)).state === "awaiting_scan");
  await upstream.control({ op: "login", account, status: "approved" });
  await waitFor("signed in", async () => (await a.operation(account, operation.id)).state === "succeeded", 120000);
  await connected();
  room = (await upstream.control({ op: "large_group", account, members: 499 })).room;
  await waitFor("large group members", async () => (await memberNames()).length === 500);
  await idleQueue();
  const own = (await a.account(account)).ownUsername;
  log("signed in, group known");
  const requests = (size) => [
    ["one friend", () => a.contact(account, size.firstFriend)],
    ["one cached person", () => a.contact(account, size.lastPerson)],
    ["contacts page 50", () => a.contacts(account, { limit: 50 })],
    ["contacts all page 200", () => a.contacts(account, { limit: 200, relation: "all" })],
    ["contacts search", () => a.contacts(account, { search: "zhangwei800", limit: 50 })],
    ["contacts search all", () => a.contacts(account, { search: "zhangwei80", relation: "all", limit: 50 })],
    ["threads 50", () => a.threads(account, { limit: 50 })],
    ["threads 200", () => a.threads(account, { limit: 200 })],
    ["one thread", () => a.thread(account, "sim_mei")],
    ["groups 50", () => a.groups(account, { limit: 50 })],
    ["one group", () => a.group(account, room)],
    ["members 200", () => a.groupMembers(account, room, { limit: 200 })],
    ["messages 50", () => a.messages(account, "sim_mei", { limit: 50 })],
    ["search one chat", () => a.messages(account, "sim_mei", { limit: 20, search: "landmark 97500" })],
    ["search one chat old", () => a.messages(account, "sim_mei", { limit: 20, search: "landmark 500" })],
    ["search all", () => a.searchMessages(account, { limit: 20, search: "landmark 97500" })],
  ];
  const activity = async () => {
    await cost("one new message", async () => {
      const text = `New ${Math.random()}`;
      await upstream.control({ op: "inbound", account, peer: "sim_mei", body: text });
      await waitFor("message", async () => (await a.messages(account, "sim_mei", { limit: 1 })).items[0].body === text);
      await idleQueue();
    });
    await cost("one member change", async () => {
      const n = Math.floor(Math.random() * 8000 + 1000);
      const target = (await a.groupMembers(account, room, { limit: 200 })).items.find((m) => m.username.startsWith("sim_member_")).username;
      await upstream.control({ op: "group_members", account, room, add: [`sim_member_${n}`], remove: [target] });
      await waitFor(
        "member",
        async () => (await a.request(`v1/accounts/${account}/groups/${encodeURIComponent(room)}/members/${target}`).catch((e) => e.status)) === 404 || true,
      );
      await new Promise((r) => setTimeout(r, 4000));
      await idleQueue();
    });
    await cost("5s idle", () => new Promise((r) => setTimeout(r, 5000)));
  };
  for (const [label, run] of requests({ firstFriend: "sim_mei", lastPerson: "sim_daniel" })) await cost(`small ${label}`, run);
  if (!process.env.QUICK) await activity();
  await stopHub();
  log("stopped");
  const size = await wxDev("seed-account", "--account", account, "--peer", "sim_mei", ...(process.env.SEED_ARGS ?? "").split(" ").filter(Boolean));
  log(`seeded ${JSON.stringify(size)}`);
  if (process.env.PROBE) {
    await startHub();
    await connected();
    for (let i = 0; i < 2; i++) await cost(`PROBE ${process.env.SEED_ARGS} messages limit 1`, () => a.messages(account, "sim_mei", { limit: 1 }));
    await activity();
    await cost("PROBE thread", () => a.thread(account, "sim_mei"));
    await cost("PROBE search all", () => a.searchMessages(account, { limit: 5, search: "landmark 500" }));
    await cost("PROBE search chat", () => a.messages(account, "sim_mei", { limit: 5, search: "landmark 500" }));
    process.exit(0);
  }
  const backlog = await upstream.control({ op: "backlog", account, rooms: [room], messages: Number(process.env.BACKLOG ?? 3000), spacing: 60 });
  log("backlog queued");
  await startHub();
  const before = await counts();
  await connected();
  log("connected");
  let peak = {},
    shown = Date.now(),
    lastCounts = await counts();
  await waitFor(
    "backlog applied",
    async () => {
      const queued = (await wxDev("queued"))[account];
      for (const [k, v] of Object.entries(queued)) peak[k] = Math.max(peak[k] ?? 0, v);
      const last = await a.messages(account, "sim_mei", { limit: 1 });
      if (Date.now() - shown > 10000) {
        shown = Date.now();
        const now = await counts();
        const c = counted.since(now, lastCounts).profile;
        lastCounts = now;
        log(`queue ${JSON.stringify(queued)} last ${last.items[0]?.serverId === backlog.chats.sim_mei.at(-1)} opens ${counted.describe(c.opens, 5)} runs ${counted.total(c.runs)} loops ${JSON.stringify(now.loops?.busy)}`);
        for (const n of ["vmSteps", "rows"]) for (const e of [...c[n]].sort((x, y) => y.count - x.count).slice(0, 5)) console.error(`  ${n} x${e.count} runs ${counted.countOf(c.runs, e.label)} ${e.label.slice(0, 180)}`);
      }
      return last.items[0]?.serverId === backlog.chats.sim_mei.at(-1) && Object.keys(queued).length === 0;
    },
    Number(process.env.WAIT ?? 600000),
  );
  const caught = counted.since(await counts(), before);
  log(`caught up; peak ${JSON.stringify(peak)}; sync ${counted.describe(caught.sync, 20)}`);
  for (const n of ["rows", "fullscanSteps", "vmSteps", "opens"]) {
    console.error(`   ${n} ${counted.total(caught.profile[n])}`);
    for (const e of [...caught.profile[n]].sort((x, y) => y.count - x.count).slice(0, 6))
      console.error(`      ${n} ×${e.count} runs ${counted.countOf(caught.profile.runs, e.label)} ${e.label}`);
  }
  for (const round of [1, 2]) for (const [label, run] of requests(size)) await cost(`large(${round}) ${label}`, run);
  let cursor,
    pages = 0,
    n = 0;
  await cost("friend walk", async () => {
    do {
      const page = await a.contacts(account, { limit: 200, cursor });
      n += page.items.length;
      pages += 1;
      cursor = page.nextCursor;
    } while (cursor);
  });
  log(`walked ${n} friends in ${pages} pages`);
  cursor = undefined;
  for (let i = 0; i < 3; i++)
    await cost(`page back ${i}`, async () => {
      const page = await a.messages(account, "sim_mei", { limit: 200, cursor });
      cursor = page.nextCursor;
      return page;
    });
  await activity();
  await stopHub();
  log("done");
} finally {
  if (upstream) await upstream.shutdown();
  await processes.stopAll();
  await proxy?.close();
  if (temporary) await rm(temporary, { recursive: true, force: true });
}
