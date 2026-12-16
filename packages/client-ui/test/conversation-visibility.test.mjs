import assert from "node:assert/strict";
import test from "node:test";
import { isConversationVisible, useConversationVisible } from "../src/conversation-visibility.ts";
import { mountHook } from "./fixtures/react-dom-harness.mjs";

test("isConversationVisible combines section, narrow viewport, mobile thread, and call-stage split state", () => {
  assert.equal(
    isConversationVisible(false, {
      inChatsSection: true,
      mobileConversationOpen: false,
      callStageOpen: false,
      callSplitActive: false,
    }),
    true,
  );
  assert.equal(
    isConversationVisible(true, {
      inChatsSection: true,
      mobileConversationOpen: false,
      callStageOpen: false,
      callSplitActive: false,
    }),
    false,
  );
  assert.equal(
    isConversationVisible(true, {
      inChatsSection: true,
      mobileConversationOpen: true,
      callStageOpen: false,
      callSplitActive: false,
    }),
    true,
  );
  assert.equal(
    isConversationVisible(false, {
      inChatsSection: false,
      mobileConversationOpen: true,
      callStageOpen: false,
      callSplitActive: false,
    }),
    false,
  );
  assert.equal(
    isConversationVisible(false, {
      inChatsSection: true,
      mobileConversationOpen: false,
      callStageOpen: true,
      callSplitActive: false,
    }),
    false,
  );
  assert.equal(
    isConversationVisible(false, {
      inChatsSection: true,
      mobileConversationOpen: false,
      callStageOpen: true,
      callSplitActive: true,
    }),
    true,
  );
});

test("useConversationVisible tracks matchMedia changes and cleans up its listener on unmount", async () => {
  const prevMatchMedia = globalThis.matchMedia;
  const listeners = new Set();
  let matches = false;
  const media = {
    get matches() {
      return matches;
    },
    addEventListener(type, fn) {
      if (type === "change") listeners.add(fn);
    },
    removeEventListener(type, fn) {
      if (type === "change") listeners.delete(fn);
    },
  };
  globalThis.matchMedia = () => media;
  const hook = await mountHook(useConversationVisible, {
    inChatsSection: true,
    mobileConversationOpen: false,
    callStageOpen: false,
    callSplitActive: false,
  });
  try {
    assert.equal(hook.current(), true);
    assert.equal(listeners.size, 1);

    await hook.flush(() => {
      matches = true;
      for (const fn of listeners) fn();
    });
    assert.equal(hook.current(), false);

    await hook.rerender({
      inChatsSection: true,
      mobileConversationOpen: true,
      callStageOpen: false,
      callSplitActive: false,
    });
    assert.equal(hook.current(), true);
  } finally {
    await hook.unmount();
    if (prevMatchMedia === undefined) delete globalThis.matchMedia;
    else globalThis.matchMedia = prevMatchMedia;
  }
  assert.equal(listeners.size, 0);
});
