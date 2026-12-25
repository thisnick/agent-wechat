import test from "node:test";
import assert from "node:assert/strict";
import { WECHAT_APP_SUBTYPE, WECHAT_MESSAGE_TYPE, isFavoritableMessage, isPinnableGroupMessage } from "../src/message-types.ts";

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

const groupBase = {
  ...base,
  threadId: "room_1@chatroom",
  summary: null,
};

test("isPinnableGroupMessage accepts supported message kinds in ordinary groups", () => {
  assert.equal(isPinnableGroupMessage(groupBase), true);
  for (const type of [
    WECHAT_MESSAGE_TYPE.IMAGE,
    WECHAT_MESSAGE_TYPE.VOICE,
    WECHAT_MESSAGE_TYPE.VIDEO,
    WECHAT_MESSAGE_TYPE.STICKER,
    WECHAT_MESSAGE_TYPE.LOCATION,
    WECHAT_MESSAGE_TYPE.WECOM_CONTACT_CARD,
  ]) {
    assert.equal(isPinnableGroupMessage({ ...groupBase, type, body: null }), true);
  }
  assert.equal(
    isPinnableGroupMessage({
      ...groupBase,
      type: WECHAT_MESSAGE_TYPE.CONTACT_CARD,
      body: null,
      summary: { kind: "contact_card", cardKind: "official_account", nickname: "News" },
    }),
    true,
  );
  assert.equal(
    isPinnableGroupMessage({
      ...groupBase,
      type: WECHAT_MESSAGE_TYPE.VOIP_CALL,
      body: null,
      summary: { kind: "call", media: "video", outcome: "ended" },
    }),
    true,
  );
  for (const subtype of [
    WECHAT_APP_SUBTYPE.TEXT,
    WECHAT_APP_SUBTYPE.MUSIC,
    WECHAT_APP_SUBTYPE.VIDEO_LINK,
    WECHAT_APP_SUBTYPE.LINK,
    WECHAT_APP_SUBTYPE.FILE,
    WECHAT_APP_SUBTYPE.STICKER,
    WECHAT_APP_SUBTYPE.CHAT_HISTORY,
    WECHAT_APP_SUBTYPE.NOTE,
    WECHAT_APP_SUBTYPE.MINI_PROGRAM,
    WECHAT_APP_SUBTYPE.MINI_PROGRAM_ALTERNATE,
    WECHAT_APP_SUBTYPE.CHANNELS_CARD,
    WECHAT_APP_SUBTYPE.CHANNELS_VIDEO,
    WECHAT_APP_SUBTYPE.GROUP_NOTE,
    WECHAT_APP_SUBTYPE.QUOTE_REPLY,
    WECHAT_APP_SUBTYPE.PAT,
    WECHAT_APP_SUBTYPE.CHANNELS_LIVE,
    WECHAT_APP_SUBTYPE.GROUP_ANNOUNCEMENT,
    WECHAT_APP_SUBTYPE.FILE_VARIANT,
  ]) {
    assert.equal(isPinnableGroupMessage({ ...groupBase, type: WECHAT_MESSAGE_TYPE.APP, appMessageType: subtype, body: null }), true);
  }
});

test("isPinnableGroupMessage rejects direct chats, WeCom groups, recalled, unsent, and excluded message types", () => {
  assert.equal(isPinnableGroupMessage({ ...groupBase, threadId: "sim_mei" }), false);
  assert.equal(isPinnableGroupMessage({ ...groupBase, threadId: "room_1@im.chatroom" }), false);
  assert.equal(isPinnableGroupMessage({ ...groupBase, recall: { recalledAt: "1700000100" } }), false);
  assert.equal(isPinnableGroupMessage({ ...groupBase, serverId: null }), false);
  assert.equal(isPinnableGroupMessage({ ...groupBase, serverId: "0" }), false);
  assert.equal(isPinnableGroupMessage({ ...groupBase, body: "" }), false);
  assert.equal(isPinnableGroupMessage({ ...groupBase, type: WECHAT_MESSAGE_TYPE.SYSTEM_MIN }), false);
  assert.equal(isPinnableGroupMessage({ ...groupBase, type: WECHAT_MESSAGE_TYPE.CUSTOMER_SUPPORT_CARD, body: null }), false);
  assert.equal(
    isPinnableGroupMessage({
      ...groupBase,
      type: WECHAT_MESSAGE_TYPE.CONTACT_CARD,
      body: null,
      summary: { kind: "contact_card", cardKind: "personal", nickname: "Mei" },
    }),
    false,
  );
  for (const subtype of [
    WECHAT_APP_SUBTYPE.TRANSFER,
    WECHAT_APP_SUBTYPE.TRANSFER_VARIANT,
    WECHAT_APP_SUBTYPE.RED_PACKET,
    WECHAT_APP_SUBTYPE.RELATIVE_CARD,
    WECHAT_APP_SUBTYPE.FILE_UPLOAD_NOTICE,
    WECHAT_APP_SUBTYPE.FILE_UPLOAD_NOTICE_VARIANT,
  ]) {
    assert.equal(isPinnableGroupMessage({ ...groupBase, type: WECHAT_MESSAGE_TYPE.APP, appMessageType: subtype, body: null }), false);
  }
});
