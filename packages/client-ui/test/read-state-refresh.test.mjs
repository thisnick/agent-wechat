import test from "node:test";
import assert from "node:assert/strict";
import { NativeApiError } from "@agent-wechat/shared";
import { HubSession } from "../src/session.ts";
import { threadBadgeCount } from "../src/thread-preview.ts";
import { ThreadUnread } from "../src/thread-unread.ts";

const deferred = () => {
  let resolve;
  let reject;
  const promise = new Promise((done, fail) => {
    resolve = done;
    reject = fail;
  });
  return { promise, resolve, reject };
};

const page = (items, nextCursor = null, cursor = "20") => ({
  items,
  nextCursor,
  asOfEventCursor: cursor,
  sourceGeneration: "1",
  coverage: {},
});

const makeThread = (id, overrides = {}) => ({
  id,
  accountId: "a",
  peerId: id,
  kind: "direct",
  displayName: id,
  unreadCount: 0,
  markedUnread: false,
  badgeCount: 0,
  pinned: false,
  muted: false,
  readStateVersion: "1",
  lastMessage: null,
  history: {},
  ...overrides,
});

async function until(predicate, label = "condition") {
  for (let i = 0; i < 300; i++) {
    if (predicate()) return;
    await new Promise((done) => setTimeout(done, 5));
  }
  assert.ok(predicate(), `Timed out waiting for ${label}`);
}

function buildContactCatalog(totalContacts, pageSize = 200, suffix = "v1") {
  const totalPages = Math.ceil(totalContacts / pageSize);
  return {
    totalPages,
    readPage(cursor) {
      const index = cursor ? Number(cursor) : 0;
      const start = index * pageSize;
      const end = Math.min(totalContacts, start + pageSize);
      const items = [];
      for (let i = start; i < end; i++) {
        items.push({
          id: `wxid_c_${i}`,
          accountId: "a",
          displayName: `Contact ${i} ${suffix}`,
          relation: "friend",
        });
      }
      const nextCursor = index + 1 < totalPages ? String(index + 1) : null;
      return page(items, nextCursor);
    },
  };
}

function setupLargeAccount(t, { threads, totalContacts = 8600, overrides = {} }) {
  const state = {
    threads: threads.map((item) => ({ ...item })),
    catalogVersion: "v1",
    catalog: buildContactCatalog(totalContacts, 200, "v1"),
  };
  const counts = {
    threads: 0,
    thread: 0,
    contacts: 0,
    contact: 0,
    markRead: 0,
    markUnread: 0,
  };
  const order = [];
  const contactSignals = [];
  let contactGate = null;

  const client = {
    accounts: async () => ({
      items: [
        { id: "a", authenticated: true, ownUsername: "wxid_self" },
        { id: "b", authenticated: true, ownUsername: "wxid_other" },
      ],
    }),
    capabilities: async () => ({ mediaKinds: [], threadPinningTargets: ["direct", "group"] }),
    threads: async (account, options) => {
      counts.threads++;
      order.push(`threads:${account}:${options?.cursor ?? "p0"}`);
      if (overrides.threads) return overrides.threads(account, options, state);
      if (account !== "a") return page([makeThread(`peer_${account}`, { accountId: account })]);
      return page(state.threads.map((item) => ({ ...item })));
    },
    thread: async (account, id, signal) => {
      counts.thread++;
      order.push(`thread:${account}:${id}`);
      if (overrides.thread) return overrides.thread(account, id, signal, state);
      const found = state.threads.find((item) => item.id === id);
      if (!found) throw new NativeApiError(404, "not_found");
      return { ...found };
    },
    contacts: async (account, options, signal) => {
      counts.contacts++;
      const pageIndex = options?.cursor ? Number(options.cursor) : 0;
      order.push(`contacts:${account}:p${pageIndex}`);
      if (signal) contactSignals.push(signal);
      if (overrides.contacts) return overrides.contacts(account, options, signal, state);
      if (account !== "a") return page([]);
      if (contactGate && pageIndex === contactGate.atPage) {
        const gate = contactGate;
        contactGate = null;
        gate.entered.resolve();
        await new Promise((resolve, reject) => {
          const onAbort = () => reject(new DOMException("Aborted", "AbortError"));
          if (signal?.aborted) return onAbort();
          signal?.addEventListener("abort", onAbort, { once: true });
          void gate.release.promise.then(() => {
            signal?.removeEventListener("abort", onAbort);
            resolve();
          });
        });
      }
      return state.catalog.readPage(options?.cursor);
    },
    contact: async (_account, id) => {
      counts.contact++;
      if (!id.startsWith("wxid_c_")) throw new NativeApiError(404, "not_found");
      return { id, accountId: "a", displayName: `Contact ${id.split("_").at(-1)} ${state.catalogVersion}`, relation: "friend" };
    },
    messages: async () => page([]),
    markRead: async (account, id, version) => {
      counts.markRead++;
      order.push(`markRead:${account}:${id}:${version}`);
      if (overrides.markRead) return overrides.markRead(account, id, version, state);
      const found = state.threads.find((item) => item.id === id);
      if (found) {
        Object.assign(found, {
          unreadCount: 0,
          markedUnread: false,
          badgeCount: 0,
          readStateVersion: String(Number(found.readStateVersion) + 1),
        });
      }
      return { projection: { readStateVersion: found?.readStateVersion ?? "2" } };
    },
    markUnread: async (account, id) => {
      counts.markUnread++;
      order.push(`markUnread:${account}:${id}`);
      if (overrides.markUnread) return overrides.markUnread(account, id, state);
      const found = state.threads.find((item) => item.id === id);
      if (found) {
        Object.assign(found, {
          markedUnread: true,
          badgeCount: Math.max(1, (found.unreadCount ?? 0) + 1),
          readStateVersion: String(Number(found.readStateVersion) + 1),
        });
      }
      return {
        threadId: id,
        markedUnread: true,
        readStateVersion: found?.readStateVersion ?? "2",
        remoteSync: "accepted",
        serviceCode: 0,
      };
    },
    watch:
      overrides.watch ??
      async function* (_account, _after, signal, options) {
        options?.onActivity?.();
        await new Promise((done) => (signal.aborted ? done() : signal.addEventListener("abort", done, { once: true })));
      },
  };

  const hub = new HubSession(client);
  t.after(() => hub.close());

  return {
    hub,
    client,
    state,
    counts,
    order,
    contactSignals,
    gateContactPage(atPage) {
      const gate = { atPage, entered: deferred(), release: deferred() };
      contactGate = gate;
      return gate;
    },
    setCatalogVersion(version) {
      state.catalogVersion = version;
      state.catalog = buildContactCatalog(totalContacts, 200, version);
    },
  };
}

