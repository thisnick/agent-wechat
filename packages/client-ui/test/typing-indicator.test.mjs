import test from "node:test";
import assert from "node:assert/strict";
import { TYPING_IDLE_STOP_MS, TYPING_REFRESH_INTERVAL_MS, TypingIndicatorController, isTypingSupportedThread } from "../src/use-typing-indicator.ts";

function fakeClock() {
  let now = 1_000;
  let nextId = 1;
  const timers = new Map();
  return {
    now: () => now,
    setTimeout(fn, delay) {
      const id = nextId++;
      timers.set(id, { fn, at: now + delay });
      return id;
    },
    clearTimeout(id) {
      timers.delete(id);
    },
    advance(ms) {
      now += ms;
      for (const [id, entry] of [...timers.entries()]) {
        if (entry.at <= now) {
          timers.delete(id);
          entry.fn();
        }
      }
    },
    pendingCount() {
      return timers.size;
    },
  };
}

test("isTypingSupportedThread admits only 1:1 personal contacts", () => {
  assert.equal(isTypingSupportedThread("wxid_alice_001", "wxid_self"), true);
  assert.equal(isTypingSupportedThread("sim_mei", "sim_self"), true);
  assert.equal(isTypingSupportedThread("", "wxid_self"), false);
  assert.equal(isTypingSupportedThread(null, "wxid_self"), false);
  assert.equal(isTypingSupportedThread("wxid_self", "wxid_self"), false);
  assert.equal(isTypingSupportedThread("12345@chatroom", "wxid_self"), false);
  assert.equal(isTypingSupportedThread("12345@openim", "wxid_self"), false);
  assert.equal(isTypingSupportedThread("12345@kefu.openim", "wxid_self"), false);
  assert.equal(isTypingSupportedThread("gh_official_001", "wxid_self"), false);
  assert.equal(isTypingSupportedThread("filehelper", "wxid_self"), false);
  assert.equal(isTypingSupportedThread("weixin", "wxid_self"), false);
  assert.equal(isTypingSupportedThread("bad\npeer", "wxid_self"), false);
});

test("TypingIndicatorController starts, throttles refreshes, stops on idle and clears on empty", () => {
  const calls = [];
  const clock = fakeClock();
  const ctrl = new TypingIndicatorController(
    {
      setThreadTyping: async (account, threadId, active, options) => {
        calls.push({ account, threadId, active, options });
        return { threadId, active, mode: "typing", delivered: true, status: "sent" };
      },
    },
    clock,
  );

  ctrl.updateContext({ account: "acc1", threadId: "wxid_peer", ownUsername: "wxid_self", enabled: true });

  // First keystroke starts typing immediately.
  ctrl.onDraftInput("h");
  assert.deepEqual(calls, [{ account: "acc1", threadId: "wxid_peer", active: true, options: undefined }]);

  // Further edits within the refresh interval do not send duplicate frames.
  clock.advance(2_000);
  ctrl.onDraftInput("he");
  clock.advance(2_999);
  ctrl.onDraftInput("hel");
  assert.equal(calls.length, 1);

  // An edit at or after the refresh interval sends a refresh.
  clock.advance(1);
  ctrl.onDraftInput("hell");
  assert.equal(calls.length, 2);
  assert.equal(calls[1].active, true);

  // Idle expiry sends an explicit stop frame.
  clock.advance(TYPING_IDLE_STOP_MS);
  assert.equal(calls.length, 3);
  assert.deepEqual(calls[2], { account: "acc1", threadId: "wxid_peer", active: false, options: undefined });
  assert.equal(clock.pendingCount(), 0);

  // Clearing the input stops immediately when active.
  ctrl.onDraftInput("again");
  assert.equal(calls.length, 4);
  assert.equal(calls[3].active, true);
  ctrl.onDraftInput("   ");
  assert.equal(calls.length, 5);
  assert.equal(calls[4].active, false);
  // Repeated empty input while inactive sends nothing extra.
  ctrl.onDraftInput("");
  assert.equal(calls.length, 5);
});

test("TypingIndicatorController clears on thread switch, disable, attachment send, and skips text send stop", () => {
  const calls = [];
  const clock = fakeClock();
  const ctrl = new TypingIndicatorController(
    {
      setThreadTyping: async (account, threadId, active) => {
        calls.push({ account, threadId, active });
        return { threadId, active, mode: "typing", delivered: true, status: "sent" };
      },
    },
    clock,
  );

  ctrl.updateContext({ account: "acc1", threadId: "wxid_a", ownUsername: "wxid_self", enabled: true });
  ctrl.onDraftInput("hello");
  assert.deepEqual(calls, [{ account: "acc1", threadId: "wxid_a", active: true }]);

  // Switching thread clears the previous peer.
  ctrl.updateContext({ account: "acc1", threadId: "wxid_b", ownUsername: "wxid_self", enabled: true });
  assert.deepEqual(calls, [
    { account: "acc1", threadId: "wxid_a", active: true },
    { account: "acc1", threadId: "wxid_a", active: false },
  ]);

  // Text send resets local active state so subsequent empty-draft reset does not emit a redundant stop.
  ctrl.onDraftInput("message");
  ctrl.onMessageSent({ sentText: true });
  ctrl.onDraftInput("");
  assert.equal(calls.length, 3);
  assert.equal(clock.pendingCount(), 0);

  // Non-text send (e.g. attachment while draft active) explicitly clears typing.
  ctrl.onDraftInput("note");
  ctrl.onMessageSent({ sentText: false });
  assert.deepEqual(calls[4], { account: "acc1", threadId: "wxid_b", active: false });

  // Disabling (e.g. disconnect) while active stops cleanly.
  ctrl.onDraftInput("offline soon");
  ctrl.updateContext({ account: "acc1", threadId: "wxid_b", ownUsername: "wxid_self", enabled: false });
  assert.deepEqual(calls[6], { account: "acc1", threadId: "wxid_b", active: false });
});

test("TypingIndicatorController skips unsupported threads and swallows client errors", async () => {
  const calls = [];
  const clock = fakeClock();
  const ctrl = new TypingIndicatorController(
    {
      setThreadTyping: async (account, threadId, active) => {
        calls.push({ account, threadId, active });
        throw new Error("network down");
      },
    },
    clock,
  );

  // Group chat and capability-disabled accounts never call setThreadTyping.
  ctrl.updateContext({ account: "acc1", threadId: "room@chatroom", ownUsername: "wxid_self", enabled: true });
  ctrl.onDraftInput("hi group");
  ctrl.updateContext({ account: "acc1", threadId: "wxid_peer", ownUsername: "wxid_self", enabled: false });
  ctrl.onDraftInput("hi disabled");
  assert.equal(calls.length, 0);

  // Errors from a supported thread are swallowed without throwing.
  ctrl.updateContext({ account: "acc1", threadId: "wxid_peer", ownUsername: "wxid_self", enabled: true });
  assert.doesNotThrow(() => ctrl.onDraftInput("hi peer"));
  clock.advance(TYPING_REFRESH_INTERVAL_MS);
  assert.doesNotThrow(() => ctrl.dispose());
  await Promise.resolve();
  assert.equal(calls.length, 2);
});
