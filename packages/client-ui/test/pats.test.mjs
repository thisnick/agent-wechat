import test from "node:test";
import assert from "node:assert/strict";
import { patTargetOf } from "../src/pats.ts";

test("the avatar menu pats the sender, never a group without a known sender", () => {
  assert.equal(patTargetOf({ senderId: " wxid_mei ", direction: "incoming", threadId: "room@chatroom" }, "self"), "wxid_mei");
  assert.equal(patTargetOf({ senderId: null, direction: "outgoing", threadId: "wxid_mei" }, "self"), "self");
  assert.equal(patTargetOf({ senderId: null, direction: "incoming", threadId: "wxid_mei" }, "self"), "wxid_mei");
  assert.equal(patTargetOf({ senderId: "bot@weclaw", direction: "incoming", threadId: "bot@weclaw" }, "self"), "");
  for (const group of ["room@chatroom", "room@im.chatroom"]) {
    assert.equal(patTargetOf({ senderId: null, direction: "incoming", threadId: group }, "self"), "", group);
  }
});