test("marking a chat unread finishes from its own request and thread read without waiting on a 43-page contact reload", async (t) => {
  const f = setupLargeAccount(t, {
    threads: [makeThread("peer"), makeThread("other")],
    totalContacts: 8600,
  });
  await f.hub.activate("a");
  await until(() => f.counts.contacts === 43, "initial 43-page contact catalog");
  await until(() => f.hub.snapshot().connected, "SSE connected");

  // Start a contact-sync catalog reload and pause it at contact page 1 (2nd of 43 pages).
  const gate = f.gateContactPage(1);
  f.setCatalogVersion("v2");
  f.state.threads[1].muted = true;
  const reload = f.hub.consume({ kind: "metadata.changed", data: { kind: "contacts" }, cursor: "21" }, "a");
  await gate.entered.promise;

  const controller = new ThreadUnread(f.hub, "a", "peer");
  t.after(() => controller.close());

  const threadsBefore = f.counts.threads;
  const contactsBefore = f.counts.contacts;
  const orderBefore = f.order.length;

  let unreadSettled = false;
  const marking = controller.markUnread().then(() => {
    unreadSettled = true;
  });

  // Marking unread must finish while contact page 1 (of 43) is still blocked.
  await until(() => unreadSettled, "markUnread resolves while contact reload is paused");
  await marking;

  assert.equal(controller.snapshot().busy, false);
  assert.equal(controller.snapshot().unread, true);
  assert.equal(controller.snapshot().error, "");
  assert.equal(threadBadgeCount(f.hub.snapshot().threads.find((item) => item.id === "peer")), 1);
  assert.equal(f.counts.threads, threadsBefore, "markUnread must not trigger a full threads inventory");
  assert.equal(f.counts.contacts, contactsBefore, "markUnread must not wait for or trigger contact pages");
  assert.deepEqual(f.order.slice(orderBefore), ["markUnread:a:peer", "thread:a:peer"]);

  // Let the remaining 42 contact pages finish and confirm both unread mark and contact updates settle.
  gate.release.resolve();
  await reload;
  assert.equal(f.hub.snapshot().contacts.length, 8600);
  assert.equal(f.hub.snapshot().contacts[0].displayName, "Contact 0 v2");
  assert.equal(threadBadgeCount(f.hub.snapshot().threads.find((item) => item.id === "peer")), 1);
  assert.equal(f.hub.snapshot().threads.find((item) => item.id === "other")?.muted, true);
});

test("marking a chat read updates immediately while contact reload and mid-flight contact events run", async (t) => {
  const threadReadGate = deferred();
  const threadReadEntered = deferred();
  let gateSecondRead = false;
  let threadReadsForPeer = 0;

  const f = setupLargeAccount(t, {
    threads: [makeThread("selected"), makeThread("peer", { unreadCount: 2, badgeCount: 2, readStateVersion: "5" }), makeThread("other")],
    totalContacts: 8600,
    overrides: {
      thread: async (_account, id, _signal, state) => {
        if (id === "peer") {
          threadReadsForPeer++;
          if (gateSecondRead && threadReadsForPeer === 2) {
            gateSecondRead = false;
            threadReadEntered.resolve();
            await threadReadGate.promise;
          }
        }
        return { ...state.threads.find((item) => item.id === id) };
      },
    },
  });
  await f.hub.activate("a");
  await until(() => f.counts.contacts === 43, "initial 43-page contact catalog");
  await until(() => f.hub.snapshot().connected, "SSE connected");

  // Start a catalog reload and hold it on contact page 1.
  const catalogGate = f.gateContactPage(1);
  f.setCatalogVersion("v2");
  const reload = f.hub.consume({ kind: "contact.updated", data: { contactId: "wxid_c_1", origin: "contact_sync", source: "remote_sync" }, cursor: "21" }, "a");
  await catalogGate.entered.promise;

  const controller = new ThreadUnread(f.hub, "a", "peer");
  t.after(() => controller.close());
  assert.equal(controller.snapshot().unread, true);

  // Start markRead and pause its post-mark GET /threads/peer so a contact event arrives mid-flight.
  threadReadsForPeer = 0;
  gateSecondRead = true;
  const threadsBefore = f.counts.threads;
  const contactsBefore = f.counts.contacts;
  const markPromise = controller.markRead();
  await threadReadEntered.promise;

  // Simulate another contact-sync event arriving while markRead's thread readback is in flight.
  f.state.threads[2].pinned = true;
  const midReload = f.hub.consume(
    { kind: "contact.updated", data: { contactId: "wxid_c_2", origin: "contact_sync", source: "remote_sync" }, cursor: "22" },
    "a",
  );

  // Release markRead's thread readback while the 43-page contact reload is STILL blocked.
  threadReadGate.resolve();
  await markPromise;

  assert.equal(controller.snapshot().busy, false);
  assert.equal(controller.snapshot().unread, false, "markRead must update thread state immediately, not be dropped by mid-flight contact events");
  assert.equal(threadBadgeCount(f.hub.snapshot().threads.find((item) => item.id === "peer")), 0);
  assert.equal(f.counts.contacts, contactsBefore, "markRead must not wait on contact pages");
  assert.equal(f.counts.markRead, 1);

  // Release the contact catalog reload and wait for all mid-refresh updates to settle.
  catalogGate.release.resolve();
  await Promise.all([reload, midReload]);
  await until(() => f.hub.snapshot().threads.find((item) => item.id === "other")?.pinned === true, "final thread list reflects mid-refresh pin");
  assert.equal(threadBadgeCount(f.hub.snapshot().threads.find((item) => item.id === "peer")), 0, "final thread list must keep peer read");
  assert.ok(f.counts.threads >= threadsBefore);
});

test("read and unread marks during a multi-page threads inventory settle immediately without extra refresh passes", async (t) => {
  const page2Entered = deferred();
  const page2Release = deferred();
  let gateThreadsPage2 = false;
  let threadListPage1Count = 0;

  const f = setupLargeAccount(t, {
    threads: [makeThread("selected"), makeThread("peer", { unreadCount: 3, badgeCount: 3, readStateVersion: "10" }), makeThread("other")],
    totalContacts: 400,
    overrides: {
      threads: async (_account, options, state) => {
        if (!options?.cursor) {
          threadListPage1Count++;
          return page([{ ...state.threads[0] }, { ...state.threads[1] }], "page-2");
        }
        if (gateThreadsPage2) {
          gateThreadsPage2 = false;
          page2Entered.resolve();
          await page2Release.promise;
        }
        return page([{ ...state.threads[2] }], null);
      },
    },
  });
  await f.hub.activate("a");
  await until(() => f.counts.contacts === 2, "initial contacts");
  await until(() => f.hub.snapshot().connected, "SSE connected");

  const controller = new ThreadUnread(f.hub, "a", "peer");
  t.after(() => controller.close());

  // Start a threads refresh and hold its page 2 while page 1 already read stale unreadCount: 3.
  const page1Before = threadListPage1Count;
  gateThreadsPage2 = true;
  const refreshing = f.hub.refreshConversations("a", false);
  await page2Entered.promise;

  // Mark read while threads page 2 is still blocked.
  await controller.markRead();
  assert.equal(controller.snapshot().unread, false);
  assert.equal(threadBadgeCount(f.hub.snapshot().threads.find((item) => item.id === "peer")), 0);

  // Release page 2: the stale inventory must restart once from page 1 (not publish unreadCount: 3 and not loop a 3rd time).
  page2Release.resolve();
  await refreshing;
  assert.equal(threadBadgeCount(f.hub.snapshot().threads.find((item) => item.id === "peer")), 0);
  assert.equal(threadListPage1Count - page1Before, 2, "interrupted threads inventory should restart once, not schedule an extra pass");

  // Repeat for markUnread while another threads page 2 is blocked.
  const unreadPage2Entered = deferred();
  const unreadPage2Release = deferred();
  let gateUnreadPage2 = true;
  f.client.threads = async (_account, options) => {
    f.counts.threads++;
    if (!options?.cursor) {
      threadListPage1Count++;
      return page([{ ...f.state.threads[0] }, { ...f.state.threads[1] }], "page-2");
    }
    if (gateUnreadPage2) {
      gateUnreadPage2 = false;
      unreadPage2Entered.resolve();
      await unreadPage2Release.promise;
    }
    return page([{ ...f.state.threads[2] }], null);
  };

  const page1BeforeUnread = threadListPage1Count;
  const refreshing2 = f.hub.refreshConversations("a", false);
  await unreadPage2Entered.promise;

  await controller.markUnread();
  assert.equal(controller.snapshot().unread, true);
  assert.equal(threadBadgeCount(f.hub.snapshot().threads.find((item) => item.id === "peer")), 1);

  unreadPage2Release.resolve();
  await refreshing2;
  assert.equal(threadBadgeCount(f.hub.snapshot().threads.find((item) => item.id === "peer")), 1);
  assert.equal(threadListPage1Count - page1BeforeUnread, 2, "markUnread during threads refresh should restart once, not loop again");
});

