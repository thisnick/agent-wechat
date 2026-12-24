import assert from "node:assert/strict";
import test from "node:test";
import { NativeApiError, NativeWeChatClient } from "../src/native-client.ts";

test("a reminder that may have been set is not called retryable", async () => {
  // The daemon's own answer: a 502 without `retryable` would count as safe to send again.
  const client = new NativeWeChatClient({
    baseUrl: "http://127.0.0.1:6200",
    token: "secret",
    fetch: async () => Response.json({ error: { code: "reminder_uncertain", retryable: false } }, { status: 502 }),
  });
  await assert.rejects(
    client.addMessageReminder("a", { messageId: "m", remindAt: "2026-12-24T09:00:00+08:00" }),
    (error) => error instanceof NativeApiError && error.code === "reminder_uncertain" && error.retryable === false,
  );
});
