import test from "node:test";
import assert from "node:assert/strict";
import { NativeApiError } from "@agent-wechat/shared";
import { HubSession } from "../src/session.ts";
import { PENDING_NAME } from "../src/session-people.ts";

const ACCOUNT = "a";
const SELF = "wxid_self";
const GROUP = "team@chatroom";
const PAGE = 200;

const page = (items, nextCursor = null) => ({ items, nextCursor, asOfEventCursor: "20", sourceGeneration: "1", coverage: {} });
const person = (id, displayName, relation = "non_contact") => ({ id, username: id, displayName, nickname: displayName, remark: null, relation });
const thread = (id, extra = {}) => ({
  id,
  accountId: ACCOUNT,
  peerId: id,
  kind: id.endsWith("@chatroom") ? "group" : "direct",
  displayName: id,
  unreadCount: 0,
  readStateVersion: "1",
  lastMessage: null,
  history: {},
  ...extra,
});

async function until(condition, label) {
  for (let i = 0; i < 400; i++) {
    if (condition()) return;
    await new Promise((done) => setTimeout(done, 5));
  }
  assert.ok(condition(), `timed out waiting for ${label}`);
}

/** Long enough for a debounced reload that should not happen to have started. */
const settle = () => new Promise((done) => setTimeout(done, 120));

const tooLate = () => {
  let release;
  const gate = new Promise((done) => {
    release = done;
  });
  return { gate, release };
};

/**
 * A hub with `friends` friends and any number of other saved people, which counts what it is
 * asked. A read of everyone, or of anyone the test did not name, fails the test.
 */
function account(t, { friends = 1, others = [], members = [], threads = [thread("friend_0")], overrides = {}, cache, now } = {}) {
  const saved = new Map();
  for (let i = 0; i < friends; i++) saved.set(`friend_${i}`, person(`friend_${i}`, `Friend ${i}`, "friend"));
  for (const other of others) saved.set(other.id, other);
  saved.set(SELF, person(SELF, "Me"));
  const reads = { friendPages: 0, members: 0, contacts: [] };
  const client = {
    accounts: async () => ({ items: [{ id: ACCOUNT, authenticated: true, ownUsername: SELF }] }),
    capabilities: async () => ({ mediaKinds: [] }),
    threads: async () => page(threads),
    thread: async (_account, id) => threads.find((item) => item.id === id) ?? thread(id),
    messages: async () => page([]),
    contacts: async (_account, options) => {
      assert.equal(options.relation, "friend", "only friends are listed");
      reads.friendPages++;
      const rows = [...saved.values()].filter((row) => row.relation === "friend");
      const start = Number(options.cursor ?? 0);
      return page(rows.slice(start, start + PAGE), start + PAGE < rows.length ? String(start + PAGE) : null);
    },
    contact: async (_account, id) => {
      reads.contacts.push(id);
      const row = saved.get(id);
      if (!row) throw new NativeApiError(404, "not_found");
      return row;
    },
    group: async (_account, id) => ({ id, displayName: id }),
    groupMembers: async () => {
      reads.members++;
      return page(members);
    },
    async *watch(_account, _after, signal) {
      await new Promise((done) => (signal.aborted ? done() : signal.addEventListener("abort", done, { once: true })));
    },
    ...overrides,
  };
  const hub = new HubSession(client, undefined, cache, now);
  t.after(() => hub.close());
  return {
    hub,
    client,
    saved,
    reads,
    names: () => hub.snapshot().contacts.map((row) => row.displayName),
    /** Activate, then forget the reads it made. */
    async open() {
      await hub.activate(ACCOUNT);
      await until(() => hub.snapshot().contacts.some((row) => row.id === SELF), "friends and the account's own contact");
      const first = { ...reads };
      Object.assign(reads, { friendPages: 0, members: 0, contacts: [] });
      return first;
    },
    changed: (contactId) => hub.consume({ cursor: "21", kind: "contact.updated", data: { contactId, origin: "live", source: "remote_sync" } }, ACCOUNT),
  };
}

/** Browser storage holding what the last session saved. */
const lastSession = (contacts) => ({
  readAccount: async () => ({ cursor: "20", threads: [thread("friend_0")], contacts, ownUsername: SELF, histories: new Map() }),
  writeAccount: async () => {},
  clearAccount: async () => {},
  clearHistory: async () => {},
  rememberAccount() {},
  lastAccount: () => null,
  saveView() {},
  view: () => ({ thread: null }),
  checkpoint: async () => {},
});

