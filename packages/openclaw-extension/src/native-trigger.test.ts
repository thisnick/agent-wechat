import test from "node:test";
import assert from "node:assert/strict";
import type { NativeMessage } from "@agent-wechat/shared";
import { nativeTriggerEligible } from "./native-trigger.ts";

test("a ClawBot's message never starts a turn, whatever the sender policy", () => {
  const message = { threadId: "alice", senderId: "alice", direction: "incoming", type: 1, body: "hi" } as NativeMessage;
  assert.equal(nativeTriggerEligible(message), true);
  assert.equal(nativeTriggerEligible({ ...message, threadId: "bot@weclaw", senderId: "bot@weclaw" }), false);
});
