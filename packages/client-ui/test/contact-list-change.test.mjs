import test from "node:test";
import assert from "node:assert/strict";
import { isContactListChange } from "../src/session.ts";

const event = (data, kind = "contact.updated") => ({ cursor: "1", kind, data, createdAt: "2026-01-01T00:00:00Z" });

test("contact sync records and chat mutes are chat-list changes, contact edits are not", () => {
  assert.ok(isContactListChange(event({ contactId: "peer", origin: "live", source: "remote_sync" })));
  assert.ok(isContactListChange(event({ contactId: "peer", operationId: "op", action: "mute", origin: "native_mutation" })));
  assert.ok(!isContactListChange(event({ contactId: "peer", operationId: "op", action: "update_remark", requestId: null })));
  assert.ok(!isContactListChange(event({ contactId: "peer", origin: "live", relationship: "removed" })));
  assert.ok(!isContactListChange(event({ requestId: "request", source: "remote_sync" }, "friend_request.updated")));
});