const member = (id, extra = {}) => ({ id, username: id, displayName: id, nickname: null, roomDisplayName: null, ...extra });

test("starting reads the friends and the account's own contact, however many other people are saved", async (t) => {
  const others = Array.from({ length: 5000 }, (_, i) => person(`stranger_${i}`, `Stranger ${i}`));
  const f = account(t, { friends: 450, others });
  const first = await f.open();
  assert.deepEqual(first, { friendPages: 3, members: 0, contacts: [SELF] });
  assert.equal(f.hub.snapshot().contacts.length, 451);
  assert.deepEqual(f.names().slice(0, 2), ["Friend 0", "Friend 1"], "friends keep the hub's order");
});

test("a friend list past 500 pages loads, and a repeated cursor still fails", async (t) => {
  let pages = 0;
  const f = account(t, {
    overrides: {
      contacts: async (_account, { cursor }) => {
        const index = Number(cursor ?? 0);
        pages++;
        return page([person(`friend_${index}`, `Friend ${index}`, "friend")], index < 600 ? String(index + 1) : null);
      },
    },
  });
  await f.open();
  assert.equal(pages, 601);
  assert.equal(f.hub.snapshot().contacts.filter((row) => row.relation === "friend").length, 601);

  f.client.contacts = async () => page([], "again");
  await assert.rejects(f.hub.refresh(), /Repeated inventory cursor/);
});

test("one member-list read names every stranger in a group", async (t) => {
  const members = Array.from({ length: 150 }, (_, i) => member(`stranger_${i}`, { nickname: `Stranger ${i}`, displayName: `Stranger ${i}` }));
  members.push(member("stranger_remark", { nickname: "Nick", displayName: "My remark" }));
  members.push(member("stranger_alias", { nickname: "Nick", roomDisplayName: "Group alias", displayName: "Group alias" }));
  const f = account(t, { threads: [thread("friend_0"), thread(GROUP)], members });
  await f.open();
  await f.hub.select(GROUP);
  f.reads.members = 0;

  const { people } = f.hub;
  for (const { id } of members) assert.equal(people.name(id), PENDING_NAME, "an ID is not shown while a name is on its way");
  await until(() => people.name("stranger_149") === "Stranger 149", "member names");
  for (let i = 0; i < 150; i++) assert.equal(people.name(`stranger_${i}`), `Stranger ${i}`);
  assert.equal(people.name("stranger_remark"), "My remark");
  assert.equal(people.name("stranger_alias"), "Nick", "a name for one group is not the person's name");
  await settle();
  assert.deepEqual(f.reads, { friendPages: 0, members: 1, contacts: [] });
});

test("someone who left the group is read once by ID, and someone unknown is not asked for again", async (t) => {
  const f = account(t, {
    threads: [thread("friend_0"), thread(GROUP)],
    others: [person("left", "Left Early")],
    members: [member("here", { nickname: "Here" })],
  });
  await f.open();
  await f.hub.select(GROUP);
  f.reads.members = 0;

  const { people } = f.hub;
  people.name("left");
  people.name("unknown");
  await until(() => people.name("left") === "Left Early" && people.name("unknown") === undefined, "both lookups");
  for (let i = 0; i < 20; i++) {
    people.name("left");
    people.name("unknown");
    await Promise.resolve();
  }
  await settle();
  assert.equal(f.reads.members, 1);
  assert.deepEqual(f.reads.contacts.toSorted(), ["left", "unknown"]);
});

test("a group whose member list can't be read still names its people, four reads at a time", async (t) => {
  const others = Array.from({ length: 20 }, (_, i) => person(`stranger_${i}`, `Stranger ${i}`));
  let running = 0;
  let most = 0;
  const f = account(t, {
    threads: [thread("friend_0"), thread(GROUP)],
    others,
    overrides: {
      groupMembers: async () => {
        throw new NativeApiError(404, "not_found");
      },
    },
  });
  const read = f.client.contact;
  f.client.contact = async (...args) => {
    most = Math.max(most, ++running);
    await new Promise((done) => setTimeout(done, 1));
    running--;
    return read(...args);
  };
  await f.open();
  await f.hub.select(GROUP);
  const ids = others.map((row) => row.id);
  await f.hub.people.named(ids);
  for (const id of ids) assert.equal(f.hub.people.knownName(id), others.find((row) => row.id === id).displayName);
  assert.equal(most, 4);
});

