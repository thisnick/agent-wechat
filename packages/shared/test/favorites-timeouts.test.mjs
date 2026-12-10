import assert from "node:assert/strict";
import test from "node:test";
import { NativeWeChatClient } from "../src/native-client.ts";

const options = { baseUrl: "http://127.0.0.1:6174", token: "fixture-secret" };

test("addFavorite and editFavoriteNote use mediaTimeoutMs while other favorite mutations use timeoutMs", async () => {
  const timeouts = [];
  const originalTimeout = AbortSignal.timeout;
  AbortSignal.timeout = (ms) => {
    timeouts.push(ms);
    return originalTimeout(ms);
  };
  try {
    const client = new NativeWeChatClient({
      ...options,
      timeoutMs: 30_000,
      mediaTimeoutMs: 3_600_000,
      fetch: async () => Response.json({ outcome: "applied", id: 7 }),
    });
    await client.addFavorite("a", { note: { text: "hello" } });
    await client.editFavoriteNote("a", 7, { text: "updated" });
    await client.deleteFavorite("a", 7);
    assert.deepEqual(timeouts, [3_600_000, 3_600_000, 30_000]);

    timeouts.length = 0;
    const largerDefault = new NativeWeChatClient({
      ...options,
      timeoutMs: 120_000,
      mediaTimeoutMs: 60_000,
      fetch: async () => Response.json({ outcome: "applied", id: 7 }),
    });
    await largerDefault.addFavorite("a", { messageId: "m1" });
    await largerDefault.editFavoriteNote("a", 7, "updated");
    assert.deepEqual(timeouts, [120_000, 120_000]);
  } finally {
    AbortSignal.timeout = originalTimeout;
  }
});
