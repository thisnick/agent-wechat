// Puts one hub through trouble that comes from outside, against the local
// upstream simulator. All accounts, data and the upstream are synthetic;
// nothing reaches WeChat. It runs beside soak.mjs and soak-extremes.mjs with the
// same `wx-dev`, and checks facts and counts, never how long something took:
// - an event-stream client that stops reading holds up neither the hub nor the
//   other clients, the hub stops reading events for it, and once it reads again
//   it gets every event;
// - names and messages with unusual characters, broken XML and unknown types
//   are read back unharmed, and the message after each one still arrives;
// - when the disk is full the hub still answers, says so when it can't save,
//   and once there is space again saves everything that arrived meanwhile, in
//   order and without a restart. Linux only; needs a C compiler (disk-full.c).
//
// SOAK_FAULTS_DIR keeps the data folder.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync } from "node:fs";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import * as counted from "./soak-counts.mjs";
import { Processes, Upstream, waitFor } from "./soak-harness.mjs";
import { Hub } from "./soak-hub.mjs";
import { StreamClient, streamFindings } from "./soak-streams.mjs";

const repository = resolve(import.meta.dirname, "../..");
const binary = resolve(process.env.WX_DEV_BINARY ?? join(repository, "packages/native-client-rust/target/debug/wx-dev"));
const account = "personal";
const temporary = process.env.SOAK_FAULTS_DIR ? null : await mkdtemp(join(tmpdir(), "agent-wechat-faults-"));
const data = process.env.SOAK_FAULTS_DIR ? resolve(process.env.SOAK_FAULTS_DIR) : join(temporary, "soak");
const CHAT = "sim_mei";
const processes = new Processes(binary, data);
const hub = new Hub(processes, account);
const started = Date.now();
// The disk is full while this file exists (disk-full.c).
const fullSwitch = `${data}-disk-full`;
// It creates this file when it first refuses a write.
const refused = `${data}-disk-full-refused`;
let upstream;
let room;

function log(text) {
  console.error(`[${((Date.now() - started) / 1000).toFixed(1)}s] ${text}`);
}

async function inbound(body, more = {}) {
  return (await upstream.control({ op: "inbound", account, peer: CHAT, body, ...more })).serverId;
}
async function arrived(serverId, what) {
  await waitFor(what, async () => (await hub.client.messages(account, CHAT, { limit: 50 })).items.some((item) => item.serverId === serverId), 120000);
}

/** The cursor and kind of all events after `cursor`, from the paged read. */
async function eventsAfter(cursor) {
  const events = [];
  let after = cursor;
  while (true) {
    const page = await hub.client.request(`v1/accounts/${account}/events?after=${after}&limit=100`);
    if (page.items.length === 0) return events;
    events.push(...page.items.map((item) => ({ cursor: item.cursor, kind: item.kind })));
    after = page.nextCursor;
  }
}

async function slowStreamClient() {
  const newest = await hub.client.request(`v1/accounts/${account}/events?newest=true&limit=1`);
  const start = newest.items.at(-1)?.cursor ?? "0";
  const open = () => new StreamClient().open(hub.endpoint, hub.token, account, start);
  const [first, second, slow] = await Promise.all([open(), open(), open()]);
  slow.pause();
  const { chats } = await upstream.control({ op: "backlog", account, rooms: [room], messages: 400 });
  await arrived(chats[CHAT].at(-1), "messages while a client is slow");
  await hub.idle();
  for (const [chat, ids] of Object.entries(chats)) await hub.checkMessages(chat, ids, "while a stream client is slow");
  const stored = await eventsAfter(start);
  const last = stored.at(-1).cursor;
  for (const client of [first, second]) {
    await waitFor("events of a client that kept reading", () => client.reached(last));
    assert.deepEqual(streamFindings(client.events, stored), [], "events of a client that kept reading");
  }
  const loops = (await hub.counts()).loops;
  log(
    `${stored.length} events; the slow client read ${slow.events.length}; loops busy ${counted.describe(loops.busy)}, running ${counted.describe(loops.running)}`,
  );
  slow.resume();
  await waitFor("events of the client that stopped reading", () => slow.reached(last));
  assert.deepEqual(streamFindings(slow.events, stored), [], "events of the client that stopped reading");
  for (const client of [first, second, slow]) client.close();
}

const text = (value) => [...Buffer.from(value, "utf8")];
// Every C1 control character and DEL, which XML allows and JSON doesn't escape.
const CONTROLS = Array.from({ length: 33 }, (_, index) => String.fromCodePoint(0x7f + index)).join("");
const NAMES = {
  "control characters": `Team${CONTROLS}`,
  "right-to-left text": "\u202eفريق الدعم\u202c עברית",
  emoji: "👩‍👩‍👧‍👦🏳️‍🌈🇨🇳👍🏽",
  "a very long name": "很长的群名".repeat(17),
  "markup and separators": "<b>&amp;\"'</b> ]]> %s \\n \u2028\u2029\ufeff",
};
const CONTENTS = {
  "control characters": [1, text(`before${CONTROLS}after`)],
  "every ASCII control character": [1, Array.from({ length: 32 }, (_, index) => index)],
  "invalid UTF-8": [1, [0x66, 0xff, 0xfe, 0xc3, 0x28, 0xed, 0xa0, 0x80, 0x6f]],
  "an empty text": [1, []],
  "a very long text": [1, text("长".repeat(20000))],
  "XML cut off": [49, text("<msg><appmsg><title>cut")],
  "XML with a wrong type": [49, text("<msg><appmsg><title>x</title><type>99999999999999999999</type></appmsg></msg>")],
  "deeply nested XML": [49, text(`<msg>${"<a>".repeat(3000)}${"</a>".repeat(3000)}</msg>`)],
  "an image without XML": [3, text("not xml")],
  "a voice message without fields": [34, text("<msg/>")],
  "a contact card with odd names": [42, text(`<msg username="" nickname="${CONTROLS}"/>`)],
  "a system message without content": [10002, text("<sysmsg/>")],
  "an unknown type": [987654, text("unknown")],
  "an unknown app type": [49, text("<msg><appmsg><title>new</title><type>987654</type></appmsg></msg>")],
};