test("a failed lookup shows the ID and rests instead of repeating", async (t) => {
  let failing = true;
  let calls = 0;
  const f = account(t, { others: [person("stranger", "Stranger")] });
  const read = f.client.contact;
  f.client.contact = async (accountId, id) => {
    if (id !== "stranger") return read(accountId, id);
    calls++;
    if (failing) throw new NativeApiError(503, "busy");
    return read(accountId, id);
  };
  await f.open();
  await f.hub.people.named(["stranger"]);
  for (let i = 0; i < 20; i++) assert.equal(f.hub.people.name("stranger"), undefined);
  await settle();
  assert.equal(calls, 1);

  failing = false;
  f.hub.people.expire();
  await f.hub.people.named(["stranger"]);
  assert.equal(f.hub.people.name("stranger"), "Stranger", "a refresh asks again");
});

test("a name the chat list already has is used without a read", async (t) => {
  const f = account(t);
  await f.open();
  assert.equal(f.hub.people.name("stranger", "From the chat"), "From the chat");
  await settle();
  assert.deepEqual(f.reads.contacts, []);
});

test("a contact that is opened joins the contacts without reading the friends again", async (t) => {
  const f = account(t, { others: [person("stranger", "Stranger")] });
  await f.open();
  assert.equal(f.hub.people.settled("stranger"), false);
  f.hub.people.open("stranger");
  f.hub.people.open("stranger");
  await until(() => f.hub.people.settled("stranger"), "the contact");
  assert.equal(f.hub.snapshot().contacts.at(-1).displayName, "Stranger");
  assert.deepEqual(f.reads, { friendPages: 0, members: 0, contacts: ["stranger"] });

  await f.hub.refresh();
  assert.ok(f.names().includes("Stranger"), "a friend-list reload keeps the people that were opened");
});

test("a changed friend is read alone; a renamed, added or removed one reloads the friends once", async (t) => {
  const f = account(t, { friends: 3 });
  await f.open();
  f.saved.set("friend_1", { ...f.saved.get("friend_1"), description: "Met in May" });
  await f.changed("friend_1");
  assert.equal(f.hub.snapshot().contacts.find((row) => row.id === "friend_1").description, "Met in May");
  assert.deepEqual(f.reads, { friendPages: 0, members: 0, contacts: ["friend_1"] });

  for (const change of [
    () => f.saved.set("friend_1", person("friend_1", "Renamed", "friend")),
    () => f.saved.set("friend_9", person("friend_9", "New friend", "friend")),
    () => f.saved.delete("friend_2"),
  ]) {
    f.reads.friendPages = 0;
    const before = new Set(f.saved.keys());
    change();
    const id = [...f.saved.keys()].find((key) => !before.has(key)) ?? (f.saved.has("friend_2") ? "friend_1" : "friend_2");
    await f.changed(id);
    assert.equal(f.reads.friendPages, 1);
  }
  assert.deepEqual(f.names().slice(0, 3), ["Friend 0", "Renamed", "New friend"]);
});

test("a changed stranger is read once and never reloads the friends", async (t) => {
  const f = account(t, { others: [person("stranger", "Stranger")] });
  await f.open();
  await f.hub.people.named(["stranger"]);
  f.saved.set("stranger", person("stranger", "New name"));
  await f.changed("stranger");
  assert.equal(f.hub.people.name("stranger"), "New name");
  assert.deepEqual(f.reads, { friendPages: 0, members: 0, contacts: ["stranger", "stranger"] });
});

test("contact events for hundreds of people cause one friend-list read and no contact reads", async (t) => {
  const f = account(t, { friends: 3 });
  await f.open();
  await Promise.all(Array.from({ length: 300 }, (_, i) => f.changed(`stranger_${i}`)));
  assert.deepEqual(f.reads, { friendPages: 1, members: 0, contacts: [] });
});

