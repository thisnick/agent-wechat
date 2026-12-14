import assert from "node:assert/strict";
import test from "node:test";
import { WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import { buildMessageAnchorMap, collageLayout, groupConversationMessages, isGroupableVisualMedia, mediaGroupId } from "../src/media-groups.ts";
import { mergeMessage } from "../src/session.ts";

function msg(overrides) {
  return {
    id: "m1",
    accountId: "a1",
    threadId: "sim_mei",
    serverId: "1001",
    senderId: "sim_mei",
    type: WECHAT_MESSAGE_TYPE.IMAGE,
    appMessageType: null,
    direction: "incoming",
    createdAt: "2023-11-14T22:15:00.000Z",
    body: null,
    media: [],
    ...overrides,
  };
}

test("collageLayout maps every item count to a balanced borderless layout", () => {
  assert.equal(collageLayout(2), "2");
  assert.equal(collageLayout(3), "3");
  assert.equal(collageLayout(4), "4");
  assert.equal(collageLayout(5), "5");
  assert.equal(collageLayout(6), "6");
  assert.equal(collageLayout(7), "7");
  assert.equal(collageLayout(8), "8");
  assert.equal(collageLayout(9), "9");
  assert.equal(collageLayout(12), "9");
});

test("groups consecutive photo and video messages sharing mediaGroup.id across incoming and outgoing chats", () => {
  const group = { id: "g-mixed", count: 4, type: 1 };
  const messages = [
    msg({ id: "t1", type: WECHAT_MESSAGE_TYPE.TEXT, body: "Look at these" }),
    msg({ id: "m1", type: WECHAT_MESSAGE_TYPE.IMAGE, mediaGroup: group }),
    msg({ id: "m2", type: WECHAT_MESSAGE_TYPE.VIDEO, mediaGroup: group }),
    msg({ id: "m3", type: WECHAT_MESSAGE_TYPE.IMAGE, mediaGroup: group }),
    msg({ id: "m4", type: WECHAT_MESSAGE_TYPE.VIDEO, mediaGroup: group }),
    msg({ id: "t2", type: WECHAT_MESSAGE_TYPE.TEXT, body: "Nice!" }),
  ];

  const entries = groupConversationMessages(messages);
  assert.equal(entries.length, 3);
  assert.equal(entries[0].kind, "message");
  assert.equal(entries[0].id, "t1");
  assert.equal(entries[1].kind, "collage");
  assert.equal(entries[1].groupId, "g-mixed");
  assert.deepEqual(
    entries[1].messages.map((item) => item.id),
    ["m1", "m2", "m3", "m4"],
  );
  assert.equal(entries[2].kind, "message");
  assert.equal(entries[2].id, "t2");

  const anchors = buildMessageAnchorMap(entries);
  for (const id of ["m1", "m2", "m3", "m4"]) {
    assert.equal(anchors.get(id), "m1");
  }
});

test("does not merge distinct group IDs, non-consecutive members, different senders, or different calendar days", () => {
  const g1 = { id: "g1", count: 2, type: 1 };
  const g2 = { id: "g2", count: 2, type: 1 };
  const messages = [
    msg({ id: "a1", mediaGroup: g1 }),
    msg({ id: "a2", mediaGroup: g1 }),
    msg({ id: "b1", mediaGroup: g2 }),
    msg({ id: "b2", mediaGroup: g2 }),
    // Group chat: different senders sharing a group ID must not merge.
    msg({ id: "c1", threadId: "room@chatroom", senderId: "sim_mei", mediaGroup: { id: "g3", count: 2, type: 1 } }),
    msg({ id: "c2", threadId: "room@chatroom", senderId: "sim_daniel", mediaGroup: { id: "g3", count: 2, type: 1 } }),
    // Same group ID split by an unrelated message stays separate.
    msg({ id: "d1", mediaGroup: { id: "g4", count: 3, type: 1 } }),
    msg({ id: "d2", mediaGroup: { id: "g4", count: 3, type: 1 } }),
    msg({ id: "sep", type: WECHAT_MESSAGE_TYPE.TEXT, body: "in between" }),
    msg({ id: "d3", mediaGroup: { id: "g4", count: 3, type: 1 } }),
    // Across calendar days stays separate so date headers remain accurate.
    msg({ id: "e1", createdAt: "2023-11-14T23:59:00.000Z", mediaGroup: { id: "g5", count: 2, type: 1 } }),
    msg({ id: "e2", createdAt: "2023-11-16T00:01:00.000Z", mediaGroup: { id: "g5", count: 2, type: 1 } }),
  ];

  const entries = groupConversationMessages(messages);
  assert.deepEqual(
    entries.map((entry) => (entry.kind === "collage" ? `collage:${entry.messages.map((m) => m.id).join(",")}` : entry.id)),
    ["collage:a1,a2", "collage:b1,b2", "c1", "c2", "collage:d1,d2", "sep", "d3", "e1", "e2"],
  );
});

test("recalled group members stay visible without splitting remaining collage members", () => {
  const group = { id: "g-recall", count: 4, type: 1 };
  const recalledMiddle = msg({
    id: "m2",
    type: WECHAT_MESSAGE_TYPE.SYSTEM_MIN,
    recall: { recalledAt: "2023-11-14T22:16:00.000Z", replacementText: "Mei recalled a message" },
    mediaGroup: group,
  });
  const messages = [msg({ id: "m1", mediaGroup: group }), recalledMiddle, msg({ id: "m3", mediaGroup: group }), msg({ id: "m4", mediaGroup: group })];

  const entries = groupConversationMessages(messages);
  assert.equal(entries.length, 2);
  assert.equal(entries[0].kind, "collage");
  assert.deepEqual(
    entries[0].messages.map((item) => item.id),
    ["m1", "m3", "m4"],
  );
  assert.equal(entries[1].kind, "message");
  assert.equal(entries[1].id, "m2");
  assert.ok(entries[1].message.recall);
});

test("leading recalled member stays before the remaining 2-up collage", () => {
  const group = { id: "g-lead", count: 3, type: 1 };
  const messages = [
    msg({
      id: "r1",
      type: WECHAT_MESSAGE_TYPE.SYSTEM_MIN,
      senderId: null,
      direction: null,
      recall: { replacementText: "Message recalled" },
      mediaGroup: group,
    }),
    msg({ id: "m2", mediaGroup: group }),
    msg({ id: "m3", mediaGroup: group }),
  ];
  const entries = groupConversationMessages(messages);
  assert.deepEqual(
    entries.map((entry) => (entry.kind === "collage" ? `collage:${entry.messages.map((m) => m.id).join(",")}` : entry.id)),
    ["r1", "collage:m2,m3"],
  );
});

test("when recalls leave only one non-recalled photo in a run, renders normal individual messages", () => {
  const group = { id: "g-one-left", count: 3, type: 1 };
  const messages = [
    msg({ id: "r1", type: WECHAT_MESSAGE_TYPE.SYSTEM_MIN, recall: { replacementText: "Message recalled" }, mediaGroup: group }),
    msg({ id: "m2", mediaGroup: group }),
    msg({ id: "r3", type: WECHAT_MESSAGE_TYPE.SYSTEM_MIN, recall: { replacementText: "Message recalled" }, mediaGroup: group }),
  ];
  const entries = groupConversationMessages(messages);
  assert.deepEqual(
    entries.map((entry) => `${entry.kind}:${entry.id}`),
    ["message:r1", "message:m2", "message:r3"],
  );
});

test("12-item media set stays one collage and maps overflow items to the collage anchor", () => {
  const group = { id: "g-12", count: 12, type: 1 };
  const messages = Array.from({ length: 12 }, (_, index) => msg({ id: `m${index + 1}`, mediaGroup: group }));
  const entries = groupConversationMessages(messages);
  assert.equal(entries.length, 1);
  assert.equal(entries[0].kind, "collage");
  assert.equal(entries[0].messages.length, 12);
  const anchors = buildMessageAnchorMap(entries);
  assert.equal(anchors.get("m1"), "m1");
  assert.equal(anchors.get("m9"), "m1");
  assert.equal(anchors.get("m12"), "m1");
});

test("ignores blank group IDs and non-visual non-recalled messages", () => {
  assert.equal(mediaGroupId(msg({ mediaGroup: { id: "   ", count: 3, type: 1 } })), null);
  assert.equal(isGroupableVisualMedia(msg({ type: WECHAT_MESSAGE_TYPE.TEXT })), false);
  assert.equal(mediaGroupId(msg({ type: WECHAT_MESSAGE_TYPE.TEXT, mediaGroup: { id: "g-text", count: 3, type: 1 } })), null);
});

test("mergeMessage orders same-second media-set members by numeric serverId rather than opaque base64 id", () => {
  const group = { id: "g-order", count: 4, type: 1 };
  const items = [
    msg({ id: "msg_zzz1", serverId: "9007199254740993", mediaGroup: group }),
    msg({ id: "msg_aaa2", serverId: "9007199254740994", mediaGroup: group }),
    msg({ id: "msg_mmm3", serverId: "9007199254740995", mediaGroup: group }),
    msg({ id: "msg_0004", serverId: "10000000000000000", mediaGroup: group }),
  ];
  const merged = [items[3], items[1], items[0], items[2]].reduce(mergeMessage, []);
  assert.deepEqual(
    merged.map((item) => item.serverId),
    ["9007199254740993", "9007199254740994", "9007199254740995", "10000000000000000"],
  );
});
