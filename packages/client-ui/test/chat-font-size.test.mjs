import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const HERE = dirname(fileURLToPath(import.meta.url));
const SRC_ROOT = resolve(HERE, "../src");

const storageListeners = new Set();
const prevAdd = globalThis.addEventListener;
const prevRemove = globalThis.removeEventListener;
const prevStorage = globalThis.localStorage;
const prevDocument = globalThis.document;

const storageMap = new Map();
const fakeAttrs = new Map();
globalThis.addEventListener = (type, fn) => {
  if (type === "storage") storageListeners.add(fn);
};
globalThis.removeEventListener = (type, fn) => {
  if (type === "storage") storageListeners.delete(fn);
};
globalThis.localStorage = {
  getItem: (key) => storageMap.get(String(key)) ?? null,
  setItem: (key, value) => {
    storageMap.set(String(key), String(value));
  },
  removeItem: (key) => {
    storageMap.delete(String(key));
  },
  clear: () => storageMap.clear(),
};
globalThis.document = {
  documentElement: {
    setAttribute: (name, value) => fakeAttrs.set(name, String(value)),
    removeAttribute: (name) => fakeAttrs.delete(name),
    getAttribute: (name) => fakeAttrs.get(name) ?? null,
  },
};

const {
  CHAT_FONT_SIZES,
  CHAT_FONT_SIZE_PX,
  CHAT_FONT_SIZE_STORAGE_KEY,
  DEFAULT_CHAT_FONT_SIZE,
  DEFAULT_CHAT_FONT_SIZE_INDEX,
  chatFontSizeAt,
  chatFontSizeIndex,
  currentChatFontSize,
  parseChatFontSize,
  setChatFontSize,
  subscribeChatFontSize,
} = await import("../src/chat-font-size.ts");

test.after(() => {
  if (prevAdd === undefined) delete globalThis.addEventListener;
  else globalThis.addEventListener = prevAdd;
  if (prevRemove === undefined) delete globalThis.removeEventListener;
  else globalThis.removeEventListener = prevRemove;
  if (prevStorage === undefined) delete globalThis.localStorage;
  else globalThis.localStorage = prevStorage;
  if (prevDocument === undefined) delete globalThis.document;
  else globalThis.document = prevDocument;
});

test("defaults preserve 13px unchanged and parse/clamp safely", () => {
  assert.equal(DEFAULT_CHAT_FONT_SIZE, "default");
  assert.equal(DEFAULT_CHAT_FONT_SIZE_INDEX, 1);
  assert.equal(CHAT_FONT_SIZE_PX[DEFAULT_CHAT_FONT_SIZE], 13);
  assert.equal(currentChatFontSize(), "default");
  assert.equal(fakeAttrs.has("data-chat-font-size"), false);

  assert.equal(parseChatFontSize("large"), "large");
  assert.equal(parseChatFontSize("xxlarge"), "xxlarge");
  assert.equal(parseChatFontSize("giant"), null);
  assert.equal(parseChatFontSize(""), null);
  assert.equal(parseChatFontSize(null), null);

  assert.equal(chatFontSizeIndex("small"), 0);
  assert.equal(chatFontSizeIndex("xxlarge"), 5);
  assert.equal(chatFontSizeAt(-5), "small");
  assert.equal(chatFontSizeAt(99), "xxlarge");
  assert.equal(chatFontSizeAt(Number.NaN), "default");
  assert.equal(chatFontSizeAt(3.4), "large");
});

test("setChatFontSize persists, updates documentElement dataset, notifies subscribers, and resets cleanly", () => {
  const seen = [];
  const unsubscribe = subscribeChatFontSize(() => seen.push(currentChatFontSize()));
  try {
    setChatFontSize("large");
    assert.equal(currentChatFontSize(), "large");
    assert.equal(storageMap.get(CHAT_FONT_SIZE_STORAGE_KEY), "large");
    assert.equal(fakeAttrs.get("data-chat-font-size"), "large");

    // Repeating the same value does not re-notify listeners.
    setChatFontSize("large");
    assert.deepEqual(seen, ["large"]);

    // Resetting to default removes the storage key and dataset attribute.
    setChatFontSize("default");
    assert.equal(currentChatFontSize(), "default");
    assert.equal(storageMap.has(CHAT_FONT_SIZE_STORAGE_KEY), false);
    assert.equal(fakeAttrs.has("data-chat-font-size"), false);
    assert.deepEqual(seen, ["large", "default"]);

    unsubscribe();
    setChatFontSize("small");
    assert.deepEqual(seen, ["large", "default"]);
  } finally {
    unsubscribe();
    setChatFontSize("default");
  }
});