test("repeated metadata.changed (contacts) events coalesce without aborting or starving an in-flight catalog load", async (t) => {
  const f = setupLargeAccount(t, {
    threads: [makeThread("peer")],
    totalContacts: 8600,
  });
  await f.hub.activate("a");
  await until(() => f.counts.contacts === 43, "initial 43-page contact catalog");

  // 1. Burst within the debounce window runs a single 43-page catalog pass.
  const beforeDebounceBurst = f.counts.contacts;
  f.setCatalogVersion("v2");
  const debounced = [];
  for (let i = 0; i < 5; i++) {
    debounced.push(f.hub.consume({ kind: "metadata.changed", data: { kind: "contacts" }, cursor: String(21 + i) }, "a"));
  }
  await Promise.all(debounced);
  assert.equal(f.counts.contacts - beforeDebounceBurst, 43, "burst within debounce window should run one 43-page pass");
  assert.equal(f.hub.snapshot().contacts[0].displayName, "Contact 0 v2");

  // 2. Steady stream of metadata.changed events across pages of an in-flight pass must not abort/starve pass 1,
  //    and must coalesce into one single follow-up pass with at most one contact page in flight at a time.
  const beforeStream = f.counts.contacts;
  let activeContactRequests = 0;
  let maxConcurrentContactRequests = 0;
  let streamEventsSent = 0;
  const triggerPages = new Set([1, 5, 10, 20, 30, 40]);
  const streamPromises = [];
  const baseContacts = f.client.contacts;
  f.client.contacts = async (account, options, signal) => {
    const pageIndex = options?.cursor ? Number(options.cursor) : 0;
    activeContactRequests++;
    maxConcurrentContactRequests = Math.max(maxConcurrentContactRequests, activeContactRequests);
    try {
      if (triggerPages.has(pageIndex)) {
        triggerPages.delete(pageIndex);
        streamEventsSent++;
        f.setCatalogVersion(`v3-stream-${streamEventsSent}`);
        streamPromises.push(f.hub.consume({ kind: "metadata.changed", data: { kind: "contacts" }, cursor: String(30 + streamEventsSent) }, "a"));
      }
      return await baseContacts(account, options, signal);
    } finally {
      activeContactRequests--;
    }
  };

  f.setCatalogVersion("v3-start");
  const firstPass = f.hub.consume({ kind: "metadata.changed", data: { kind: "contacts" }, cursor: "29" }, "a");
  await firstPass;
  const signalAfterFirst = f.contactSignals.at(-1);
  assert.equal(signalAfterFirst?.aborted, false, "steady metadata.changed events must not abort an in-flight pass");
  assert.equal(f.hub.snapshot().contacts.length, 8600, "pass 1 must finish and publish instead of starving");

  await Promise.all(streamPromises);
  assert.equal(streamEventsSent, 6, "all 6 mid-pass metadata.changed events should have fired");
  assert.equal(maxConcurrentContactRequests, 1, "at most one contact inventory may run at a time");
  assert.equal(f.counts.contacts - beforeStream, 86, "pass 1 (43) plus one coalesced follow-up pass (43)");
  assert.equal(f.hub.snapshot().contacts[0].displayName, "Contact 0 v3-stream-6");
});

test("unread-mark thread.updated stays targeted while pin thread.updated reloads thread order without waiting on contacts", async (t) => {
  const f = setupLargeAccount(t, {
    threads: [makeThread("peer"), makeThread("other")],
    totalContacts: 8600,
  });
  await f.hub.activate("a");
  await until(() => f.counts.contacts === 43, "initial 43-page contact catalog");

  const gate = f.gateContactPage(1);
  const reload = f.hub.consume({ kind: "metadata.changed", data: { kind: "contacts" }, cursor: "21" }, "a");
  await gate.entered.promise;

  const threadsBefore = f.counts.threads;
  const contactsBefore = f.counts.contacts;

  // Remote or native unread mark event updates only that thread, without listing threads or waiting on contacts.
  f.state.threads[0].markedUnread = true;
  f.state.threads[0].badgeCount = 1;
  await f.hub.consume({ kind: "thread.updated", data: { threadId: "peer", origin: "native_mutation", markedUnread: true }, cursor: "22" }, "a");

  assert.equal(threadBadgeCount(f.hub.snapshot().threads.find((item) => item.id === "peer")), 1);
  assert.equal(f.counts.threads, threadsBefore, "pure markedUnread thread.updated must stay targeted");
  assert.equal(f.counts.contacts, contactsBefore, "pure markedUnread thread.updated must not wait on contacts");

  // Pin thread.updated reloads server thread order without waiting on the in-flight 43-page contact reload.
  f.state.threads = [{ ...f.state.threads[1], pinned: true }, f.state.threads[0]];
  await f.hub.consume({ kind: "thread.updated", data: { threadId: "other", pinned: true, source: "remote_sync" }, cursor: "23" }, "a");

  assert.deepEqual(
    f.hub.snapshot().threads.map((item) => item.id),
    ["other", "peer"],
  );
  assert.equal(f.counts.threads, threadsBefore + 1);
  assert.equal(f.counts.contacts, contactsBefore, "thread-order refresh must not wait on contacts");

  gate.release.resolve();
  await reload;
});

test("failed read and unread marks during a catalog reload report errors immediately and keep thread state unchanged", async (t) => {
  const f = setupLargeAccount(t, {
    threads: [makeThread("read_chat"), makeThread("unread_chat", { unreadCount: 2, badgeCount: 2, readStateVersion: "4" })],
    totalContacts: 8600,
    overrides: {
      markUnread: async () => {
        throw new NativeApiError(503, "temporarily_unavailable");
      },
      markRead: async () => {
        throw new NativeApiError(503, "temporarily_unavailable");
      },
    },
  });
  await f.hub.activate("a");
  await until(() => f.counts.contacts === 43, "initial 43-page contact catalog");
  await until(() => f.hub.snapshot().connected, "SSE connected");

  const gate = f.gateContactPage(1);
  const reload = f.hub.consume({ kind: "metadata.changed", data: { kind: "contacts" }, cursor: "21" }, "a");
  await gate.entered.promise;

  const unreadCtrl = new ThreadUnread(f.hub, "a", "read_chat");
  const readCtrl = new ThreadUnread(f.hub, "a", "unread_chat");
  t.after(() => {
    unreadCtrl.close();
    readCtrl.close();
  });

  await unreadCtrl.markUnread();
  assert.equal(unreadCtrl.snapshot().busy, false);
  assert.equal(unreadCtrl.snapshot().unread, false);
  assert.equal(unreadCtrl.snapshot().canRetry, true);
  assert.match(unreadCtrl.snapshot().error, /temporarily_unavailable/i);
  assert.equal(threadBadgeCount(f.hub.snapshot().threads.find((item) => item.id === "read_chat")), 0);

  await readCtrl.markRead();
  assert.equal(readCtrl.snapshot().busy, false);
  assert.equal(readCtrl.snapshot().unread, true);
  assert.equal(readCtrl.snapshot().canRetry, true);
  assert.match(readCtrl.snapshot().error, /temporarily_unavailable/i);
  assert.equal(threadBadgeCount(f.hub.snapshot().threads.find((item) => item.id === "unread_chat")), 2);

  gate.release.resolve();
  await reload;
});

