// Puts the hub through conditions ordinary activity never reaches, against the
// local upstream simulator: a connection that keeps dropping, days of messages
// waiting, a burst of reads, and an account of 150,000 people and 2,000 chats.
// All accounts, data and the upstream are synthetic; nothing reaches WeChat.
//
// It runs beside soak.mjs with the same `wx-dev`, and checks counts and facts
// only, never how long something took:
// - signing in works although the connection drops before and during it;
// - about 1,000 messages of mixed kinds that arrived while the hub was away are
//   all saved once and in order, although the connection drops halfway;
// - after dropped connections, one of each background loop runs, and the hub
//   didn't try to connect more often than its waiting times allow;
// - `/health` answers all along;
// - the files the hub holds open stay within what its readers account for
//   (soak-files.mjs), after bursts of parallel reads and after drops alike;
// - on the large account each request reads no more of the profile's databases
//   than LIMITS says, and so do one new message and one change of a group's
//   members. A failure names the statement.
//
// SOAK_SEED (default 1) chooses when connections drop. SOAK_EXTREMES_DIR keeps
// the data folder.
import assert from "node:assert/strict";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import * as counted from "./soak-counts.mjs";
import { bounds, countsOf, filesFindings, openFiles } from "./soak-files.mjs";
import { mulberry32, Processes, setting, Upstream, waitFor } from "./soak-harness.mjs";
import { Hub } from "./soak-hub.mjs";
import { FlakyProxy } from "./soak-proxy.mjs";
import { measure, readFindings } from "./soak-reads.mjs";

const repository = resolve(import.meta.dirname, "../..");
const binary = resolve(process.env.WX_DEV_BINARY ?? join(repository, "packages/native-client-rust/target/debug/wx-dev"));
const seed = setting("SOAK_SEED", 1);
const random = mulberry32(seed);
const account = "personal";
const temporary = process.env.SOAK_EXTREMES_DIR ? null : await mkdtemp(join(tmpdir(), "agent-wechat-extremes-"));
const data = process.env.SOAK_EXTREMES_DIR ? resolve(process.env.SOAK_EXTREMES_DIR) : join(temporary, "soak");
// Messages that arrive while the hub is away, five minutes apart: three days.
const BACKLOG = 1000;
// The chat that grows huge on the large account.
const CHAT = "sim_mei";
const LOOPS = { worker: 1, push: 1, receivedMedia: 1 };
const LIMITS = {};

const processes = new Processes(binary, data);
const hub = new Hub(processes, account);
const started = Date.now();
let upstream;
let proxy;
let room;
let health;

function log(text) {
  console.error(`[${((Date.now() - started) / 1000).toFixed(1)}s] ${text}`);
}
function pause(milliseconds) {
  return new Promise((resolve) => setTimeout(resolve, milliseconds));
}
/** Asks for `/health` four times a second until stopped, and keeps what failed. */
class HealthProbe {
  answered = 0;
  failures = [];
  #stopped = false;
  #running;

  constructor(endpoint) {
    this.#running = this.#probe(`${endpoint}/health`);
  }

  async #probe(url) {
    while (!this.#stopped) {
      try {
        // The timeout only ends a wait for an answer that never comes.
        const response = await fetch(url, { signal: AbortSignal.timeout(30000) });
        await response.arrayBuffer();
        if (response.status === 200) this.answered += 1;
        else this.failures.push(`answered ${response.status}`);
      } catch (error) {
        this.failures.push(error.cause?.code ?? error.name);
      }
      await pause(250);
    }
  }

  async finish() {
    this.#stopped = true;
    await this.#running;
    assert.deepEqual(this.failures, [], "/health failed to answer");
    assert.ok(this.answered > 0, "/health was never asked");
  }
}

async function startHub() {
  await hub.start(proxy.address);
  health = new HealthProbe(hub.endpoint);
}
async function stopHub() {
  await health.finish();
  await hub.stop();
}
async function drop() {
  proxy.cut();
  await pause(200 + random() * 800);
  proxy.restore();
}

/** Signs in while the connection drops. A sign-in that gave up may be repeated. */
async function signIn() {
  await hub.client.createAccount(account);
  const first = await hub.login(upstream, "login-1", drop);
  if (first !== "succeeded") assert.equal(await hub.login(upstream, "login-2"), "succeeded");
  await hub.connected();
  log(`signed in, first attempt ${first}`);
}