test("cross-tab storage events synchronize state, ignore unrelated keys, and handle invalid values", () => {
  const seen = [];
  const unsubscribe = subscribeChatFontSize(() => seen.push(currentChatFontSize()));
  const emitStorage = (key, newValue) => {
    for (const fn of storageListeners) fn({ key, newValue });
  };
  try {
    emitStorage("agentwechat-theme", "dark");
    assert.deepEqual(seen, []);
    assert.equal(currentChatFontSize(), "default");

    emitStorage(CHAT_FONT_SIZE_STORAGE_KEY, "xlarge");
    assert.equal(currentChatFontSize(), "xlarge");
    assert.equal(fakeAttrs.get("data-chat-font-size"), "xlarge");

    emitStorage(CHAT_FONT_SIZE_STORAGE_KEY, "invalid-value");
    assert.equal(currentChatFontSize(), "default");
    assert.equal(fakeAttrs.has("data-chat-font-size"), false);

    storageMap.set(CHAT_FONT_SIZE_STORAGE_KEY, "medium");
    emitStorage(null, null);
    assert.equal(currentChatFontSize(), "medium");
    assert.deepEqual(seen, ["xlarge", "default", "medium"]);
  } finally {
    unsubscribe();
    storageMap.clear();
    setChatFontSize("default");
  }
});

test("throwing localStorage still updates in-memory state and DOM without throwing", () => {
  const workingStorage = globalThis.localStorage;
  globalThis.localStorage = {
    getItem() {
      throw new Error("storage blocked");
    },
    setItem() {
      throw new Error("storage blocked");
    },
    removeItem() {
      throw new Error("storage blocked");
    },
  };
  try {
    setChatFontSize("xxlarge");
    assert.equal(currentChatFontSize(), "xxlarge");
    assert.equal(fakeAttrs.get("data-chat-font-size"), "xxlarge");
    setChatFontSize("default");
    assert.equal(currentChatFontSize(), "default");
    assert.equal(fakeAttrs.has("data-chat-font-size"), false);
  } finally {
    globalThis.localStorage = workingStorage;
  }
});

test("Guardrail: chat-font-size.css defines every non-default preset and scopes chat card overrides inside .messages", () => {
  const css = readFileSync(resolve(SRC_ROOT, "chat-font-size.css"), "utf8");
  assert.match(css, /:root\s*\{[^}]*--chat-font-size:\s*13px;[^}]*--chat-line-height:\s*1\.65;/s);
  assert.match(css, /--chat-bubble-max:\s*470px;/);
  for (const level of CHAT_FONT_SIZES) {
    if (level === DEFAULT_CHAT_FONT_SIZE) continue;
    assert.match(
      css,
      new RegExp(`:root\\[data-chat-font-size="${level}"\\]\\s*\\{[^}]*--chat-font-size:\\s*${CHAT_FONT_SIZE_PX[level]}px;`, "s"),
      `chat-font-size.css must define preset ${level} at ${CHAT_FONT_SIZE_PX[level]}px`,
    );
  }
  assert.match(css, /\.messages\s+\.bubble:not\(\.summary-card\):not\(\.channels-video-card\)/);
  assert.match(css, /\.messages\s+\.shared-link-copy\s+strong/);
  assert.match(css, /\.messages\s+\.summary-card-title/);
  assert.match(css, /\.composer\s+textarea/);
  assert.match(css, /@media\s*\(max-width:\s*720px\)/);
});

test("Guardrail: font-size-setting.css reserves reset-button height on the header row", () => {
  const css = readFileSync(resolve(SRC_ROOT, "font-size-setting.css"), "utf8");
  assert.match(css, /\.font-size-head\s*\{[^}]*min-height:\s*24px;/s);
  assert.match(css, /\.font-size-meta\s*\{[^}]*min-height:\s*24px;/s);
  assert.match(css, /@media\s*\(pointer:\s*coarse\)\s*\{[^}]*\.font-size-head,\s*\.font-size-meta\s*\{[^}]*min-height:\s*32px;/s);
});