test("switching accounts aborts an in-flight contact reload and fences late mark responses", async (t) => {
  const unreadPending = deferred();
  const unreadStarted = deferred();

  const f = setupLargeAccount(t, {
    threads: [makeThread("peer")],
    totalContacts: 8600,
    overrides: {
      markUnread: async (_account, id, state) => {
        unreadStarted.resolve();
        await unreadPending.promise;
        Object.assign(state.threads[0], { markedUnread: true, badgeCount: 1, readStateVersion: "2" });
        return { threadId: id, markedUnread: true, readStateVersion: "2", remoteSync: "accepted", serviceCode: 0 };
      },
    },
  });
  await f.hub.activate("a");
  await until(() => f.counts.contacts === 43, "initial 43-page contact catalog");
  await until(() => f.hub.snapshot().connected, "SSE connected");

  const gate = f.gateContactPage(1);
  const reload = f.hub.consume({ kind: "metadata.changed", data: { kind: "contacts" }, cursor: "21" }, "a");
  await gate.entered.promise;
  const catalogSignal = f.contactSignals.at(-1);

  const controller = new ThreadUnread(f.hub, "a", "peer");
  t.after(() => controller.close());
  const marking = controller.markUnread();
  await unreadStarted.promise;

  // Switch to account b while account a has both a catalog reload and markUnread in flight.
  const contactsBeforeSwitch = f.counts.contacts;
  await f.hub.activate("b");
  assert.equal(catalogSignal?.aborted, true, "switching accounts must abort the previous account's catalog reload");

  // Resolve the old account's late responses.
  gate.release.resolve();
  unreadPending.resolve();
  await Promise.all([reload, marking]);

  assert.equal(f.hub.snapshot().account, "b");
  assert.deepEqual(
    f.hub.snapshot().threads.map((item) => item.id),
    ["peer_b"],
  );
  // Only account b's single empty contact page should have run after switching; none of account a's remaining 41 pages.
  assert.equal(f.counts.contacts - contactsBeforeSwitch, 1);
});

test("live SSE watch processes thread.read-state without stalling behind an in-flight contact catalog reload", async (t) => {
  const pushContact = deferred();
  const pushReadState = deferred();
  const f = setupLargeAccount(t, {
    threads: [makeThread("selected"), makeThread("peer", { unreadCount: 2, badgeCount: 2, readStateVersion: "1" })],
    totalContacts: 8600,
    overrides: {
      watch: async function* (_account, _after, signal, options) {
        options?.onActivity?.();
        await pushContact.promise;
        yield { cursor: "21", kind: "contact.updated", data: { contactId: "wxid_c_0", action: "update_remark" } };
        await pushReadState.promise;
        yield { cursor: "22", kind: "thread.read-state", data: { threadId: "peer" } };
        await new Promise((done) => (signal.aborted ? done() : signal.addEventListener("abort", done, { once: true })));
      },
    },
  });
  await f.hub.activate("a");
  await until(() => f.counts.contacts === 43, "initial 43-page contact catalog");
  await until(() => f.hub.snapshot().connected, "SSE connected");
  assert.equal(threadBadgeCount(f.hub.snapshot().threads.find((item) => item.id === "peer")), 2);

  // A renamed friend moves in the list, so the event reads the friend list again.
  const gate = f.gateContactPage(1);
  f.setCatalogVersion("v2");
  pushContact.resolve();
  await gate.entered.promise;

  // Now peer is marked read on another device while the 43-page contact catalog is still paused at page 1.
  f.state.threads[1].unreadCount = 0;
  f.state.threads[1].badgeCount = 0;
  f.state.threads[1].readStateVersion = "2";
  pushReadState.resolve();

  // thread.read-state (cursor 22) must be processed even though contact.updated (cursor 21) is still blocked on page 1 of 43.
  await until(() => threadBadgeCount(f.hub.snapshot().threads.find((item) => item.id === "peer")) === 0, "thread.read-state processed while contacts blocked");

  gate.release.resolve();
});

test("opening an unread chat and interacting with a marked-unread chat clear unread state during a 43-page contact reload", async (t) => {
  const f = setupLargeAccount(t, {
    threads: [
      makeThread("selected", { markedUnread: true, badgeCount: 1, readStateVersion: "2" }),
      makeThread("peer", { unreadCount: 3, badgeCount: 3, readStateVersion: "5" }),
    ],
    totalContacts: 8600,
  });
  await f.hub.activate("a");
  await until(() => f.counts.contacts === 43, "initial 43-page contact catalog");
  await until(() => f.hub.snapshot().connected, "SSE connected");
  assert.equal(threadBadgeCount(f.hub.snapshot().threads.find((item) => item.id === "selected")), 1);
  assert.equal(threadBadgeCount(f.hub.snapshot().threads.find((item) => item.id === "peer")), 3);

  const gate = f.gateContactPage(1);
  const reload = f.hub.consume({ kind: "metadata.changed", data: { kind: "contacts" }, cursor: "21" }, "a");
  await gate.entered.promise;

  const contactsBefore = f.counts.contacts;
  const threadsBefore = f.counts.threads;

  // Interacting with the open marked-unread chat clears it while contact reload is paused.
  await f.hub.readOnInteraction("a", "selected");
  assert.equal(threadBadgeCount(f.hub.snapshot().threads.find((item) => item.id === "selected")), 0);

  // Opening another unread chat clears its unread badge while contact reload is still paused.
  await f.hub.select("peer");
  assert.equal(threadBadgeCount(f.hub.snapshot().threads.find((item) => item.id === "peer")), 0);
  assert.equal(f.counts.contacts, contactsBefore, "select and readOnInteraction must not wait on contact pages");
  assert.equal(f.counts.threads, threadsBefore, "select and readOnInteraction must not reload the full threads list");

  gate.release.resolve();
  await reload;
});

