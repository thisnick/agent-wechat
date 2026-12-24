import test from "node:test";
import assert from "node:assert/strict";
import { NativeWeChatClient } from "../src/native-client.ts";

const options = { baseUrl: "http://127.0.0.1:6174", token: "fixture-secret" };

test("group remark and save-to-contacts send no key, publishing an announcement requires one, and the QR code keeps its URL", async () => {
  const calls = [];
  const client = new NativeWeChatClient({
    ...options,
    fetch: async (url, init) => {
      const path = new URL(url).pathname;
      if (path.endsWith("/qr-code"))
        return new Response(new Uint8Array([0x89, 0x50]), { headers: { "content-type": "image/png", "x-qr-code-url": "https://weixin.qq.com/g/synthetic" } });
      const body = JSON.parse(init.body);
      calls.push({ path, method: init.method, key: init.headers.get("Idempotency-Key"), body });
      const action = path.endsWith("/announcement") ? "set_announcement" : "remark" in body ? "remark" : "save_to_contacts";
      return Response.json({ id: "operation", accountId: "a", kind: "group_mutation", state: "queued", result: { action, targetId: "room@chatroom" } });
    },
  });
  await client.setGroupRemark("a", "room@chatroom", "");
  await client.setGroupSavedToContacts("a", "room@chatroom", false);
  await client.publishGroupAnnouncement("a", "room@chatroom", "Hike on Saturday", "announce-key");
  await assert.rejects(client.publishGroupAnnouncement("a", "room@chatroom", "Again", undefined), /idempotency key/);
  assert.throws(() => client.setGroupSavedToContacts("a", "room@chatroom", "yes"), /boolean/);
  assert.deepEqual(calls, [
    { path: "/v1/accounts/a/groups/room%40chatroom", method: "PATCH", key: null, body: { remark: "" } },
    { path: "/v1/accounts/a/groups/room%40chatroom", method: "PATCH", key: null, body: { savedToContacts: false } },
    { path: "/v1/accounts/a/groups/room%40chatroom/announcement", method: "PUT", key: "announce-key", body: { text: "Hike on Saturday" } },
  ]);
  const qr = await client.groupQrCode("a", "room@chatroom");
  assert.deepEqual([...qr.bytes], [0x89, 0x50]);
  assert.equal(qr.contentType, "image/png");
  assert.equal(qr.url, "https://weixin.qq.com/g/synthetic");
});

test("administrators and join approval name their change and send no key", async () => {
  const calls = [];
  const client = new NativeWeChatClient({
    ...options,
    fetch: async (url, init) => {
      calls.push([init.method, new URL(url).pathname, init.headers.get("Idempotency-Key"), init.body && JSON.parse(init.body)]);
      return Response.json({});
    },
  });
  await client.addGroupAdministrator("a", "room@chatroom", "peer");
  await client.removeGroupAdministrator("a", "room@chatroom", "peer");
  await client.setGroupJoinApproval("a", "room@chatroom", false);
  assert.throws(() => client.setGroupJoinApproval("a", "room@chatroom", "on"), /boolean/);
  const path = "/v1/accounts/a/groups/room%40chatroom";
  assert.deepEqual(calls, [
    ["PUT", `${path}/administrators/peer`, null, undefined],
    ["DELETE", `${path}/administrators/peer`, null, undefined],
    ["PUT", `${path}/join-approval`, null, { required: false }],
  ]);
});

test("group pins are read, added by message and removed by pin ID without a key", async () => {
  const calls = [];
  const client = new NativeWeChatClient({
    ...options,
    fetch: async (url, init) => {
      calls.push([init.method ?? "GET", new URL(url).pathname, init.headers.get("Idempotency-Key"), init.body && JSON.parse(init.body)]);
      return Response.json({ items: [] });
    },
  });
  await client.groupPins("a", "room@chatroom");
  await client.pinGroupMessage("a", "room@chatroom", "msg_1");
  await client.pinGroupMessage("a", "room@chatroom", "msg_1", { replaceEarliest: true });
  await client.unpinGroupMessage("a", "room@chatroom", 4);
  assert.throws(() => client.unpinGroupMessage("a", "room@chatroom", "msg_1"), /integer/);
  const path = "/v1/accounts/a/groups/room%40chatroom/pins";
  assert.deepEqual(calls, [
    ["GET", path, null, undefined],
    ["POST", path, null, { messageId: "msg_1" }],
    ["POST", path, null, { messageId: "msg_1", replaceEarliest: true }],
    ["DELETE", `${path}/4`, null, undefined],
  ]);
});

test("a full group's error has the pin another one would replace", async () => {
  const pin = { id: 4, messageId: null, serverId: "900", messageType: 1, summary: "hello", senderId: null, pinnedById: "ada" };
  const client = new NativeWeChatClient({
    ...options,
    fetch: async () => Response.json({ error: { code: "group_pin_limit_reached", pin } }, { status: 409 }),
  });
  await assert.rejects(client.pinGroupMessage("a", "room@chatroom", "msg_1"), (error) => {
    assert.equal(error.code, "group_pin_limit_reached");
    assert.deepEqual(error.pin, pin);
    return true;
  });
});
