import test from "node:test";
import assert from "node:assert/strict";
import { WECHAT_APP_SUBTYPE, WECHAT_MESSAGE_TYPE, isFavoritableMessage } from "../src/message-types.ts";

const base = {
  type: WECHAT_MESSAGE_TYPE.TEXT,
  appMessageType: null,
  body: "Saved note",
  recall: null,
  serverId: "9007199254740993001",
};

test("isFavoritableMessage accepts the 5 supported message kinds with a positive server ID", () => {
  assert.equal(isFavoritableMessage(base), true);
  assert.equal(isFavoritableMessage({ ...base, type: WECHAT_MESSAGE_TYPE.IMAGE, body: null }), true);
  assert.equal(isFavoritableMessage({ ...base, type: WECHAT_MESSAGE_TYPE.VIDEO, body: null }), true);
  assert.equal(isFavoritableMessage({ ...base, type: WECHAT_MESSAGE_TYPE.LOCATION, body: null }), true);
  assert.equal(isFavoritableMessage({ ...base, type: WECHAT_MESSAGE_TYPE.APP, appMessageType: WECHAT_APP_SUBTYPE.LINK, body: null }), true);
});

test("isFavoritableMessage rejects recalled, unsent, empty-text and unsupported messages", () => {
  assert.equal(isFavoritableMessage({ ...base, recall: { recalledAt: "1700000100" } }), false);
  assert.equal(isFavoritableMessage({ ...base, serverId: null }), false);
  assert.equal(isFavoritableMessage({ ...base, serverId: "0" }), false);
  assert.equal(isFavoritableMessage({ ...base, serverId: "local-1" }), false);
  assert.equal(isFavoritableMessage({ ...base, body: "" }), false);
  assert.equal(isFavoritableMessage({ ...base, body: null }), false);
  assert.equal(isFavoritableMessage({ ...base, type: WECHAT_MESSAGE_TYPE.SHORT_VIDEO, body: null }), false);
  assert.equal(isFavoritableMessage({ ...base, type: WECHAT_MESSAGE_TYPE.VOICE, body: null }), false);
  assert.equal(isFavoritableMessage({ ...base, type: WECHAT_MESSAGE_TYPE.STICKER, body: null }), false);
  assert.equal(isFavoritableMessage({ ...base, type: WECHAT_MESSAGE_TYPE.APP, appMessageType: WECHAT_APP_SUBTYPE.FILE, body: null }), false);
  assert.equal(isFavoritableMessage({ ...base, type: WECHAT_MESSAGE_TYPE.APP, appMessageType: WECHAT_APP_SUBTYPE.QUOTE_REPLY, body: "hi" }), false);
  assert.equal(isFavoritableMessage({ ...base, type: WECHAT_MESSAGE_TYPE.APP, appMessageType: WECHAT_APP_SUBTYPE.PAT, body: null }), false);
  assert.equal(isFavoritableMessage({ ...base, type: WECHAT_MESSAGE_TYPE.SYSTEM_MIN, body: "sys" }), false);
});