test("superseded refresh preserves page-1 event cursor so reconcile never triggers spurious recovery", async (t) => {
  const page1Entered = deferred();
  const page1Release = deferred();
  let gatePage1 = false;
  let messagesReads = 0;

  const f = setupLargeAccount(t, {
    threads: [makeThread("selected")],
    totalContacts: 200,
    overrides: {
      threads: async (_account, _options, state) => {
        if (gatePage1) {
          gatePage1 = false;
          page1Entered.resolve();
          await page1Release.promise;
        }
        return page(
          state.threads.map((item) => ({ ...item })),
          null,
          "20",
        );
      },
    },
  });
  f.client.messages = async () => {
    messagesReads++;
    return page([]);
  };
  await f.hub.activate("a");
  await until(() => f.counts.contacts === 1, "initial catalog");
  const messagesBefore = messagesReads;

  // Simulate disconnected state so reconcile() calls refresh(account, generation, false).
  gatePage1 = true;
  const boundaryPromise = f.hub.refresh("a", undefined, false);
  await page1Entered.promise;

  // Supersede refresh() while page 1 is in flight via refreshConversations().
  const scheduled = f.hub.refreshConversations("a", false);
  page1Release.resolve();
  const boundary = await boundaryPromise;
  await scheduled;

  assert.equal(boundary, "20", "superseded refresh must still return page 1 asOfEventCursor, not '0'");
  assert.equal(messagesReads, messagesBefore, "no spurious recovery should reload history");
});

test("projection.blocked (contact) does not abort initial catalog load, while metadata.changed reloads even when single-contact reads are 403", async (t) => {
  const f = setupLargeAccount(t, {
    threads: [makeThread("peer")],
    totalContacts: 400,
  });
  f.client.contact = async () => {
    throw new NativeApiError(403, "forbidden");
  };
  // Pause initial activate() catalog load at page 1.
  const initGate = f.gateContactPage(1);
  await f.hub.activate("a");
  await initGate.entered.promise;

  // projection.blocked diagnostic must not abort or drop the initial contacts/capabilities load.
  await f.hub.consume({ kind: "projection.blocked", data: { stream: "contact" }, cursor: "21" }, "a");
  initGate.release.resolve();
  await until(() => f.hub.snapshot().contacts.length === 400, "initial catalog completes after projection.blocked");
  assert.ok(Array.isArray(f.hub.snapshot().capabilities.threadPinningTargets));

  // Deny contactQueries with a 403 single-contact read; metadata.changed still reloads contacts without aborting pass 1.
  await assert.rejects(() => f.hub.contactQueries.read("a", "wxid_c_0", new AbortController().signal));
  assert.equal(f.hub.contactQueries.denied("a"), true);

  const gate = f.gateContactPage(1);
  f.setCatalogVersion("v2");
  const first = f.hub.consume({ kind: "metadata.changed", data: { kind: "contacts" }, cursor: "22" }, "a");
  await gate.entered.promise;
  const signal = f.contactSignals.at(-1);

  f.setCatalogVersion("v3");
  const second = f.hub.consume({ kind: "metadata.changed", data: { kind: "contacts" }, cursor: "23" }, "a");
  assert.equal(signal?.aborted, false, "metadata.changed queues a coalesced follow-up pass instead of aborting pass 1");
  gate.release.resolve();
  await Promise.all([first, second]);
  assert.equal(f.hub.snapshot().contacts[0].displayName, "Contact 0 v3");
});

test("explicit refresh() during an in-flight catalog load aborts stale pages and publishes fresh contacts", async (t) => {
  const f = setupLargeAccount(t, {
    threads: [makeThread("peer")],
    totalContacts: 8600,
  });
  await f.hub.activate("a");
  await until(() => f.counts.contacts === 43, "initial catalog");

  const gate = f.gateContactPage(1);
  f.setCatalogVersion("v2");
  const inFlight = f.hub.consume({ kind: "contact.updated", data: { contactId: "wxid_c_0", origin: "live", source: "remote_sync" }, cursor: "21" }, "a");
  await gate.entered.promise;
  const staleSignal = f.contactSignals.at(-1);
  const contactsAtAbort = f.counts.contacts;

  // Explicit refresh() (as called by recover() or after mutations) must abort stale v2 and load v3.
  f.setCatalogVersion("v3");
  const explicit = f.hub.refresh();
  await until(() => staleSignal?.aborted === true, "explicit refresh aborts stale in-flight catalog");
  assert.equal(staleSignal?.aborted, true, "explicit refresh must abort stale in-flight catalog");
  gate.release.resolve();
  await Promise.all([inFlight, explicit]);

  assert.equal(f.counts.contacts - contactsAtAbort, 43, "only the fresh 43-page v3 pass should run after abort");
  assert.equal(f.hub.snapshot().contacts[0].displayName, "Contact 0 v3");
});

test("catalog load aborts remaining contact pages when capabilities fails", async (t) => {
  let failCapabilities = false;
  const f = setupLargeAccount(t, {
    threads: [makeThread("peer")],
    totalContacts: 8600,
  });
  const baseCapabilities = f.client.capabilities;
  f.client.capabilities = async (account) => {
    if (failCapabilities) throw new NativeApiError(500, "internal");
    return baseCapabilities(account);
  };
  await f.hub.activate("a");
  await until(() => f.counts.contacts === 43, "initial catalog");

  const gate = f.gateContactPage(1);
  failCapabilities = true;
  const before = f.counts.contacts;
  const failing = f.hub.refresh();
  await assert.rejects(failing, /internal/);

  const signal = f.contactSignals.at(-1);
  assert.equal(signal?.aborted, true, "failing capabilities must abort remaining contact pages");
  gate.release.resolve();
  await new Promise((done) => setTimeout(done, 20));
  assert.ok(f.counts.contacts - before <= 2, "must not keep fetching remaining 41 contact pages after failure");
});

test("markUnread surfaces a retryable error when the follow-up thread readback fails", async (t) => {
  let failThreadRead = false;
  const f = setupLargeAccount(t, {
    threads: [makeThread("selected"), makeThread("peer")],
    totalContacts: 200,
    overrides: {
      thread: async (_account, id, _signal, state) => {
        if (failThreadRead && id === "peer") throw new NativeApiError(503, "temporarily_unavailable");
        return { ...state.threads.find((item) => item.id === id) };
      },
    },
  });
  await f.hub.activate("a");
  await until(() => f.counts.contacts === 1, "initial catalog");
  await until(() => f.hub.snapshot().connected, "SSE connected");

  const controller = new ThreadUnread(f.hub, "a", "peer");
  t.after(() => controller.close());

  failThreadRead = true;
  await controller.markUnread();
  assert.equal(controller.snapshot().busy, false);
  assert.equal(controller.snapshot().canRetry, true);
  assert.match(controller.snapshot().error, /temporarily_unavailable/i);

  failThreadRead = false;
  await controller.retry();
  assert.equal(controller.snapshot().unread, true);
  assert.equal(controller.snapshot().error, "");
});