test("a person not found yet is looked up again once the group's members are saved", async (t) => {
  const members = [];
  const f = account(t, { threads: [thread("friend_0"), thread(GROUP)], members });
  await f.open();
  await f.hub.select(GROUP);
  const { people } = f.hub;
  for (const event of [
    { kind: "group.updated", data: { groupId: GROUP, membersRefreshed: true } },
    { kind: "metadata.changed", data: { kind: "members" } },
  ]) {
    const id = `joined_${event.kind}`;
    people.name(id);
    await until(() => people.settled(id), "nobody found");
    assert.equal(people.name(id), undefined);
    members.push(member(id, { nickname: "Just joined" }));
    await f.hub.consume({ cursor: "21", ...event }, ACCOUNT);
    await until(() => people.name(id) === "Just joined", `the name after ${event.kind}`);
  }

  const before = f.reads.members;
  people.name("joined_elsewhere");
  await until(() => people.settled("joined_elsewhere"), "nobody found");
  const reads = f.reads.contacts.length;
  await f.hub.consume({ cursor: "22", kind: "group.updated", data: { groupId: "other@chatroom" } }, ACCOUNT);
  people.name("joined_elsewhere");
  await settle();
  assert.equal(f.reads.contacts.length, reads, "another group's members say nothing about this one");
  assert.equal(f.reads.members, before);
});

test("an answer that was on its way when a person changed does not replace the newer one", async (t) => {
  const f = account(t, { others: [person("stranger", "Old")] });
  await f.open();
  const { people } = f.hub;
  const read = f.client.contact;
  const first = tooLate();
  let calls = 0;
  f.client.contact = async (accountId, id) => {
    const answer = await read(accountId, id);
    if (++calls === 1) await first.gate;
    return answer;
  };
  people.open("stranger");
  await until(() => calls === 1, "the first read");
  f.saved.set("stranger", person("stranger", "New"));
  await f.changed("stranger");
  assert.equal(people.knownName("stranger"), "New");
  first.release();
  await until(() => people.settled("stranger"), "the first read to end");
  assert.equal(people.knownName("stranger"), "New");
  assert.equal(calls, 2);
});

test("a person who was missing when everyone may have changed is asked for again", async (t) => {
  const f = account(t);
  await f.open();
  const { people } = f.hub;
  const first = tooLate();
  let calls = 0;
  const read = f.client.contact;
  f.client.contact = async (accountId, id) => {
    if (id !== "late" || ++calls > 1) return read(accountId, id);
    await first.gate;
    throw new NativeApiError(404, "not_found");
  };
  people.name("late");
  await until(() => calls === 1, "the first read");
  f.saved.set("late", person("late", "Late"));
  people.expire();
  first.release();
  await until(() => people.name("late") === "Late", "the second read");
  assert.equal(calls, 2);
});

test("after a first load that failed, any changed contact loads the friends and capabilities", async (t) => {
  const f = account(t, { others: [person("stranger", "Stranger")], cache: lastSession([person("friend_0", "Friend 0", "friend")]) });
  const { capabilities } = f.client;
  let failing = true;
  f.client.capabilities = async () => {
    if (failing) throw new NativeApiError(503, "profile_busy");
    return { ...(await capabilities()), sticker: true };
  };
  await f.hub.activate(ACCOUNT);
  await settle();
  assert.deepEqual(f.hub.snapshot().capabilities, {});
  failing = false;
  await f.changed("stranger");
  assert.equal(f.hub.snapshot().capabilities.sticker, true);
});

test("a removed friend keeps a contact while their chat is open", async (t) => {
  const f = account(t, { friends: 2 });
  await f.open();
  assert.equal(f.hub.snapshot().selected, "friend_0");
  f.saved.set("friend_0", person("friend_0", "Friend 0"));
  await f.changed("friend_0");
  await until(() => f.hub.snapshot().contacts.some((row) => row.id === "friend_0" && row.relation === "non_contact"), "the open chat's contact");
});

test("a failed read of a changed stranger does not read the friends again", async (t) => {
  const f = account(t, { others: [person("stranger", "Stranger")] });
  await f.open();
  await f.hub.people.named(["stranger"]);
  const read = f.client.contact;
  f.client.contact = async () => {
    throw new NativeApiError(503, "busy");
  };
  await f.changed("stranger");
  assert.equal(f.reads.friendPages, 0);
  assert.equal(f.hub.people.name("stranger"), "Stranger", "the name read before stays");
  f.client.contact = read;
});

