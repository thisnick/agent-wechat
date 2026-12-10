import test from "node:test";
import assert from "node:assert/strict";
import {
  addableGroupContacts,
  GroupMutations,
  isSavedDirectContact,
  isSavedGroupContact,
  matchesContactQuery,
  validGroupReceipt,
} from "../src/group-creation.ts";
import { NativeApiError } from "@agent-wechat/shared";
const input = { name: "Team", members: ["daniel", "mei"] };
const operation = (state = "succeeded", accountId = "a") => ({
  id: "group-op",
  accountId,
  kind: "group_mutation",
  state,
  result: { action: "create", targetId: null, groupId: "room@chatroom" },
});
function setup(t, client, saved = null) {
  const storage = {
    read: () => saved,
    write: (value) => {
      saved = value;
    },
  };
  const creation = new GroupMutations(client, "a", storage);
  t.after(() => creation.close());
  return { creation, saved: () => saved, storage };
}
test("lost group admission is recovered by sending the same create with the same key", async (t) => {
  const keys = [];
  const { creation, saved } = setup(t, {
    createGroup: async (_account, _input, key) => {
      keys.push(key);
      if (keys.length === 1) throw Error("lost reply");
      return operation();
    },
  });
  await creation.create(input);
  const key = saved().key;
  // A second create while the first is unresolved starts nothing new.
  await creation.create(input);
  await creation.check();
  assert.deepEqual(keys, [key, key]);
  assert.equal(saved().key, key);
  assert.equal(creation.snapshot().receipt.operation.state, "succeeded");
});
test("a reopened group receipt checks its operation and never creates a group", async (t) => {
  let reads = 0;
  const { creation } = setup(
    t,
    {
      operation: async (account, id) => {
        reads++;
        assert.equal(account, "a");
        assert.equal(id, "group-op");
        return operation();
      },
    },
    {
      key: "existing",
      input: { action: "create", ...input },
      operation: operation(),
    },
  );
  for (let i = 0; i < 20 && !reads; i++) await new Promise((done) => setTimeout(done, 5));
  assert.equal(reads, 1);
  assert.equal(creation.snapshot().receipt.key, "existing");
});
test("foreign group receipts cannot select another account's room", async (t) => {
  const { creation } = setup(t, {
    createGroup: async () => operation("succeeded", "b"),
  });
  await creation.create(input);
  assert.equal(creation.snapshot().receipt.operation, undefined);
  assert.ok(creation.snapshot().error);
});
test("uncertain group outcomes remain retained and cannot be cleared into another creation", async (t) => {
  const { creation } = setup(t, {
    createGroup: async () => operation("needs_review"),
  });
  await creation.create(input);
  creation.clear();
  assert.equal(creation.snapshot().receipt.operation.state, "needs_review");
});

test("recovered edits verify action and target as well as account", async (t) => {
  const { creation } = setup(t, {
    renameGroup: async () => ({
      ...operation(),
      result: { action: "rename", targetId: "other@chatroom" },
    }),
  });
  await creation.run({
    action: "rename",
    groupId: "room@chatroom",
    name: "Team",
  });
  assert.equal(creation.snapshot().receipt.operation, undefined);
  assert.ok(creation.snapshot().error);
});
test("partial members and per-step results are retained without resubmission", async (t) => {
  const partial = {
    ...operation(),
    result: {
      ...operation().result,
      memberOutcome: "partial",
      members: [{ username: "mei", status: 4 }],
      unconfirmedMembers: ["daniel"],
      steps: [{ accepted: true }],
    },
  };
  let creates = 0;
  const { creation } = setup(t, {
    createGroup: async () => {
      creates++;
      return partial;
    },
  });
  await creation.create(input);
  await creation.create(input);
  assert.equal(creates, 1);
  assert.deepEqual(creation.snapshot().receipt.operation.result, partial.result);
});
test("a successful change can be acknowledged before a different edit", async (t) => {
  let renames = 0;
  const { creation } = setup(t, {
    renameGroup: async () => ({
      ...operation(),
      id: `rename-${++renames}`,
      result: { action: "rename", targetId: "room@chatroom" },
    }),
  });
  await creation.run({
    action: "rename",
    groupId: "room@chatroom",
    name: "One",
  });
  creation.clear();
  await creation.run({
    action: "rename",
    groupId: "room@chatroom",
    name: "Two",
  });
  assert.equal(renames, 2);
});
test("cancellation uses the recorded operation and keeps its result", async (t) => {
  const queued = operation("queued");
  const { creation } = setup(t, {
    createGroup: async () => queued,
    cancelOperation: async (account, id) => {
      assert.equal(account, "a");
      assert.equal(id, queued.id);
      return operation("cancelled");
    },
  });
  await creation.create(input);
  await creation.cancel();
  assert.equal(creation.snapshot().receipt.operation.state, "cancelled");
});