test("explicit refresh() settles after its own single catalog pass while contact events keep arriving", async (t) => {
  const f = setupLargeAccount(t, {
    threads: [makeThread("peer")],
    totalContacts: 8600,
  });
  await f.hub.activate("a");
  await until(() => f.counts.contacts === 43, "initial 43-page contact catalog");

  const contactsBefore = f.counts.contacts;
  const pass1Gate = f.gateContactPage(1);
  f.setCatalogVersion("v2");
  let refreshSettled = false;
  const refreshing = f.hub.refresh().then(() => {
    refreshSettled = true;
  });
  await pass1Gate.entered.promise;

  // Both contact.updated and metadata.changed arrive while refresh()'s pass is in flight.
  f.setCatalogVersion("v3");
  const contactEvent = f.hub.consume({ kind: "contact.updated", data: { contactId: "wxid_c_1", origin: "live", source: "remote_sync" }, cursor: "21" }, "a");
  const metadataEvent = f.hub.consume({ kind: "metadata.changed", data: { kind: "contacts" }, cursor: "22" }, "a");

  // Gate the follow-up pass (pass 2) at page 0 so it cannot finish until we release it.
  const pass2Gate = f.gateContactPage(0);
  pass1Gate.release.resolve();

  // refresh() must resolve as soon as pass 1 completes, while pass 2 is still gated.
  await until(() => refreshSettled, "refresh() settles after pass 1 without waiting for queued pass 2");
  await refreshing;
  await pass2Gate.entered.promise;
  assert.equal(f.counts.contacts - contactsBefore, 44, "refresh() waited only for pass 1 (43 pages); pass 2 is gated at page 0");
  assert.equal(f.hub.snapshot().contacts[0].displayName, "Contact 0 v2");

  // Pass 2 runs in the background and settles the queued contact events with v3.
  pass2Gate.release.resolve();
  await Promise.all([contactEvent, metadataEvent]);
  assert.equal(f.counts.contacts - contactsBefore, 86, "pass 1 (43) + background pass 2 (43)");
  assert.equal(f.hub.snapshot().contacts[0].displayName, "Contact 0 v3");
});

test("refreshConversations(account, false) settles after its own threads pass while contact events keep arriving", async (t) => {
  const pass1Page2Entered = deferred();
  const pass1Page2Release = deferred();
  const pass2Page1Entered = deferred();
  const pass2Page1Release = deferred();
  let passNumber = 0;

  const f = setupLargeAccount(t, {
    threads: [makeThread("selected"), makeThread("peer", { pinned: false })],
    totalContacts: 400,
    overrides: {
      threads: async (_account, options, state) => {
        if (!options?.cursor) {
          passNumber++;
          if (passNumber === 3) {
            pass2Page1Entered.resolve();
            await pass2Page1Release.promise;
          }
          return page([{ ...state.threads[0] }], "page-2");
        }
        if (passNumber === 2) {
          pass1Page2Entered.resolve();
          await pass1Page2Release.promise;
        }
        return page([{ ...state.threads[1] }], null);
      },
    },
  });
  await f.hub.activate("a");
  await until(() => f.counts.contacts === 2, "initial contacts");
  assert.equal(passNumber, 1);

  // Caller (e.g. ThreadPinning / pull-to-refresh / message.committed) awaits a threads refresh.
  f.state.threads[1].pinned = true;
  let callerSettled = false;
  const caller = f.hub.refreshConversations("a", false).then(() => {
    callerSettled = true;
  });
  await pass1Page2Entered.promise;

  // A contact event arrives while pass 1 is fetching page 2, queuing pass 2 on the threads lane.
  f.state.threads[1].muted = true;
  const backgroundEvent = f.hub.consume({ kind: "contact.updated", data: { contactId: "wxid_c_0", origin: "live", source: "remote_sync" }, cursor: "21" }, "a");

  // Release pass 1 page 2 while pass 2 page 1 stays gated.
  pass1Page2Release.resolve();
  await until(() => callerSettled, "threads caller resolves after pass 1 without waiting for pass 2");
  await caller;
  await pass2Page1Entered.promise;

  assert.equal(
    f.hub.snapshot().threads.find((item) => item.id === "peer")?.pinned,
    true,
    "pass 1 must publish instead of being discarded by mid-pass contact event",
  );

  // Releasing pass 2 finishes the background event and updates muted state.
  pass2Page1Release.resolve();
  await backgroundEvent;
  assert.equal(f.hub.snapshot().threads.find((item) => item.id === "peer")?.muted, true);
});

test("failed catalog pass surfaces its error, still runs a queued contact reload, and does not loop on failure", async (t) => {
  let capabilitiesCalls = 0;
  let capabilitiesGate = null;
  let capabilitiesError = null;
  const f = setupLargeAccount(t, {
    threads: [makeThread("peer")],
    totalContacts: 400,
  });
  const baseCapabilities = f.client.capabilities;
  f.client.capabilities = async (account) => {
    capabilitiesCalls++;
    if (capabilitiesGate) {
      const gate = capabilitiesGate;
      capabilitiesGate = null;
      gate.entered.resolve();
      await gate.release.promise;
    }
    if (capabilitiesError) {
      const err = capabilitiesError;
      if (err.once) capabilitiesError = null;
      throw err.error;
    }
    return baseCapabilities(account);
  };
  await f.hub.activate("a");
  await until(() => f.hub.snapshot().contacts.length === 400, "initial 2-page contact catalog");

  // Part 1: pass 1 fails once while a metadata.changed (contacts) reload is queued behind it.
  const pass1Gate = { entered: deferred(), release: deferred() };
  capabilitiesGate = pass1Gate;
  capabilitiesError = { once: true, error: new NativeApiError(503, "catalog_temp_fail") };
  f.setCatalogVersion("v2");
  const failingPass = f.hub.refresh();
  await pass1Gate.entered.promise;

  f.setCatalogVersion("v3");
  const queuedEvent = f.hub.consume({ kind: "metadata.changed", data: { kind: "contacts" }, cursor: "21" }, "a");

  pass1Gate.release.resolve();
  await assert.rejects(failingPass, /catalog_temp_fail/, "pass 1 caller must still receive its failure");
  await queuedEvent;
  assert.equal(f.hub.snapshot().contacts[0].displayName, "Contact 0 v3", "queued contact reload must still run after pass 1 fails");

  // Part 2: a failing pass with nothing queued behind it surfaces its error and does not retry.
  const callsBefore = capabilitiesCalls;
  capabilitiesError = { once: false, error: new NativeApiError(503, "catalog_hard_fail") };
  f.setCatalogVersion("v4");
  await f.hub.consume({ kind: "contact.updated", data: { contactId: "wxid_c_0", origin: "contact_sync", source: "remote_sync" }, cursor: "22" }, "a");
  await until(() => Boolean(f.hub.snapshot().error), "error banner surfaces failed catalog pass");
  assert.match(f.hub.snapshot().error ?? "", /catalog_hard_fail/i);
  await new Promise((done) => setTimeout(done, 80));
  assert.equal(capabilitiesCalls - callsBefore, 1, "failed pass with no queued event must not retry");
});

test("failed threads pass surfaces its error, still runs a queued thread refresh, and does not retry alone", async (t) => {
  let threadsCalls = 0;
  let threadsGate = null;
  let threadsError = null;
  const f = setupLargeAccount(t, {
    threads: [makeThread("selected"), makeThread("peer", { pinned: false })],
    totalContacts: 200,
    overrides: {
      threads: async (_account, _options, state) => {
        threadsCalls++;
        if (threadsGate) {
          const gate = threadsGate;
          threadsGate = null;
          gate.entered.resolve();
          await gate.release.promise;
        }
        if (threadsError) {
          const err = threadsError;
          if (err.once) threadsError = null;
          throw err.error;
        }
        return page(state.threads.map((item) => ({ ...item })));
      },
    },
  });
  await f.hub.activate("a");
  await until(() => f.counts.contacts === 1, "initial catalog");

  // Part 1: pass 1 fails while a thread.updated event is queued behind it.
  const pass1Gate = { entered: deferred(), release: deferred() };
  threadsGate = pass1Gate;
  threadsError = { once: true, error: new NativeApiError(503, "threads_temp_fail") };
  const failingPass = f.hub.refreshConversations("a", false);
  await pass1Gate.entered.promise;

  f.state.threads[1].pinned = true;
  const queuedEvent = f.hub.consume({ kind: "thread.updated", data: { threadId: "peer", pinned: true }, cursor: "21" }, "a");

  pass1Gate.release.resolve();
  await assert.rejects(failingPass, /threads_temp_fail/, "pass 1 caller must still receive its failure");
  await queuedEvent;
  assert.equal(f.hub.snapshot().threads.find((item) => item.id === "peer")?.pinned, true, "queued thread refresh must still run after pass 1 fails");

  // Part 2: a failing pass with nothing queued behind it rejects once and does not retry.
  const callsBefore = threadsCalls;
  threadsError = { once: false, error: new NativeApiError(503, "threads_hard_fail") };
  await assert.rejects(f.hub.refreshConversations("a", false), /threads_hard_fail/);
  await new Promise((done) => setTimeout(done, 80));
  assert.equal(threadsCalls - callsBefore, 1, "failed threads pass with no queued event must not retry");
});