test("a person found to have become a friend is listed with the friends", async (t) => {
  const f = account(t);
  await f.open();
  f.saved.set("friend_9", person("friend_9", "New friend", "friend"));
  await f.hub.people.named(["friend_9"]);
  await until(() => f.names().includes("New friend"), "the friend list");
  assert.equal(f.reads.friendPages, 1);
  await settle();
  assert.equal(f.reads.friendPages, 1);
});

test("bursts of contact events in a row wait between friend-list reads", async (t) => {
  let now = 1_000_000;
  const f = account(t, { friends: 3, now: () => now });
  await f.open();
  const burst = () => Promise.all(Array.from({ length: 20 }, (_, i) => f.changed(`stranger_${i}`)));
  await burst();
  assert.equal(f.reads.friendPages, 1);
  const second = burst();
  await settle();
  assert.equal(f.reads.friendPages, 1, "the second burst waits");
  await second;
  assert.equal(f.reads.friendPages, 2);
  now += 10_000;
  await burst();
  assert.equal(f.reads.friendPages, 3);
});

test("switching accounts drops lookups that are on their way", async (t) => {
  const f = account(t, { others: [person("stranger", "Stranger")] });
  await f.open();
  f.client.accounts = async () => ({
    items: [
      { id: ACCOUNT, authenticated: true, ownUsername: SELF },
      { id: "b", authenticated: true, ownUsername: "wxid_other" },
    ],
  });
  await f.hub.accounts();
  const { gate, release } = tooLate();
  const read = f.client.contact;
  let signal;
  f.client.contact = async (accountId, id, abort) => {
    if (id === "stranger") {
      signal = abort;
      await gate;
    }
    return read(accountId, id);
  };
  const named = f.hub.people.named(["stranger"]);
  await until(() => signal, "the lookup");
  await f.hub.activate("b");
  await named;
  assert.equal(signal.aborted, true);
  release();
  await settle();
  assert.equal(f.hub.people.knownName("stranger"), undefined);
  assert.ok(!f.names().includes("Stranger"));
});

test("a member renamed before anyone asked for them shows the new name", async (t) => {
  const old = ["one", "two"].map((id) => member(id, { nickname: `Old ${id}` }));
  const f = account(t, { threads: [thread("friend_0"), thread(GROUP)], members: old, others: [person("one", "Old one"), person("two", "Old two")] });
  await f.open();
  await f.hub.select(GROUP);
  const { people } = f.hub;
  await people.named(["one"]);
  f.reads.contacts = [];
  // The hub announces a renamed member as a contact, not as a change of the group.
  f.saved.set("two", person("two", "New two"));
  await f.changed("two");
  await people.named(["two"]);
  assert.equal(people.name("two"), "New two");
  assert.equal(people.name("one"), "Old one");
  assert.ok(!f.reads.contacts.includes("one"), "only the renamed member is read");
});

test("a stranger who became a friend and was then removed is read again", async (t) => {
  const f = account(t, { others: [person("mei", "As a stranger")] });
  await f.open();
  const { people } = f.hub;
  people.open("mei");
  await until(() => people.settled("mei"), "the stranger");
  f.saved.set("mei", person("mei", "As a friend", "friend"));
  await f.changed("mei");
  assert.equal(people.knownName("mei"), "As a friend");
  f.saved.set("mei", person("mei", "After removal"));
  await f.changed("mei");
  assert.equal(people.settled("mei"), false, "what was read before does not answer");
  people.open("mei");
  await until(() => people.settled("mei"), "the removed friend");
  assert.equal(people.knownName("mei"), "After removal");
  assert.equal(f.hub.snapshot().contacts.find((row) => row.id === "mei").relation, "non_contact");
});

test("a removed friend is read again when only the friend list tells of it", async (t) => {
  const f = account(t, { others: [person("mei", "As a stranger")] });
  await f.open();
  const { people } = f.hub;
  people.open("mei");
  await until(() => people.settled("mei"), "the stranger");
  f.saved.set("mei", person("mei", "As a friend", "friend"));
  await f.hub.refreshConversations(ACCOUNT, true);
  f.saved.set("mei", person("mei", "After removal"));
  await f.hub.refreshConversations(ACCOUNT, true);
  assert.equal(people.settled("mei"), false);
  people.open("mei");
  await until(() => people.knownName("mei") === "After removal", "the removed friend");
});