test("stored group requests are scoped to their target and validate picker fields", () => {
  assert.equal(validGroupReceipt({ key: "k", input: { action: "create" } }, "create"), false);
  assert.equal(validGroupReceipt({ key: "k", input: { action: "create", members: ["mei", "daniel"] } }, "create"), true);
  assert.equal(validGroupReceipt({ key: "k", input: { action: "create", members: null } }, "create"), false);
  assert.equal(
    validGroupReceipt(
      {
        key: "k",
        input: {
          action: "rename",
          groupId: "other@chatroom",
          name: "Wrong target",
        },
      },
      "room@chatroom",
    ),
    false,
  );
});
test("a resend refused before admission frees the receipt", async (t) => {
  let sends = 0;
  const { creation, saved } = setup(
    t,
    {
      leaveGroup: async () => {
        sends++;
        throw new NativeApiError(409, "ordinary_group_required");
      },
    },
    { key: "lost-leave", input: { action: "leave", groupId: "room@chatroom" } },
  );
  await new Promise((done) => setTimeout(done, 10));
  assert.equal(sends, 0, "nothing is resent on load");
  await creation.check();
  assert.equal(sends, 1);
  assert.equal(saved().notAdmitted, true);
  creation.clear();
  assert.equal(saved(), null);
});
test("a foreign stored operation is recovered by key without rendering it", async (t) => {
  let reads = 0;
  const { creation } = setup(
    t,
    {
      createGroup: async (_account, _input, key) => {
        reads++;
        assert.equal(key, "existing");
        return operation();
      },
    },
    {
      key: "existing",
      input: { action: "create", ...input },
      operation: operation("succeeded", "b"),
    },
  );
  assert.equal(creation.snapshot().receipt.operation, undefined);
  await creation.check();
  assert.ok(reads >= 1);
  assert.equal(creation.snapshot().receipt.operation.accountId, "a");
});

test("group member picker lists only eligible saved contacts not already in the group", () => {
  const contacts = [
    { id: "self_user", relation: "friend" },
    { id: "sim_mei", relation: "friend", classification: { category: "unknown", namespace: "wechat" } },
    { id: "sim_sara", relation: "friend" },
    { id: "stranger_1", relation: "non_contact" },
    { id: "history_1", relation: "unknown" },
    { id: "filehelper", relation: "friend", classification: { category: "system", namespace: "wechat" } },
    { id: "weixin", relation: "friend", classification: { category: "system", namespace: "wechat" } },
    { id: "gh_news", relation: "friend", classification: { category: "business", namespace: "wechat" } },
    {
      id: "verified_service",
      relation: "friend",
      classification: { category: "unknown", namespace: "wechat" },
      privacyUnavailable: "ordinary_contact_required",
    },
    { id: "work@openim", relation: "friend", classification: { category: "openim", namespace: "openim" } },
    { id: "room@chatroom", relation: "friend", classification: { category: "group", namespace: "wechat" } },
    { id: "wecom@im.chatroom", relation: "friend", classification: { category: "group", namespace: "im_chatroom" } },
  ];
  const members = [{ id: "self_user" }, { id: "sim_mei" }];
  assert.deepEqual(
    addableGroupContacts(contacts, members, "self_user").map((c) => c.id),
    ["sim_sara"],
  );
  assert.deepEqual(
    contacts.filter((c) => isSavedGroupContact(c, "self_user")).map((c) => c.id),
    ["sim_mei", "sim_sara"],
  );
  assert.deepEqual(
    contacts.filter((c) => isSavedDirectContact(c, "self_user")).map((c) => c.id),
    ["sim_mei", "sim_sara", "weixin", "gh_news", "verified_service", "work@openim"],
  );
});

test("contact picker search matches names and aliases without matching null fields", () => {
  const item = {
    id: "wxid_sara",
    username: "wxid_sara",
    displayName: null,
    nickname: "Sara Lin",
    alias: "sara.lin",
  };
  assert.equal(matchesContactQuery(item, ""), true);
  assert.equal(matchesContactQuery(item, "  SARA.LIN  "), true);
  assert.equal(matchesContactQuery(item, "lin"), true);
  assert.equal(matchesContactQuery(item, "null"), false);
});

test("contact_mutation receipts are accepted for WeCom pin/mute and rejected for non-preference group actions", async (t) => {
  const wecomPin = {
    id: "wecom-pin-op",
    accountId: "a",
    kind: "contact_mutation",
    state: "succeeded",
    result: {
      action: "pin",
      targetId: "ann@openim",
      peerId: "ann@openim",
      setting: "pin",
      on: true,
      changed: true,
      remoteOutcome: "accepted",
      profileProjection: "complete",
    },
  };
  const pinFlow = setup(t, { setThreadPinned: async () => wecomPin });
  await pinFlow.creation.run({ action: "pin", groupId: "ann@openim", pinned: true });
  assert.equal(pinFlow.creation.snapshot().error, "");
  assert.equal(pinFlow.creation.snapshot().receipt.operation.id, "wecom-pin-op");

  const renameFlow = setup(t, {
    renameGroup: async () => ({
      id: "wrong-kind-op",
      accountId: "a",
      kind: "contact_mutation",
      state: "succeeded",
      result: { action: "rename", targetId: "room@chatroom" },
    }),
  });
  await renameFlow.creation.run({ action: "rename", groupId: "room@chatroom", name: "Team" });
  assert.equal(renameFlow.creation.snapshot().receipt.operation, undefined);
  assert.ok(renameFlow.creation.snapshot().error);
});