test("running threads pass never overwrites a newer preview, recall text, unread count, or order written mid-pass", async (t) => {
  const messagesById = new Map();
  let page2Gate = null;
  let pass2Page1Gate = null;
  let passStarts = 0;

  const oldMsg = { id: "m1", senderId: "peer", senderName: "Peer", direction: "incoming", type: 1, text: "old preview", createdAt: "2026-01-01T00:00:01.000Z" };
  const f = setupLargeAccount(t, {
    threads: [
      makeThread("peer", { lastMessage: oldMsg, unreadCount: 0, badgeCount: 0, readStateVersion: "1" }),
      makeThread("other", { lastMessage: null, unreadCount: 0, badgeCount: 0, readStateVersion: "1" }),
    ],
    totalContacts: 200,
    overrides: {
      threads: async (_account, options, state) => {
        if (!options?.cursor) {
          passStarts++;
          if (pass2Page1Gate) {
            const gate = pass2Page1Gate;
            pass2Page1Gate = null;
            gate.entered.resolve();
            await gate.release.promise;
          }
          return page([{ ...state.threads[0] }], "page-2");
        }
        if (page2Gate) {
          const gate = page2Gate;
          page2Gate = null;
          gate.entered.resolve();
          await gate.release.promise;
        }
        return page([{ ...state.threads[1] }], null);
      },
    },
  });
  f.client.message = async (_account, id) => {
    const found = messagesById.get(id);
    if (!found) throw new NativeApiError(404, "not_found");
    return found;
  };
  await f.hub.activate("a");
  await until(() => f.counts.contacts === 1, "initial catalog");

  // Case 1: message.committed updates lastMessage via updatePreview() while pass 1 is paused on page 2.
  const gate1 = { entered: deferred(), release: deferred() };
  page2Gate = gate1;
  let pass1Settled = false;
  const pass1 = f.hub.refreshConversations("a", false).then(() => {
    pass1Settled = true;
  });
  await gate1.entered.promise;

  const newMessage = {
    id: "m2",
    accountId: "a",
    threadId: "peer",
    senderId: "peer",
    direction: "incoming",
    type: 1,
    body: "new preview",
    createdAt: "2026-01-01T00:00:05.000Z",
  };
  messagesById.set("m2", newMessage);
  f.state.threads[0] = {
    ...f.state.threads[0],
    lastMessage: { id: "m2", senderId: "peer", senderName: "Peer", direction: "incoming", type: 1, text: "new preview", createdAt: newMessage.createdAt },
    unreadCount: 1,
    badgeCount: 1,
    readStateVersion: "2",
  };
  const committed = f.hub.consume({ kind: "message.committed", data: { messageId: "m2", threadId: "peer" }, cursor: "21" }, "a");
  await until(() => f.hub.snapshot().threads.find((item) => item.id === "peer")?.lastMessage?.text === "new preview", "updatePreview writes new preview");

  const observedPreviews = [];
  const stopCase1 = f.hub.subscribe(() => {
    observedPreviews.push(f.hub.snapshot().threads.find((item) => item.id === "peer")?.lastMessage?.text ?? null);
  });

  // Gate pass 2 so we also prove pass 1 settles without being starved by mid-pass messages.
  const gatePass2 = { entered: deferred(), release: deferred() };
  pass2Page1Gate = gatePass2;
  gate1.release.resolve();
  await until(() => pass1Settled, "pass 1 settles without waiting for pass 2");
  await pass1;
  await gatePass2.entered.promise;
  assert.ok(!observedPreviews.includes("old preview"), `older preview must never overwrite newer preview (saw: ${JSON.stringify(observedPreviews)})`);

  gatePass2.release.resolve();
  await committed;
  stopCase1();
  assert.ok(!observedPreviews.includes("old preview"), `older preview must never appear (saw: ${JSON.stringify(observedPreviews)})`);
  assert.equal(f.hub.snapshot().threads.find((item) => item.id === "peer")?.unreadCount, 1);

  // Case 2: message.recalled updates the same lastMessage.id while a pass is paused on page 2.
  const gate2 = { entered: deferred(), release: deferred() };
  page2Gate = gate2;
  const recallPass1 = f.hub.refreshConversations("a", false);
  await gate2.entered.promise;

  const recalledMessage = {
    ...newMessage,
    type: 10000,
    body: "Peer recalled a message",
    recall: { messageId: "m2", replacementText: "Peer recalled a message" },
  };
  messagesById.set("m2", recalledMessage);
  f.state.threads[0] = {
    ...f.state.threads[0],
    lastMessage: {
      id: "m2",
      senderId: null,
      senderName: null,
      direction: null,
      type: 10000,
      text: "Peer recalled a message",
      createdAt: newMessage.createdAt,
    },
  };
  const recalled = f.hub.consume({ kind: "message.recalled", data: { messageId: "m2", threadId: "peer" }, cursor: "22" }, "a");
  await until(
    () => f.hub.snapshot().threads.find((item) => item.id === "peer")?.lastMessage?.text === "Peer recalled a message",
    "updatePreview writes recall text",
  );

  const observedRecalls = [];
  const stopCase2 = f.hub.subscribe(() => {
    observedRecalls.push(f.hub.snapshot().threads.find((item) => item.id === "peer")?.lastMessage?.text ?? null);
  });
  gate2.release.resolve();
  await Promise.all([recallPass1, recalled]);
  stopCase2();
  assert.ok(!observedRecalls.includes("new preview"), `un-recalled preview must never reappear (saw: ${JSON.stringify(observedRecalls)})`);

  // Case 3: markRead updates unreadCount mid-pass; the older pass must never publish unreadCount=1 over unreadCount=0.
  const gate3 = { entered: deferred(), release: deferred() };
  page2Gate = gate3;
  const readPass1 = f.hub.refreshConversations("a", false);
  await gate3.entered.promise;

  await f.hub.markRead("peer");
  assert.equal(f.hub.snapshot().threads.find((item) => item.id === "peer")?.unreadCount, 0);

  const observedUnread = [];
  const stopCase3 = f.hub.subscribe(() => {
    observedUnread.push(f.hub.snapshot().threads.find((item) => item.id === "peer")?.unreadCount ?? null);
  });
  gate3.release.resolve();
  await readPass1;
  stopCase3();
  assert.ok(!observedUnread.includes(1), `older unreadCount=1 must never overwrite cleared unreadCount=0 (saw: ${JSON.stringify(observedUnread)})`);

  // Case 4: page-2 thread moves to page 1 on the server mid-pass (omitted from stale page 2); it must stay visible with its new preview until pass 2 sets the new order.
  const gate4 = { entered: deferred(), release: deferred() };
  page2Gate = gate4;
  const movePass1 = f.hub.refreshConversations("a", false);
  await gate4.entered.promise;

  const otherMsg = {
    id: "m3",
    accountId: "a",
    threadId: "other",
    senderId: "other",
    direction: "incoming",
    type: 1,
    body: "other jumped to top",
    createdAt: "2026-01-01T00:00:10.000Z",
  };
  messagesById.set("m3", otherMsg);
  // Server reorders [other, peer] so stale page 2 now reads [peer] (omitting other).
  f.state.threads = [
    {
      ...f.state.threads[1],
      lastMessage: {
        id: "m3",
        senderId: "other",
        senderName: "Other",
        direction: "incoming",
        type: 1,
        text: "other jumped to top",
        createdAt: otherMsg.createdAt,
      },
      unreadCount: 1,
      badgeCount: 1,
      readStateVersion: "2",
    },
    f.state.threads[0],
  ];
  const moved = f.hub.consume({ kind: "message.committed", data: { messageId: "m3", threadId: "other" }, cursor: "23" }, "a");
  await until(() => f.hub.snapshot().threads.find((item) => item.id === "other")?.lastMessage?.text === "other jumped to top", "updatePreview updates other");

  const observedOtherPresence = [];
  const stopCase4 = f.hub.subscribe(() => {
    const row = f.hub.snapshot().threads.find((item) => item.id === "other");
    observedOtherPresence.push(row?.lastMessage?.text ?? null);
  });
  gate4.release.resolve();
  await Promise.all([movePass1, moved]);
  stopCase4();
  assert.ok(
    observedOtherPresence.every((text) => text === "other jumped to top"),
    `preview-updated thread must never disappear or regress when moving across pages (saw: ${JSON.stringify(observedOtherPresence)})`,
  );
  assert.deepEqual(
    f.hub.snapshot().threads.map((item) => item.id),
    ["other", "peer"],
    "pass 2 must publish the new server order",
  );
  assert.ok(passStarts >= 6);
});