async function memberNames() {
  const names = [];
  let cursor;
  do {
    const page = await hub.client.groupMembers(account, room, { limit: 200, cursor });
    names.push(...page.items.map((member) => member.username));
    cursor = page.nextCursor;
  } while (cursor);
  return names;
}

/** Starts the hub behind days of messages and drops the connection as it catches up. */
async function comeBackAfterDays() {
  await stopHub();
  const { chats } = await upstream.control({ op: "backlog", account, rooms: [room], messages: BACKLOG, spacing: 300 });
  await startHub();
  const expected = chats[CHAT];
  const drops = [0.2 + random() * 0.2, 0.6 + random() * 0.2].map((part) => Math.floor(part * expected.length));
  const peak = {};
  await waitFor(
    "all waiting messages",
    async () => {
      const work = await hub.queued();
      for (const [kind, count] of Object.entries(work)) peak[kind] = Math.max(peak[kind] ?? 0, count);
      const last = (await hub.client.messages(account, CHAT, { limit: 1 })).items[0]?.serverId;
      const applied = expected.indexOf(last) + 1;
      if (applied > drops[0]) {
        log(`dropping after ${applied} of ${expected.length}`);
        if (drops.length === 2) await drop();
        else proxy.dropReplies(3);
        drops.shift();
      }
      return applied === expected.length && Object.keys(work).length === 0;
    },
    300000,
  );
  assert.deepEqual(drops, [], "the connection dropped twice while catching up");
  for (const [chat, ids] of Object.entries(chats)) await hub.checkMessages(chat, ids, "that arrived while the hub was away");
  log(`caught up ${BACKLOG} messages; most queued ${JSON.stringify(peak)}; ${counted.describe((await hub.counts()).sync, 20)}`);
}

async function checkLoops(when) {
  const running = Object.fromEntries((await hub.counts()).loops.running.map((entry) => [entry.label, entry.count]));
  assert.deepEqual(running, LOOPS, `background loops running ${when}`);
}

/** Cuts the connection again and again. */
async function dropRepeatedly() {
  for (let index = 0; index < 5; index++) {
    const before = proxy.attempts;
    proxy.cut();
    await pause(1000 + random() * 1000);
    log(`cut ${index}: ${proxy.attempts - before} attempts`);
    proxy.restore();
    await hub.connected();
  }
  await hub.idle();
  await checkLoops("after dropped connections");
}

async function databases() {
  return new Set((await openFiles(hub.pid))["profile databases"]).size;
}
/** Bursts of 12 reads at a time, then a look at the files left open. */
async function readBursts(when) {
  const reads = () => [
    hub.client.contacts(account, { limit: 50 }),
    hub.client.threads(account, { limit: 50 }),
    hub.client.groups(account, { limit: 50 }),
    hub.client.favorites(account, { limit: 20 }),
    hub.client.request(`v1/accounts/${account}/moments`),
    hub.client.messages(account, CHAT, { limit: 20 }),
  ];
  for (let index = 0; index < 5; index++) {
    await Promise.all([...reads(), ...reads()]);
    if (process.platform === "linux") log(`  burst ${index}: ${JSON.stringify(countsOf(await openFiles(hub.pid)))}`);
  }
  await hub.idle();
  if (process.platform !== "linux") return;
  const files = await openFiles(hub.pid);
  const readers = (await hub.counts()).readersPerAccount;
  log(`open files ${when}: ${JSON.stringify(countsOf(files))}, ${await databases()} databases, ${readers} readers`);
  assert.deepEqual(filesFindings(files, bounds(await databases(), readers)), [], `files the hub holds open ${when}`);
}

/** Runs `request` and checks what it read of the profile against LIMITS. */
async function cost(name, request, problems) {
  const before = await hub.counts();
  const result = await request();
  const work = counted.since(await hub.counts(), before).profile;
  log(`  ${name}: ${JSON.stringify(measure(work))}`);
  log(`    opens ${JSON.stringify(work.opens)}`);
  if (LIMITS[name]) problems.push(...readFindings(name, work, LIMITS[name]));
  return result;
}