async function oddContent() {
  const problems = [];
  for (const [what, name] of Object.entries(NAMES)) {
    await upstream.control({ op: "group_change", account, room, name });
    let shown;
    await waitFor(`a group name with ${what}`, async () => {
      shown = (await hub.client.group(account, room)).displayName ?? "";
      return shown === name;
    }).catch(() => problems.push(`${what}: a group named ${JSON.stringify(name)} shows as ${JSON.stringify(shown)}`));
  }
  for (const [what, [type, content]] of Object.entries(CONTENTS)) {
    const { serverId } = await upstream.control({ op: "raw_inbound_message", account, peer: CHAT, message_type: type, content });
    const next = await inbound(`After ${what}`);
    await arrived(next, `the message after ${what}`);
    const items = (await hub.client.messages(account, CHAT, { limit: 5 })).items;
    const odd = items.find((item) => item.serverId === serverId);
    log(`  ${what}: ${odd ? JSON.stringify(odd).slice(0, 160) : "not listed"}`);
  }
  await hub.idle();
  await hub.client.threads(account, { limit: 50 });
  await hub.client.searchMessages(account, { limit: 20, search: "After" });
  assert.deepEqual(problems, [], "names with unusual characters");
}

/**
 * The answer to a request on a full disk, or undefined when the hub said that it
 * can't use its storage. Any other error hides the reason from the user.
 */
async function onFullDisk(what, request) {
  try {
    return await request();
  } catch (error) {
    assert.deepEqual([error.status, error.code], [503, "local_storage_failed"], `${what} on a full disk`);
    return undefined;
  }
}

async function fullDisk() {
  const before = await hub.counts();
  await writeFile(fullSwitch, "");
  const ids = [];
  // Large ones, which no space left over inside the files can hold.
  for (let index = 0; index < 100; index++) ids.push(await inbound(`While full ${index} ${"x".repeat(60000)}`));
  await waitFor("a write that finds the disk full", () => existsSync(refused));
  const queued = await onFullDisk("a send", () => hub.client.sendText(account, CHAT, "On a full disk", "disk-full-1"));
  assert.equal((await fetch(`${hub.endpoint}/health`)).status, 200);
  const listed = await onFullDisk("reading messages", () => hub.client.messages(account, CHAT, { limit: 1 }));
  const newest = ids.indexOf(listed?.items[0].serverId);
  log(
    `full: ${newest + 1} of ${ids.length} messages listed; ${counted.describe(counted.since(await hub.counts(), before).sync)}; the send was ${queued ? "queued" : "refused"}`,
  );
  assert.ok(newest < ids.length - 1, "the disk filled up before all messages were saved");
  await rm(fullSwitch);
  await arrived(ids.at(-1), "messages that arrived while the disk was full");
  await hub.idle();
  await hub.checkMessages(CHAT, ids, "that arrived while the disk was full");
  // Sending the refused one again with its key must not send it twice.
  for (const [body, key] of [
    ["On a full disk", "disk-full-1"],
    ["Saved", "disk-full-2"],
  ]) {
    const intent = await hub.client.sendText(account, CHAT, body, key);
    await waitFor("a send after the disk was full", async () => (await hub.client.send(account, intent.id)).state === "accepted");
  }
  log("recovered from a full disk");
}

// The library that makes the disk look full, or none where it can't be built.
function diskFull() {
  if (process.platform !== "linux") return undefined;
  const library = `${data}-disk-full.so`;
  execFileSync("cc", ["-shared", "-fPIC", "-O1", "-o", library, join(import.meta.dirname, "disk-full.c"), "-ldl"]);
  return { LD_PRELOAD: library, DISK_FULL_ROOT: `${data}/`, DISK_FULL_SWITCH: fullSwitch, DISK_FULL_REFUSED: refused };
}

try {
  const remote = await processes.start("upstream");
  upstream = new Upstream(remote.ready.upstream, (await readFile(remote.ready.controlTokenFile, "utf8")).trim());
  const env = diskFull();
  await hub.start(upstream.address, env);
  await hub.signIn(upstream);
  room = (await upstream.control({ op: "large_group", account, members: 10 })).room;
  await waitFor("the group", async () => (await hub.client.group(account, room)).id);
  await hub.idle();
  log("signed in");
  const problems = [];
  for (const [name, stage] of Object.entries({ slowStreamClient, ...(env ? { fullDisk } : {}), oddContent })) {
    await stage().then(
      () => log(`${name}: ok`),
      (error) => {
        problems.push(name);
        console.error(`${name} FAILED`, error, hub.process.diagnostics());
      },
    );
    await rm(fullSwitch, { force: true });
  }
  await hub.stop();
  await hub.start(upstream.address);
  await hub.connected();
  await hub.stop();
  assert.deepEqual(problems, []);
  console.log(JSON.stringify({ ok: true }));
} catch (error) {
  console.error(hub.process?.diagnostics() ?? "the hub never started");
  throw error;
} finally {
  await upstream?.shutdown();
  await processes.stopAll();
  if (temporary) await rm(temporary, { recursive: true, force: true });
}