test("in-flight single-thread readback preserves a newer mid-flight preview while applying cleared unreadCount", async (t) => {
  const messagesById = new Map();
  let readbackCalls = 0;
  let readbackGate = null;
  let threadsGate = null;

  const oldMsg = { id: "m1", senderId: "peer", senderName: "Peer", direction: "incoming", type: 1, text: "old preview", createdAt: "2026-01-01T00:00:01.000Z" };
  const f = setupLargeAccount(t, {
    threads: [makeThread("selected"), makeThread("peer", { lastMessage: oldMsg, unreadCount: 2, badgeCount: 2, readStateVersion: "1" })],
    totalContacts: 200,
    overrides: {
      threads: async (_account, _options, state) => {
        if (threadsGate) {
          const gate = threadsGate;
          threadsGate = null;
          gate.entered.resolve();
          await gate.release.promise;
        }
        return page(state.threads.map((item) => ({ ...item })));
      },
      thread: async (_account, id, _signal, state) => {
        if (id === "peer") {
          readbackCalls++;
          // Snapshot the post-markRead response (unreadCount=0, older lastMessage="old preview")
          // before waiting on the gate, simulating a response captured before message.committed arrived.
          const found = state.threads.find((item) => item.id === id);
          const snapshot = { ...found };
          if (readbackCalls === 2 && readbackGate) {
            const gate = readbackGate;
            readbackGate = null;
            gate.entered.resolve();
            await gate.release.promise;
          }
          return snapshot;
        }
        const found = state.threads.find((item) => item.id === id);
        if (!found) throw new NativeApiError(404, "not_found");
        return { ...found };
      },
    },
  });
  f.client.message = async (_account, id) => {
    const found = messagesById.get(id);
    if (!found) throw new NativeApiError(404, "not_found");
    return found;
  };

  await f.hub.activate("a");
  await until(() => f.hub.snapshot().contacts.length === 200, "initial catalog");
  assert.equal(f.hub.snapshot().threads.find((item) => item.id === "peer")?.unreadCount, 2);
  assert.equal(f.hub.snapshot().threads.find((item) => item.id === "peer")?.lastMessage?.text, "old preview");

  // Hold the post-markRead GET /threads/peer readback open while it carries unreadCount=0 + "old preview".
  const pointGate = { entered: deferred(), release: deferred() };
  readbackGate = pointGate;
  const marking = f.hub.markRead("peer");
  await pointGate.entered.promise;

  // Hold message.committed's follow-up GET /threads pass open so we observe the point-read publish directly.
  const listGate = { entered: deferred(), release: deferred() };
  threadsGate = listGate;

  const newMessage = {
    id: "m2",
    accountId: "a",
    threadId: "peer",
    senderId: "peer",
    direction: "incoming",
    type: 1,
    body: "new preview",
    createdAt: "2026-01-01T00:00:05.000Z",
  };
  messagesById.set("m2", newMessage);
  f.state.threads[1] = {
    ...f.state.threads[1],
    lastMessage: { id: "m2", senderId: "peer", senderName: "Peer", direction: "incoming", type: 1, text: "new preview", createdAt: newMessage.createdAt },
    unreadCount: 1,
    badgeCount: 1,
    readStateVersion: "3",
  };

  const committed = f.hub.consume({ kind: "message.committed", data: { messageId: "m2", threadId: "peer" }, cursor: "21" }, "a");
  await until(() => f.hub.snapshot().threads.find((item) => item.id === "peer")?.lastMessage?.text === "new preview", "updatePreview writes new preview");
  // Before releasing the readback, unreadCount is still 2 from before markRead's readback published.
  assert.equal(f.hub.snapshot().threads.find((item) => item.id === "peer")?.unreadCount, 2);

  const observedPreviews = [];
  const stop = f.hub.subscribe(() => {
    observedPreviews.push(f.hub.snapshot().threads.find((item) => item.id === "peer")?.lastMessage?.text ?? null);
  });

  // Release the older GET /threads/peer readback while GET /threads is still gated.
  pointGate.release.resolve();
  await marking;
  const afterPointRead = f.hub.snapshot().threads.find((item) => item.id === "peer");
  assert.equal(afterPointRead?.lastMessage?.text, "new preview", "point-read readback must preserve newer mid-flight lastMessage");
  assert.equal(afterPointRead?.unreadCount, 0, "point-read readback must still apply cleared unreadCount");
  assert.equal(afterPointRead?.badgeCount, 0, "point-read readback must still apply cleared badgeCount");
  assert.ok(!observedPreviews.includes("old preview"), `older preview must never overwrite newer preview (saw: ${JSON.stringify(observedPreviews)})`);

  // Release the follow-up GET /threads pass and confirm final convergence.
  await listGate.entered.promise;
  listGate.release.resolve();
  await committed;
  stop();
  assert.ok(!observedPreviews.includes("old preview"), `older preview must never appear (saw: ${JSON.stringify(observedPreviews)})`);
  assert.equal(f.hub.snapshot().threads.find((item) => item.id === "peer")?.lastMessage?.text, "new preview");
  assert.equal(f.hub.snapshot().threads.find((item) => item.id === "peer")?.unreadCount, 1);
});