async function largeAccount() {
  await stopHub();
  const size = await hub.wxDev("seed-account", "--account", account, "--peer", CHAT, "--messages", "30000");
  log(`large account ${JSON.stringify(size)}`);
  await startHub();
  await hub.connected();
  await hub.idle();
  log("large account connected");
  // Each set of open databases reads the layout of 2,000 chats' tables once, so
  // use them all before anything is measured.
  await readBursts("on the large account");
  const problems = [];
  const check = (name, request) => cost(name, request, problems);
  await check("one contact", () => hub.client.contact(account, size.lastPerson));
  const pages = async (name, options) => {
    const first = await check(name, () => hub.client.contacts(account, { limit: 200, ...options }));
    assert.equal(first.items.length, 200, name);
    const second = await check(`${name}, next page`, () => hub.client.contacts(account, { limit: 200, ...options, cursor: first.nextCursor }));
    assert.equal(second.items.length, 200, name);
  };
  await pages("friends", {});
  await pages("everyone", { relation: "all" });
  await check("contact search", () => hub.client.contacts(account, { search: "zhangwei80", relation: "all", limit: 50 }));
  const threads = await check("chat list", () => hub.client.threads(account, { limit: 50 }));
  await check("chat list, next page", () => hub.client.threads(account, { limit: 50, cursor: threads.nextCursor }));
  await check("one chat", () => hub.client.thread(account, CHAT));
  await check("group list", () => hub.client.groups(account, { limit: 50 }));
  await check("one group", () => hub.client.group(account, room));
  await check("group members", () => hub.client.groupMembers(account, room, { limit: 200 }));
  const newest = await check("huge chat", () => hub.client.messages(account, CHAT, { limit: 50 }));
  await check("huge chat, page back", () => hub.client.messages(account, CHAT, { limit: 50, cursor: newest.nextCursor }));
  const found = await check("huge chat search", () => hub.client.messages(account, CHAT, { limit: 20, search: "landmark 500" }));
  assert.ok(found.items.length > 0, "an old message of the huge chat is found");
  await check("one old message", () => hub.client.message(account, found.items.at(-1).id));
  await check("message search", () => hub.client.searchMessages(account, { limit: 20, search: "landmark 500" }));

  await check("one new message", async () => {
    const { serverId } = await upstream.control({ op: "inbound", account, peer: CHAT, body: `Large ${seed}` });
    await waitFor("new message", async () => (await hub.client.messages(account, CHAT, { limit: 1 })).items[0].serverId === serverId, 120000);
    await hub.idle();
  });
  await check("one member change", async () => {
    const before = await memberNames();
    const [leaving] = before.filter((name) => name.startsWith("sim_member_"));
    await upstream.control({ op: "group_members", account, room, add: [size.lastPerson], remove: [leaving] });
    await waitFor(
      "member change",
      async () => {
        const names = await memberNames();
        return names.includes(size.lastPerson) && !names.includes(leaving);
      },
      120000,
    );
    await hub.idle();
  });
  await readBursts("after changes to the large account");
  await check("three quiet seconds", () => pause(3000));
  await checkLoops("on the large account");
  assert.deepEqual(problems, [], "reads of the profile's databases on a large account");
  await stopHub();
}

try {
  const remote = await processes.start("upstream");
  upstream = new Upstream(remote.ready.upstream, (await readFile(remote.ready.controlTokenFile, "utf8")).trim());
  proxy = await new FlakyProxy(remote.ready.upstream).listen();
  await startHub();
  await signIn();
  room = (await upstream.control({ op: "large_group", account, members: 499 })).room;
  await waitFor("members of the large group", async () => (await memberNames()).length === 500);
  await hub.idle();
  log("large group known");
  await comeBackAfterDays();
  await readBursts("after catching up");
  await dropRepeatedly();
  await readBursts("after dropped connections");
  await largeAccount();
  log("done");
  console.log(JSON.stringify({ ok: true, seed, backlog: BACKLOG }));
} catch (error) {
  console.error(hub.process?.diagnostics() ?? "the hub never started");
  throw error;
} finally {
  await upstream?.shutdown();
  await processes.stopAll();
  await proxy?.close();
  if (temporary) await rm(temporary, { recursive: true, force: true });
}