test("a person found nowhere in one group is named by the next group that lists them", async (t) => {
  const f = account(t, { threads: [thread("friend_0"), thread(GROUP), thread("other@chatroom")] });
  const lists = { [GROUP]: [], "other@chatroom": [] };
  f.client.groupMembers = async (_account, group) => {
    f.reads.members++;
    return page(lists[group]);
  };
  await f.open();
  const { people } = f.hub;
  const show = async (group) => {
    await f.hub.select(group);
    f.reads.members = 0;
    people.name("guest");
    await until(() => people.settled("guest") || people.knownName("guest"), "the lookup");
  };
  await show("other@chatroom");
  await show(GROUP);
  for (let i = 0; i < 20; i++) assert.equal(people.name("guest"), undefined);
  await settle();
  assert.equal(f.reads.members, 1, "each group's list is searched once");

  // The other group's members are saved while it is closed.
  lists["other@chatroom"].push(member("guest", { nickname: "Guest" }));
  await f.hub.consume({ cursor: "21", kind: "group.updated", data: { groupId: "other@chatroom", membersRefreshed: true } }, ACCOUNT);
  await show("other@chatroom");
  await until(() => people.name("guest") === "Guest", "the name");
});

test("opening a member the hub has no contact for keeps their name from the group", async (t) => {
  const f = account(t, { threads: [thread("friend_0"), thread(GROUP)], members: [member("guest", { nickname: "Guest" })] });
  await f.open();
  await f.hub.select(GROUP);
  const { people } = f.hub;
  await people.named(["guest"]);
  people.open("guest");
  await until(() => people.settled("guest"), "the missing contact");
  assert.equal(people.name("guest"), "Guest");
});

test("a sync burst for one person refreshes the chat list once and reads that person once", async (t) => {
  const f = account(t);
  await f.open();
  let lists = 0;
  let details = 0;
  f.client.threads = async () => {
    lists++;
    return page([thread("friend_0", { muted: true })]);
  };
  f.client.thread = async () => {
    details++;
    return thread("friend_0", { muted: true });
  };
  for (let i = 0; i < 50; i++)
    await f.hub.consume({ cursor: "21", kind: "contact.updated", data: { origin: "contact_sync", source: "remote_sync", contactId: "friend_0" } }, ACCOUNT);
  await until(() => f.hub.snapshot().threads[0].muted === true && f.reads.contacts.length > 0, "the chat's new preference");
  await settle();
  assert.deepEqual({ lists, details }, { lists: 1, details: 0 });
  assert.deepEqual(f.reads, { friendPages: 0, members: 0, contacts: ["friend_0"] });
});

test("the people of the last session show at once and are replaced by what the hub has", async (t) => {
  const { gate, release } = tooLate();
  const cache = lastSession([person("friend_0", "Old name", "friend"), person("gone", "Gone", "friend"), person("stranger", "Stranger")]);
  const f = account(t, { cache });
  const list = f.client.contacts;
  f.client.contacts = async (...args) => {
    await gate;
    return list(...args);
  };
  await f.hub.activate(ACCOUNT);
  assert.deepEqual(f.names(), ["Old name", "Gone", "Stranger"]);
  assert.equal(f.hub.people.name("stranger"), "Stranger");
  release();
  await until(() => f.names()[0] === "Friend 0", "the hub's friends");
  assert.ok(!f.names().includes("Gone"));
});

test("a friend list that can't be read shows an error only when no friends are saved", async (t) => {
  const failing = {
    contacts: async () => {
      throw new NativeApiError(503, "profile_unavailable");
    },
  };
  const empty = account(t, { overrides: failing });
  await empty.hub.activate(ACCOUNT);
  await until(() => Boolean(empty.hub.snapshot().error), "the error");
  await empty.hub.people.named(["friend_0"]);
  assert.equal(empty.hub.people.name("friend_0"), "Friend 0", "people are still looked up by ID");

  const cache = lastSession([person("friend_0", "Friend 0", "friend")]);
  const restored = account(t, { overrides: failing, cache });
  await restored.hub.activate(ACCOUNT);
  await settle();
  assert.equal(restored.hub.snapshot().error, null);
  assert.deepEqual(restored.names().slice(0, 1), ["Friend 0"]);
});
