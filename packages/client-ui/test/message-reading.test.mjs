import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import ts from "typescript";
import { NativeApiError, WECHAT_APP_SUBTYPE, WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import { ensureFakeDom } from "./fixtures/react-dom-harness.mjs";

registerHooks({
  load(url, context, nextLoad) {
    if (url.endsWith(".css")) {
      return { format: "module", shortCircuit: true, source: "export {};" };
    }
    if (url.endsWith(".tsx")) {
      const sourceText = readFileSync(fileURLToPath(url), "utf8");
      const transpiled = ts.transpileModule(sourceText, {
        fileName: fileURLToPath(url),
        compilerOptions: {
          jsx: ts.JsxEmit.ReactJSX,
          module: ts.ModuleKind.ESNext,
          target: ts.ScriptTarget.ES2022,
        },
      });
      return { format: "module", shortCircuit: true, source: transpiled.outputText };
    }
    return nextLoad(url, context);
  },
});

const {
  canTranscribeMessage,
  canTranslateMessage,
  effectiveTranscript,
  effectiveTranslation,
  MessageReadingStore,
  normalizeTranslationLanguage,
  preferredTranslationLanguage,
  resetPreferredTranslationLanguageForTest,
  setPreferredTranslationLanguage,
  TRANSLATION_LANGUAGES,
  translationLanguageLabel,
} = await import("../src/message-reading.ts");
const { readableError } = await import("../src/readable-error.ts");
const { VoiceTranscriptButton, VoiceTranscriptPanel } = await import("../src/voice-transcript.tsx");
const { MessageTranslationPanel } = await import("../src/message-translation.tsx");
const { MessageActions } = await import("../src/message-actions.tsx");

function walk(node, visit) {
  visit(node);
  for (const child of node.childNodes ?? []) walk(child, visit);
}

function findAll(root, predicate) {
  const results = [];
  walk(root, (node) => {
    if (predicate(node)) results.push(node);
  });
  return results;
}

function textContent(node) {
  if (node.nodeType === 3) return node.nodeValue ?? "";
  if (node.childNodes?.length) return node.childNodes.map(textContent).join("");
  return typeof node._text === "string" ? node._text : "";
}

function clickNode(node) {
  const propsKey = Object.keys(node).find((k) => k.startsWith("__reactProps$"));
  const handler = propsKey ? node[propsKey]?.onClick : undefined;
  assert.equal(typeof handler, "function", "expected React onClick handler on node");
  handler({
    currentTarget: node,
    target: node,
    preventDefault() {},
    stopPropagation() {},
  });
}

function makeMessage(overrides = {}) {
  return {
    id: "msg-1",
    accountId: "alex",
    threadId: "sim_mei",
    senderId: "sim_mei",
    direction: "incoming",
    type: WECHAT_MESSAGE_TYPE.TEXT,
    appMessageType: null,
    body: "你好，明天见",
    createdAt: "2026-12-24T10:00:00Z",
    serverId: "1001",
    quote: null,
    link: null,
    media: [],
    ...overrides,
  };
}

function makeVoiceMessage(overrides = {}) {
  return makeMessage({
    id: "voice-1",
    type: WECHAT_MESSAGE_TYPE.VOICE,
    body: "",
    serverId: "2001",
    ...overrides,
  });
}

test("eligibility predicates match backend voice transcription and translation rules", () => {
  assert.equal(canTranscribeMessage(makeVoiceMessage()), true);
  assert.equal(canTranscribeMessage(makeVoiceMessage({ serverId: null })), false);
  assert.equal(canTranscribeMessage(makeVoiceMessage({ recall: { replacementText: "Message recalled" } })), false);
  assert.equal(canTranscribeMessage(makeMessage()), false);

  assert.equal(canTranslateMessage(makeMessage()), true);
  assert.equal(canTranslateMessage(makeMessage({ body: "   " })), false);
  assert.equal(canTranslateMessage(makeMessage({ recall: { replacementText: "Message recalled" } })), false);
  assert.equal(canTranslateMessage(makeMessage({ type: WECHAT_MESSAGE_TYPE.APP, appMessageType: WECHAT_APP_SUBTYPE.QUOTE_REPLY, body: "Reply text" })), true);
  assert.equal(canTranslateMessage(makeMessage({ type: WECHAT_MESSAGE_TYPE.APP, appMessageType: WECHAT_APP_SUBTYPE.GROUP_NOTE, body: "Group note" })), false);
  assert.equal(canTranslateMessage(makeVoiceMessage()), true);
  assert.equal(canTranslateMessage(makeMessage({ type: WECHAT_MESSAGE_TYPE.IMAGE, body: "" })), false);
});

test("translation language normalization, 18-language catalog, and localStorage preference", () => {
  assert.equal(TRANSLATION_LANGUAGES.length, 18);
  assert.equal(normalizeTranslationLanguage("zh-cn"), "zh_CN");
  assert.equal(normalizeTranslationLanguage("ZH_tw"), "zh_TW");
  assert.equal(normalizeTranslationLanguage("ja"), "ja");
  assert.equal(normalizeTranslationLanguage("unknown"), null);
  assert.equal(translationLanguageLabel("zh_CN"), "简体中文");
  assert.equal(translationLanguageLabel(""), "Translated");

  const backing = new Map();
  const prevStorage = globalThis.localStorage;
  globalThis.localStorage = {
    getItem: (k) => backing.get(k) ?? null,
    setItem: (k, v) => backing.set(k, String(v)),
    removeItem: (k) => backing.delete(k),
  };
  try {
    resetPreferredTranslationLanguageForTest();
    assert.equal(preferredTranslationLanguage(), "en");
    setPreferredTranslationLanguage("ja");
    assert.equal(preferredTranslationLanguage(), "ja");
    assert.equal(backing.get("agentwechat-translate-to"), "ja");
    resetPreferredTranslationLanguageForTest();
    assert.equal(preferredTranslationLanguage(), "ja");
  } finally {
    globalThis.localStorage = prevStorage;
    resetPreferredTranslationLanguageForTest();
  }
});

test("MessageReadingStore transcribes voice notes, handles no-speech, error retry, and local Hide/Show", async () => {
  let transcribeCalls = 0;
  const patched = [];
  let mode = "error";
  const store = new MessageReadingStore(
    {
      async transcribeMessage() {
        transcribeCalls += 1;
        if (mode === "error") throw new NativeApiError(502, "voice_transcription_failed", true);
        if (mode === "nospeech") return { provider: "wechat", status: "failed", text: "" };
        return { provider: "wechat", status: "done", text: "See you at six" };
      },
      async translateMessage() {
        throw new Error("unexpected");
      },
      async clearMessageTranslation() {
        throw new Error("unexpected");
      },
    },
    {
      onTranscript(account, id, transcript) {
        patched.push({ account, id, transcript });
      },
    },
  );

  const voice = makeVoiceMessage();
  await store.transcribe(voice);
  assert.equal(transcribeCalls, 1);
  assert.equal(store.entry("alex", "voice-1").transcriptRetryable, true);
  assert.match(store.entry("alex", "voice-1").transcriptError, /transcribe/i);

  mode = "nospeech";
  await store.transcribe(voice);
  assert.equal(transcribeCalls, 2);
  assert.equal(store.entry("alex", "voice-1").transcriptError, "");
  assert.equal(store.entry("alex", "voice-1").transcriptOverride?.status, "failed");

  mode = "done";
  await store.transcribe(voice);
  assert.equal(transcribeCalls, 3);
  assert.equal(store.entry("alex", "voice-1").transcriptOverride?.text, "See you at six");
  assert.equal(patched.length, 2);

  store.hideTranscript(voice);
  assert.equal(store.entry("alex", "voice-1").transcriptHidden, true);
  store.showTranscript(voice);
  assert.equal(store.entry("alex", "voice-1").transcriptHidden, false);
  assert.equal(transcribeCalls, 3);
  store.close();
});

test("MessageReadingStore translates, supersedes in-flight language switch, preserves saved translation on error, and chains voice transcribe+translate", async () => {
  const resolvers = [];
  const translatedTo = [];
  const cleared = [];
  const patchedTranslations = [];
  let voiceMode = "done";
  const store = new MessageReadingStore(
    {
      async transcribeMessage() {
        if (voiceMode === "nospeech") return { provider: "wechat", status: "failed", text: "" };
        return { provider: "wechat", status: "done", text: "明天见" };
      },
      translateMessage(_account, _id, to, signal) {
        translatedTo.push(to);
        return new Promise((resolve, reject) => {
          signal?.addEventListener("abort", () => reject(new DOMException("Aborted", "AbortError")));
          resolvers.push({ to, resolve, reject });
        });
      },
      async clearMessageTranslation(_account, id) {
        cleared.push(id);
        return { messageId: id };
      },
    },
    {
      onTranslation(account, id, translation) {
        patchedTranslations.push({ account, id, translation });
      },
    },
  );

  const msg = makeMessage();
  const first = store.translate(msg, "en", false);
  const second = store.translate(msg, "ja", false);
  assert.deepEqual(translatedTo, ["en", "ja"]);
  resolvers[1].resolve({ provider: "wechat", text: "こんにちは", to: "ja" });
  await Promise.all([first, second]);
  assert.equal(store.entry("alex", "msg-1").translationOverride?.text, "こんにちは");

  // Failed language switch keeps existing saved translation intact.
  const third = store.translate(msg, "fr", false);
  resolvers[2].reject(new NativeApiError(409, "translation_not_needed", false));
  await third;
  assert.equal(store.entry("alex", "msg-1").translationOverride?.text, "こんにちは");
  assert.equal(store.entry("alex", "msg-1").translationNotice?.kind, "not_needed");

  // Clear removes it.
  await store.clearTranslation(msg);
  assert.deepEqual(cleared, ["msg-1"]);
  assert.equal(store.entry("alex", "msg-1").translationOverride, null);
  assert.equal(patchedTranslations.at(-1)?.translation, undefined);

  // Untranscribed voice note prompts before translating, then chains transcribe -> translate.
  const voice = makeVoiceMessage();
  await store.requestTranslate(voice, "en");
  assert.equal(store.entry("alex", "voice-1").needsTranscriptForTranslation, "en");
  assert.equal(translatedTo.length, 3);

  const chainPromise = store.transcribeAndTranslate(voice, "en");
  await new Promise((r) => setTimeout(r, 0));
  resolvers[3].resolve({ provider: "wechat", text: "See you tomorrow", to: "en" });
  await chainPromise;
  assert.equal(store.entry("alex", "voice-1").transcriptOverride?.text, "明天见");
  assert.equal(store.entry("alex", "voice-1").translationOverride?.text, "See you tomorrow");

  // No-speech voice note stops before calling translate.
  voiceMode = "nospeech";
  const silentVoice = makeVoiceMessage({ id: "voice-2", serverId: "2002" });
  await store.transcribeAndTranslate(silentVoice, "en");
  assert.equal(translatedTo.length, 4);
  assert.equal(store.entry("alex", "voice-2").transcriptOverride?.status, "failed");
  store.close();
});

test("Voice note renders only one speech-to-text control (the inline Text button) and MessageTranslationPanel switches language & clears", async () => {
  const doc = ensureFakeDom();
  if (!doc.createElementNS) doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  const prevWinAdd = globalThis.window.addEventListener;
  const prevWinRem = globalThis.window.removeEventListener;
  const prevDocAdd = doc.addEventListener;
  const prevDocRem = doc.removeEventListener;
  const listeners = new Map();
  const add = (type, fn) => {
    const set = listeners.get(type) ?? new Set();
    set.add(fn);
    listeners.set(type, set);
  };
  const rem = (type, fn) => {
    listeners.get(type)?.delete(fn);
  };
  globalThis.window.addEventListener = add;
  globalThis.window.removeEventListener = rem;
  doc.addEventListener = add;
  doc.removeEventListener = rem;
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);
  const translatedLangs = [];
  let clearCalls = 0;

  const store = new MessageReadingStore({
    async transcribeMessage() {
      return { provider: "wechat", status: "done", text: "Hello from voice" };
    },
    async translateMessage(_account, _id, to) {
      translatedLangs.push(to);
      return { provider: "wechat", text: to === "ja" ? "こんにちは" : "Hello", to };
    },
    async clearMessageTranslation(_account, id) {
      clearCalls += 1;
      return { messageId: id };
    },
  });
  const connection = {
    messageReading: store,
    session: {
      snapshot: () => ({ capabilities: { stickers: false } }),
    },
  };
  const voice = makeVoiceMessage();
  const textMsg = makeMessage({ translation: { provider: "wechat", text: "Hello, see you tomorrow", to: "en" } });

  try {
    await act(async () => {
      root.render(
        createElement(
          "div",
          null,
          createElement(MessageActions, { message: voice, connection }),
          createElement(VoiceTranscriptButton, { message: voice, connection }),
          createElement(VoiceTranscriptPanel, { message: voice, connection }),
          createElement(MessageTranslationPanel, { message: textMsg, connection }),
        ),
      );
    });

    const buttons = findAll(container, (n) => n.tagName === "BUTTON");
    const transcribeButtons = buttons.filter((btn) => {
      const label = `${btn.getAttribute("aria-label") ?? ""} ${textContent(btn)}`.toLowerCase();
      return label.includes("convert voice note") || label.includes("convert to text") || textContent(btn).trim() === "Text";
    });
    assert.equal(transcribeButtons.length, 1, "expected exactly one speech-to-text control (the Text button on the voice note)");
    assert.equal(textContent(transcribeButtons[0]).trim(), "Text");

    await act(async () => {
      clickNode(transcribeButtons[0]);
      await new Promise((r) => setTimeout(r, 0));
    });
    assert.match(textContent(container), /Hello from voice/);

    const hideBtn = findAll(container, (n) => n.tagName === "BUTTON" && textContent(n).trim() === "Hide")[0];
    assert.ok(hideBtn);
    await act(async () => {
      clickNode(hideBtn);
    });
    assert.doesNotMatch(textContent(container), /Hello from voice/);
    const showBtn = findAll(container, (n) => n.tagName === "BUTTON" && textContent(n).trim() === "Show text")[0];
    assert.ok(showBtn);

    // Language switcher opens menu and switches target language to Japanese.
    const langBtn = findAll(container, (n) => n.tagName === "BUTTON" && (n.getAttribute("aria-label") ?? "").startsWith("Translation language:"))[0];
    assert.ok(langBtn);
    await act(async () => {
      clickNode(langBtn);
    });
    const jaOption = findAll(container, (n) => n.tagName === "BUTTON" && textContent(n).trim() === "日本語")[0];
    assert.ok(jaOption);
    await act(async () => {
      clickNode(jaOption);
      await new Promise((r) => setTimeout(r, 0));
    });
    assert.deepEqual(translatedLangs, ["ja"]);
    assert.match(textContent(container), /こんにちは/);

    const clearBtn = findAll(container, (n) => n.tagName === "BUTTON" && textContent(n).trim() === "Clear")[0];
    assert.ok(clearBtn);
    await act(async () => {
      clickNode(clearBtn);
      await new Promise((r) => setTimeout(r, 0));
    });
    assert.equal(clearCalls, 1);
    assert.doesNotMatch(textContent(container), /こんにちは/);
  } finally {
    store.close();
    await act(async () => {
      root.unmount();
    });
    container.parentNode?.removeChild(container);
    globalThis.window.addEventListener = prevWinAdd;
    globalThis.window.removeEventListener = prevWinRem;
    doc.addEventListener = prevDocAdd;
    doc.removeEventListener = prevDocRem;
    resetPreferredTranslationLanguageForTest();
  }
});

test("MessageReadingStore fences clearTranslation against concurrent translate, recall, sign-out, non-retryable errors, and server refresh", async () => {
  let resolveClear;
  let clearMode = "resolve";
  const patched = [];
  const store = new MessageReadingStore(
    {
      async transcribeMessage() {
        return { provider: "wechat", status: "done", text: "Voice text" };
      },
      async translateMessage(_account, _id, to) {
        if (to === "de") throw new NativeApiError(403, "forbidden", false);
        if (to === "fr") throw new NativeApiError(409, "voice_transcript_required", false);
        return { provider: "wechat", text: `Translated ${to}`, to };
      },
      clearMessageTranslation() {
        return new Promise((resolve, reject) => {
          resolveClear = () => (clearMode === "reject" ? reject(new NativeApiError(502, "translation_failed", true)) : resolve({ messageId: "msg-1" }));
        });
      },
    },
    {
      onTranslation(_account, id, translation) {
        patched.push({ id, translation });
      },
    },
  );

  // Non-retryable permission error and readableError mappings for voice audio / encoder errors.
  const msg = makeMessage({ translation: { provider: "wechat", text: "Old", to: "en" } });
  await store.translate(msg, "de", false);
  assert.equal(store.entry("alex", "msg-1").translationNotice?.retryable, false);
  assert.match(readableError(new NativeApiError(409, "voice_audio_unavailable", false)), /audio/i);
  assert.match(readableError(new NativeApiError(503, "media_encoder_unavailable", true)), /conversion/i);

  // Backend voice_transcript_required transitions into prompt, and transcribing via Text clears it.
  const voice = makeVoiceMessage();
  await store.translate(voice, "fr", false);
  assert.equal(store.entry("alex", "voice-1").needsTranscriptForTranslation, "fr");
  await store.transcribe(voice);
  assert.equal(store.entry("alex", "voice-1").needsTranscriptForTranslation, null);
  assert.equal(effectiveTranscript(voice, store.entry("alex", "voice-1"))?.text, "Voice text");

  // Concurrent translate supersedes in-flight clearTranslation so late DELETE cannot wipe out the new result.
  const clearPromise = store.clearTranslation(msg);
  await store.translate(msg, "ja", false);
  resolveClear();
  await clearPromise;
  assert.equal(effectiveTranslation(msg, store.entry("alex", "msg-1"))?.text, "Translated ja");

  // Failed clearTranslation reports an error and preserves the saved translation.
  clearMode = "reject";
  const failedClear = store.clearTranslation(msg);
  resolveClear();
  await failedClear;
  assert.equal(store.entry("alex", "msg-1").translationNotice?.kind, "error");
  assert.equal(effectiveTranslation(msg, store.entry("alex", "msg-1"))?.text, "Translated ja");

  // Sign-out (clearAccount) fences a late clearTranslation so it cannot re-create a stale null override.
  clearMode = "resolve";
  const lateClear = store.clearTranslation(msg);
  store.clearAccount("alex");
  resolveClear();
  await lateClear;
  assert.equal(store.entry("alex", "msg-1").translationOverride, undefined);

  // A newer server payload supersedes a local Clear override.
  const freshClear = store.clearTranslation(msg);
  resolveClear();
  await freshClear;
  assert.equal(effectiveTranslation(msg, store.entry("alex", "msg-1")), undefined);
  const refreshedFromServer = makeMessage({ translation: { provider: "wechat", text: "From CLI", to: "ko" } });
  assert.equal(effectiveTranslation(refreshedFromServer, store.entry("alex", "msg-1"))?.text, "From CLI");

  // Once the message has been observed carrying the local override, a later server
  // fetch returning to the pre-action value wins (both translate->CLI-clear and clear->CLI-retranslate).
  const untranslated = makeMessage({ id: "msg-roundtrip", serverId: "1002" });
  await store.translate(untranslated, "ja", false);
  const translatedValue = { provider: "wechat", text: "Translated ja", to: "ja" };
  assert.equal(effectiveTranslation(untranslated, store.entry("alex", "msg-roundtrip"))?.text, "Translated ja");
  store.reconcileMessage(makeMessage({ id: "msg-roundtrip", serverId: "1002", translation: translatedValue }));
  assert.equal(store.entry("alex", "msg-roundtrip").translationOverride, undefined);
  // Server later clears back to undefined (equal to pre-action value): server wins.
  assert.equal(effectiveTranslation(untranslated, store.entry("alex", "msg-roundtrip")), undefined);

  // Reverse direction: clear locally, observe cleared state, then server re-adds same translation.
  const preTranslated = makeMessage({ id: "msg-clear-rt", serverId: "1003", translation: translatedValue });
  const clearRt = store.clearTranslation(preTranslated);
  resolveClear();
  await clearRt;
  assert.equal(effectiveTranslation(preTranslated, store.entry("alex", "msg-clear-rt")), undefined);
  store.reconcileMessage(makeMessage({ id: "msg-clear-rt", serverId: "1003" }));
  assert.equal(effectiveTranslation(preTranslated, store.entry("alex", "msg-clear-rt"))?.text, "Translated ja");

  // Same guarantee for transcripts: once patched copy is observed, server revert wins.
  const voiceRt = makeVoiceMessage({ id: "voice-rt", serverId: "2099" });
  await store.transcribe(voiceRt);
  store.reconcileMessage(makeVoiceMessage({ id: "voice-rt", serverId: "2099", transcript: { provider: "wechat", status: "done", text: "Voice text" } }));
  assert.equal(effectiveTranscript(voiceRt, store.entry("alex", "voice-rt")), undefined);
  store.close();
});

test("saved failed transcript shows neutral wording with Try again while session no-speech shows no-speech wording", async () => {
  const doc = ensureFakeDom();
  if (!doc.createElementNS) doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);

  let mode = "nospeech";
  const store = new MessageReadingStore({
    async transcribeMessage() {
      if (mode === "nospeech") return { provider: "wechat", status: "failed", text: "" };
      return { provider: "wechat", status: "done", text: "Recovered text" };
    },
    async translateMessage() {
      throw new Error("unexpected");
    },
    async clearMessageTranslation() {
      throw new Error("unexpected");
    },
  });
  const connection = { messageReading: store };
  const savedFailedVoice = makeVoiceMessage({
    id: "voice-saved-failed",
    serverId: "2050",
    transcript: { provider: "wechat", status: "failed", text: "" },
  });

  try {
    await act(async () => {
      root.render(createElement(VoiceTranscriptPanel, { message: savedFailedVoice, connection }));
    });
    assert.match(textContent(container), /No text for this voice note\./);
    assert.doesNotMatch(textContent(container), /No speech recognized/);
    const tryAgainBtn = findAll(container, (n) => n.tagName === "BUTTON" && textContent(n).trim() === "Try again")[0];
    assert.ok(tryAgainBtn, "expected Try again button for saved failed transcript");

    // Retrying and receiving a 200 status=failed from the daemon confirms no speech recognized.
    await act(async () => {
      clickNode(tryAgainBtn);
      await new Promise((r) => setTimeout(r, 0));
    });
    assert.match(textContent(container), /No speech recognized in this voice note\./);

    // Retrying again and succeeding clears the no-speech flag and shows the transcript.
    mode = "done";
    const retryAgainBtn = findAll(container, (n) => n.tagName === "BUTTON" && textContent(n).trim() === "Try again")[0];
    assert.ok(retryAgainBtn);
    await act(async () => {
      clickNode(retryAgainBtn);
      await new Promise((r) => setTimeout(r, 0));
    });
    assert.match(textContent(container), /Recovered text/);
  } finally {
    store.close();
    await act(async () => {
      root.unmount();
    });
    container.parentNode?.removeChild(container);
  }
});

test("language picker menu supports keyboard focus, arrow/Home/End navigation, Escape, and focus restoration on select", async () => {
  const doc = ensureFakeDom();
  if (!doc.createElementNS) doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  const FakeNodeProto = Object.getPrototypeOf(doc);
  const prevFocus = FakeNodeProto.focus;
  const prevQuerySelector = FakeNodeProto.querySelector;
  const prevQuerySelectorAll = FakeNodeProto.querySelectorAll;
  const prevActive = doc.activeElement;
  const prevWinAdd = globalThis.window.addEventListener;
  const prevWinRem = globalThis.window.removeEventListener;
  const prevDocAdd = doc.addEventListener;
  const prevDocRem = doc.removeEventListener;
  const listeners = new Map();
  const add = (type, fn) => {
    const set = listeners.get(type) ?? new Set();
    set.add(fn);
    listeners.set(type, set);
  };
  const rem = (type, fn) => {
    listeners.get(type)?.delete(fn);
  };
  globalThis.window.addEventListener = add;
  globalThis.window.removeEventListener = rem;
  doc.addEventListener = add;
  doc.removeEventListener = rem;
  FakeNodeProto.focus = function focus() {
    doc.activeElement = this;
  };
  FakeNodeProto.querySelectorAll = function querySelectorAll(selector) {
    if (selector === '[role="menuitemradio"][aria-checked="true"]') {
      return findAll(this, (n) => n.getAttribute?.("role") === "menuitemradio" && n.getAttribute?.("aria-checked") === "true");
    }
    if (selector === '[role="menuitemradio"]') {
      return findAll(this, (n) => n.getAttribute?.("role") === "menuitemradio");
    }
    return [];
  };
  FakeNodeProto.querySelector = function querySelector(selector) {
    return this.querySelectorAll(selector)[0] ?? null;
  };

  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);
  const selectedLangs = [];
  let pendingResolve = null;
  let mode = "pending";
  const store = new MessageReadingStore({
    async transcribeMessage() {
      throw new Error("unexpected");
    },
    translateMessage(_account, _id, to) {
      selectedLangs.push(to);
      if (mode === "not_needed") {
        return Promise.reject(new NativeApiError(409, "translation_not_needed", false));
      }
      if (mode === "pending") {
        return new Promise((resolve) => {
          pendingResolve = () => resolve({ provider: "wechat", text: `Translated (${to})`, to });
        });
      }
      return Promise.resolve({ provider: "wechat", text: `Translated (${to})`, to });
    },
    async clearMessageTranslation() {
      throw new Error("unexpected");
    },
  });
  const connection = { messageReading: store };
  const msg = makeMessage({ translation: { provider: "wechat", text: "こんにちは", to: "ja" } });

  function dispatchKeyDown(node, key) {
    const propsKey = Object.keys(node).find((k) => k.startsWith("__reactProps$"));
    const handler = propsKey ? node[propsKey]?.onKeyDown : undefined;
    assert.equal(typeof handler, "function", `expected React onKeyDown handler on ${node.tagName}`);
    let prevented = false;
    handler({
      key,
      currentTarget: node,
      target: doc.activeElement ?? node,
      preventDefault() {
        prevented = true;
      },
      stopPropagation() {},
    });
    return prevented;
  }

  try {
    await act(async () => {
      root.render(createElement(MessageTranslationPanel, { message: msg, connection }));
    });
    const trigger = findAll(container, (n) => n.tagName === "BUTTON" && (n.getAttribute("aria-label") ?? "").startsWith("Translation language:"))[0];
    assert.ok(trigger);
    trigger.focus();

    // Open menu: focus moves directly onto the currently selected language (日本語).
    await act(async () => {
      clickNode(trigger);
    });
    const menu = findAll(doc.body, (n) => n.getAttribute?.("role") === "menu")[0];
    assert.ok(menu, "expected open language menu");
    assert.equal(textContent(doc.activeElement).trim(), "日本語");

    // ArrowDown -> 한국어, ArrowUp -> 日本語, Home -> English, End -> Türkçe.
    await act(async () => {
      assert.equal(dispatchKeyDown(menu, "ArrowDown"), true);
    });
    assert.equal(textContent(doc.activeElement).trim(), "한국어");
    await act(async () => {
      assert.equal(dispatchKeyDown(menu, "ArrowUp"), true);
    });
    assert.equal(textContent(doc.activeElement).trim(), "日本語");
    await act(async () => {
      assert.equal(dispatchKeyDown(menu, "Home"), true);
    });
    assert.equal(textContent(doc.activeElement).trim(), "English");
    await act(async () => {
      assert.equal(dispatchKeyDown(menu, "End"), true);
    });
    assert.equal(textContent(doc.activeElement).trim(), "Türkçe");

    // Escape closes the menu and restores focus to the trigger.
    await act(async () => {
      assert.equal(dispatchKeyDown(menu, "Escape"), true);
    });
    assert.equal(findAll(doc.body, (n) => n.getAttribute?.("role") === "menu").length, 0);
    assert.equal(doc.activeElement, trigger);

    // Reopen via ArrowDown on trigger, select French: while translating, trigger uses
    // aria-disabled (not disabled) so browsers keep focus on it, and repeat clicks are ignored.
    await act(async () => {
      assert.equal(dispatchKeyDown(trigger, "ArrowDown"), true);
    });
    const reopenedMenu = findAll(doc.body, (n) => n.getAttribute?.("role") === "menu")[0];
    assert.ok(reopenedMenu);
    const frOption = findAll(reopenedMenu, (n) => n.getAttribute?.("role") === "menuitemradio" && textContent(n).trim() === "Français")[0];
    assert.ok(frOption);
    await act(async () => {
      clickNode(frOption);
    });
    assert.deepEqual(selectedLangs, ["fr"]);
    assert.equal(findAll(doc.body, (n) => n.getAttribute?.("role") === "menu").length, 0);
    assert.equal(doc.activeElement, trigger);
    assert.equal(trigger.getAttribute("disabled"), null, "trigger must not become disabled while focused");
    assert.equal(trigger.getAttribute("aria-disabled"), "true");

    // Repeat click and ArrowDown while busy are ignored (menu stays closed).
    await act(async () => {
      clickNode(trigger);
      dispatchKeyDown(trigger, "ArrowDown");
    });
    assert.equal(findAll(doc.body, (n) => n.getAttribute?.("role") === "menu").length, 0);

    await act(async () => {
      pendingResolve();
      await new Promise((r) => setTimeout(r, 0));
    });
    assert.equal(trigger.getAttribute("aria-disabled"), null);
    assert.equal(doc.activeElement, trigger);

    // In the "Already in…" notice (no prior translation), choosing a language moves focus
    // onto the newly rendered footer translation picker when focus was lost to document.body.
    const untranslatedMsg = makeMessage({ id: "msg-notice-focus", serverId: "1009" });
    mode = "not_needed";
    await store.translate(untranslatedMsg, "en", false);
    await act(async () => {
      root.render(createElement(MessageTranslationPanel, { message: untranslatedMsg, connection }));
    });
    const noticeTrigger = findAll(container, (n) => n.tagName === "BUTTON" && (n.getAttribute("aria-label") ?? "").startsWith("Translation language:"))[0];
    assert.ok(noticeTrigger);
    mode = "pending";
    await act(async () => {
      clickNode(noticeTrigger);
    });
    const noticeMenu = findAll(doc.body, (n) => n.getAttribute?.("role") === "menu")[0];
    assert.ok(noticeMenu);
    const esOption = findAll(noticeMenu, (n) => n.getAttribute?.("role") === "menuitemradio" && textContent(n).trim() === "Español")[0];
    assert.ok(esOption);
    await act(async () => {
      clickNode(esOption);
    });
    // Simulate the browser dropping focus to document.body when the notice picker unmounts.
    doc.activeElement = doc.body;
    await act(async () => {
      pendingResolve();
      await new Promise((r) => setTimeout(r, 0));
    });
    const footerTrigger = findAll(container, (n) => n.tagName === "BUTTON" && (n.getAttribute("aria-label") ?? "").startsWith("Translation language:"))[0];
    assert.ok(footerTrigger);
    assert.equal(doc.activeElement, footerTrigger);

    // If the user moves focus into another control (e.g. composer) while the translation is
    // running, resolving the request must NOT steal focus away from that control.
    const movedFocusMsg = makeMessage({ id: "msg-notice-focus-moved", serverId: "1010" });
    mode = "not_needed";
    await store.translate(movedFocusMsg, "en", false);
    await act(async () => {
      root.render(createElement(MessageTranslationPanel, { message: movedFocusMsg, connection }));
    });
    const movedNoticeTrigger = findAll(container, (n) => n.tagName === "BUTTON" && (n.getAttribute("aria-label") ?? "").startsWith("Translation language:"))[0];
    assert.ok(movedNoticeTrigger);
    mode = "pending";
    await act(async () => {
      clickNode(movedNoticeTrigger);
    });
    const movedMenu = findAll(doc.body, (n) => n.getAttribute?.("role") === "menu")[0];
    assert.ok(movedMenu);
    const deOption = findAll(movedMenu, (n) => n.getAttribute?.("role") === "menuitemradio" && textContent(n).trim() === "Deutsch")[0];
    assert.ok(deOption);
    await act(async () => {
      clickNode(deOption);
    });
    const composer = doc.createElement("textarea");
    doc.body.appendChild(composer);
    composer.focus();
    for (const fn of listeners.get("focusin") ?? []) fn({ target: composer });
    await act(async () => {
      pendingResolve();
      await new Promise((r) => setTimeout(r, 0));
    });
    assert.equal(doc.activeElement, composer, "focus must remain in the control the user moved to");

    // Moving focus away and then blurring back to document.body before completion also keeps
    // focus cleared (focusin already cancelled the pending restore).
    const blurredFocusMsg = makeMessage({ id: "msg-notice-focus-blurred", serverId: "1011" });
    mode = "not_needed";
    await store.translate(blurredFocusMsg, "en", false);
    await act(async () => {
      root.render(createElement(MessageTranslationPanel, { message: blurredFocusMsg, connection }));
    });
    const blurNoticeTrigger = findAll(container, (n) => n.tagName === "BUTTON" && (n.getAttribute("aria-label") ?? "").startsWith("Translation language:"))[0];
    assert.ok(blurNoticeTrigger);
    mode = "pending";
    await act(async () => {
      clickNode(blurNoticeTrigger);
    });
    const blurMenu = findAll(doc.body, (n) => n.getAttribute?.("role") === "menu")[0];
    assert.ok(blurMenu);
    const itOption = findAll(blurMenu, (n) => n.getAttribute?.("role") === "menuitemradio" && textContent(n).trim() === "Italiano")[0];
    assert.ok(itOption);
    await act(async () => {
      clickNode(itOption);
    });
    composer.focus();
    for (const fn of listeners.get("focusin") ?? []) fn({ target: composer });
    doc.activeElement = doc.body;
    await act(async () => {
      pendingResolve();
      await new Promise((r) => setTimeout(r, 0));
    });
    assert.equal(doc.activeElement, doc.body, "pending focus restore must stay cleared after user moved focus");
    composer.parentNode?.removeChild(composer);
  } finally {
    store.close();
    await act(async () => {
      root.unmount();
    });
    container.parentNode?.removeChild(container);
    FakeNodeProto.focus = prevFocus;
    FakeNodeProto.querySelector = prevQuerySelector;
    FakeNodeProto.querySelectorAll = prevQuerySelectorAll;
    doc.activeElement = prevActive;
    globalThis.window.addEventListener = prevWinAdd;
    globalThis.window.removeEventListener = prevWinRem;
    doc.addEventListener = prevDocAdd;
    doc.removeEventListener = prevDocRem;
    resetPreferredTranslationLanguageForTest();
  }
});

test("connect() wires MessageReadingStore callbacks into HubSession.patchMessage and lets later server refreshes win", async (t) => {
  const { connect } = await import("../src/connection.ts");
  const serverMessages = {
    peer: [
      makeMessage({ id: "m-text", accountId: "a", threadId: "peer", serverId: "1101", body: "你好" }),
      makeVoiceMessage({ id: "m-voice", accountId: "a", threadId: "peer", serverId: "1102" }),
    ],
    other: [makeMessage({ id: "m-bg", accountId: "a", threadId: "other", serverId: "1201", body: "早安" })],
  };

  const jsonResponse = (body, status = 200) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });

  const transport = async (input, init = {}) => {
    const url = input instanceof URL ? input : new URL(typeof input === "string" ? input : input.url);
    const method = (init.method ?? "GET").toUpperCase();
    if (url.pathname === "/v1/status") {
      return jsonResponse({ serverId: "srv-test", version: { version: "4.16.0", backend: "native" } });
    }
    if (url.pathname === "/v1/accounts") {
      return jsonResponse({ items: [{ id: "a", authenticated: true, ownUsername: "me" }] });
    }
    if (url.pathname === "/v1/accounts/a/capabilities") {
      return jsonResponse({ mediaKinds: [] });
    }
    if (url.pathname === "/v1/accounts/a/threads") {
      return jsonResponse({
        items: [
          { id: "peer", accountId: "a", peerId: "peer", kind: "direct", displayName: "Peer", unreadCount: 0, readStateVersion: "1", history: {} },
          { id: "other", accountId: "a", peerId: "other", kind: "direct", displayName: "Other", unreadCount: 0, readStateVersion: "1", history: {} },
        ],
        nextCursor: null,
        asOfEventCursor: "10",
        coverage: {},
        sourceGeneration: "1",
      });
    }
    if (url.pathname === "/v1/accounts/a/contacts") {
      return jsonResponse({ items: [], nextCursor: null, asOfEventCursor: "10", coverage: {}, sourceGeneration: "1" });
    }
    if (url.pathname === "/v1/accounts/a/events/stream") {
      return new Promise((_resolve, reject) => {
        init.signal?.addEventListener("abort", () => reject(new DOMException("Aborted", "AbortError")), { once: true });
      });
    }
    const threadMessagesMatch = url.pathname.match(/^\/v1\/accounts\/a\/threads\/([^/]+)\/messages$/);
    if (threadMessagesMatch && method === "GET") {
      const threadId = decodeURIComponent(threadMessagesMatch[1]);
      return jsonResponse({
        items: serverMessages[threadId] ?? [],
        nextCursor: null,
        asOfEventCursor: "10",
        coverage: {},
        sourceGeneration: "1",
      });
    }
    const transcriptMatch = url.pathname.match(/^\/v1\/accounts\/a\/messages\/([^/]+)\/transcript$/);
    if (transcriptMatch && method === "POST") {
      const transcript = { provider: "wechat", status: "done", text: "Spoken note" };
      serverMessages.peer[1] = { ...serverMessages.peer[1], transcript };
      return jsonResponse(transcript);
    }
    const translationMatch = url.pathname.match(/^\/v1\/accounts\/a\/messages\/([^/]+)\/translation$/);
    if (translationMatch && method === "POST") {
      const msgId = decodeURIComponent(translationMatch[1]);
      const payload = JSON.parse(String(init.body ?? "{}"));
      const translation = { provider: "wechat", text: msgId === "m-bg" ? "Good morning" : "Hello", to: payload.to };
      if (msgId === "m-text") serverMessages.peer[0] = { ...serverMessages.peer[0], translation };
      if (msgId === "m-bg") serverMessages.other[0] = { ...serverMessages.other[0], translation };
      return jsonResponse(translation);
    }
    if (translationMatch && method === "DELETE") {
      const msgId = decodeURIComponent(translationMatch[1]);
      if (msgId === "m-text") {
        const { translation: _removed, ...rest } = serverMessages.peer[0];
        serverMessages.peer[0] = rest;
      }
      return jsonResponse({ messageId: msgId });
    }
    return jsonResponse({ error: { code: "not_found" } }, 404);
  };

  const conn = await connect("http://127.0.0.1:4199", "token", false, transport);
  t.after(() => conn.close());

  await conn.session.activate("a");
  await conn.session.select("other");
  await conn.session.select("peer");

  const openText = conn.session.snapshot().messages.find((m) => m.id === "m-text");
  const openVoice = conn.session.snapshot().messages.find((m) => m.id === "m-voice");
  assert.ok(openText && openVoice);

  // Transcribe & translate in open thread via real connection callbacks.
  await conn.messageReading.transcribe(openVoice);
  assert.equal(conn.session.snapshot().messages.find((m) => m.id === "m-voice")?.transcript?.text, "Spoken note");
  await conn.messageReading.translate(openText, "en", false);
  assert.equal(conn.session.snapshot().messages.find((m) => m.id === "m-text")?.translation?.text, "Hello");

  // Patch a message in a background cached thread and verify it appears immediately when reopened.
  await conn.messageReading.translate(serverMessages.other[0], "en", false);
  const reopenOther = conn.session.select("other");
  assert.equal(conn.session.snapshot().messages.find((m) => m.id === "m-bg")?.translation?.text, "Good morning");
  await reopenOther;

  // Simulate CLI clearing m-text's translation back to undefined while on another thread, then refetch peer.
  const { translation: _cleared, ...withoutTranslation } = serverMessages.peer[0];
  serverMessages.peer[0] = withoutTranslation;
  await conn.session.select("peer");
  const refetched = conn.session.snapshot().messages.find((m) => m.id === "m-text");
  assert.ok(refetched);
  assert.equal(effectiveTranslation(refetched, conn.messageReading.entry("a", "m-text")), undefined);
});

function mountTranslationPickerInMessages(doc) {
  if (!doc.createElementNS) doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  const saved = {
    winAdd: globalThis.window.addEventListener,
    winRem: globalThis.window.removeEventListener,
    docAdd: doc.addEventListener,
    docRem: doc.removeEventListener,
    getComputedStyle: globalThis.window.getComputedStyle,
    innerWidth: globalThis.window.innerWidth,
    innerHeight: globalThis.window.innerHeight,
    clientWidth: doc.documentElement.clientWidth,
    clientHeight: doc.documentElement.clientHeight,
    ResizeObserver: globalThis.ResizeObserver,
    MutationObserver: globalThis.MutationObserver,
  };
  const docListeners = new Map();
  const winListeners = new Map();
  const addTo = (map, type, fn) => {
    const set = map.get(type) ?? new Set();
    set.add(fn);
    map.set(type, set);
  };
  const remFrom = (map, type, fn) => {
    map.get(type)?.delete(fn);
  };
  globalThis.window.addEventListener = (type, fn) => addTo(winListeners, type, fn);
  globalThis.window.removeEventListener = (type, fn) => remFrom(winListeners, type, fn);
  doc.addEventListener = (type, fn) => addTo(docListeners, type, fn);
  doc.removeEventListener = (type, fn) => remFrom(docListeners, type, fn);
  globalThis.window.getComputedStyle = () => ({});
  globalThis.window.innerWidth = 1280;
  globalThis.window.innerHeight = 800;
  doc.documentElement.clientWidth = 1280;
  doc.documentElement.clientHeight = 800;

  const resizeObservers = [];
  globalThis.ResizeObserver = class FakeResizeObserver {
    constructor(cb) {
      this.cb = cb;
      this.targets = new Set();
      this.disconnected = false;
      resizeObservers.push(this);
    }
    observe(target) {
      this.targets.add(target);
    }
    disconnect() {
      this.disconnected = true;
      this.targets.clear();
    }
  };
  globalThis.MutationObserver = class FakeMutationObserver {
    observe() {}
    disconnect() {}
  };

  let scrollerRect = { top: 123, bottom: 649, left: 320, right: 1280, width: 960, height: 526 };
  let triggerRect = { top: 220, bottom: 241, left: 420, right: 500, width: 80, height: 21 };

  const scroller = doc.createElement("div");
  scroller.setAttribute("class", "messages");
  scroller.getBoundingClientRect = () => scrollerRect;
  const log = doc.createElement("div");
  log.setAttribute("role", "log");
  scroller.appendChild(log);
  doc.body.appendChild(scroller);

  const root = createRoot(log);
  const store = new MessageReadingStore({
    async transcribeMessage() {
      throw new Error("unexpected");
    },
    async translateMessage() {
      throw new Error("unexpected");
    },
    async clearMessageTranslation() {
      throw new Error("unexpected");
    },
  });
  const msg = makeMessage({ translation: { provider: "wechat", text: "Hello there", to: "en" } });

  return {
    scroller,
    log,
    resizeObservers,
    setScrollerRect(rect) {
      scrollerRect = rect;
    },
    setTriggerRect(rect) {
      triggerRect = rect;
    },
    openMenu: () => findAll(doc.body, (n) => n.getAttribute?.("role") === "menu")[0],
    menuVerticalBounds(menu) {
      const parsePx = (value) => Number.parseFloat(String(value ?? "NaN"));
      const maxHeight = parsePx(menu.style.maxHeight);
      if (menu.style.top !== "auto") {
        const top = parsePx(menu.style.top);
        return { top, bottom: top + maxHeight, maxHeight };
      }
      const bottom = 800 - parsePx(menu.style.bottom);
      return { top: bottom - maxHeight, bottom, maxHeight };
    },
    async mount() {
      await act(async () => {
        root.render(createElement(MessageTranslationPanel, { message: msg, connection: { messageReading: store } }));
      });
      const trigger = findAll(log, (n) => n.tagName === "BUTTON" && (n.getAttribute("aria-label") ?? "").startsWith("Translation language:"))[0];
      assert.ok(trigger);
      trigger.getBoundingClientRect = () => triggerRect;
      trigger.closest = (selector) => (selector === ".messages" ? scroller : null);
      return trigger;
    },
    async fireScroll() {
      await act(async () => {
        for (const fn of [...(docListeners.get("scroll") ?? [])]) fn({ target: scroller });
      });
    },
    async fireResize() {
      await act(async () => {
        for (const fn of [...(winListeners.get("resize") ?? [])]) fn();
      });
    },
    async cleanup() {
      store.close();
      await act(async () => {
        root.unmount();
      });
      scroller.parentNode?.removeChild(scroller);
      globalThis.window.addEventListener = saved.winAdd;
      globalThis.window.removeEventListener = saved.winRem;
      doc.addEventListener = saved.docAdd;
      doc.removeEventListener = saved.docRem;
      globalThis.window.getComputedStyle = saved.getComputedStyle;
      globalThis.window.innerWidth = saved.innerWidth;
      globalThis.window.innerHeight = saved.innerHeight;
      doc.documentElement.clientWidth = saved.clientWidth;
      doc.documentElement.clientHeight = saved.clientHeight;
      globalThis.ResizeObserver = saved.ResizeObserver;
      globalThis.MutationObserver = saved.MutationObserver;
    },
  };
}

test("TranslationLanguagePicker stays inside .messages and never covers the header or composer", async () => {
  const ctx = mountTranslationPickerInMessages(ensureFakeDom());
  try {
    // Near the bottom of .messages: viewport still has 339px below, but composer starts at y=649,
    // so the menu must flip upward instead of overlapping the composer.
    ctx.setTriggerRect({ top: 440, bottom: 461, left: 420, right: 500, width: 80, height: 21 });
    const trigger = await ctx.mount();
    await act(async () => clickNode(trigger));
    let menu = ctx.openMenu();
    assert.ok(menu);
    assert.equal(menu.style.top, "auto", "must flip upward above the composer");
    let bounds = ctx.menuVerticalBounds(menu);
    assert.ok(bounds.top >= 123, `menu top (${bounds.top}) must not cover header (< 123)`);
    assert.ok(bounds.bottom <= 649, `menu bottom (${bounds.bottom}) must not cover composer (> 649)`);
    assert.equal(bounds.bottom, 435);

    // In a short .messages viewport, menu clamps its height and position within [120, 260].
    ctx.setScrollerRect({ top: 120, bottom: 260, left: 320, right: 1280, width: 960, height: 140 });
    ctx.setTriggerRect({ top: 180, bottom: 201, left: 420, right: 500, width: 80, height: 21 });
    await ctx.fireResize();
    menu = ctx.openMenu();
    assert.ok(menu);
    bounds = ctx.menuVerticalBounds(menu);
    assert.ok(bounds.top >= 120, `clamped top (${bounds.top}) must stay >= 120`);
    assert.ok(bounds.bottom <= 260, `clamped bottom (${bounds.bottom}) must stay <= 260`);
  } finally {
    await ctx.cleanup();
  }
});

test("TranslationLanguagePicker closes when its trigger scrolls out of .messages", async () => {
  const ctx = mountTranslationPickerInMessages(ensureFakeDom());
  try {
    const trigger = await ctx.mount();
    await act(async () => clickNode(trigger));
    assert.ok(ctx.openMenu(), "expected open language menu");

    // Scrolling above .messages closes the menu and disconnects observers.
    const observer = ctx.resizeObservers.at(-1);
    ctx.setTriggerRect({ top: 80, bottom: 101, left: 420, right: 500, width: 80, height: 21 });
    await ctx.fireScroll();
    assert.equal(Boolean(ctx.openMenu()), false, "menu must close once trigger scrolls above .messages");
    assert.equal(observer?.disconnected, true, "closing menu must disconnect ResizeObserver");

    // Reopen when visible, then scroll below .messages -> closes again.
    ctx.setTriggerRect({ top: 520, bottom: 541, left: 420, right: 500, width: 80, height: 21 });
    await act(async () => clickNode(trigger));
    assert.ok(ctx.openMenu(), "menu reopens when trigger is visible");
    ctx.setTriggerRect({ top: 660, bottom: 681, left: 420, right: 500, width: 80, height: 21 });
    await ctx.fireScroll();
    assert.equal(Boolean(ctx.openMenu()), false, "menu must close once trigger scrolls below .messages");
  } finally {
    await ctx.cleanup();
  }
});

test("TranslationLanguagePicker follows its button when content above changes height without scrolling", async () => {
  const ctx = mountTranslationPickerInMessages(ensureFakeDom());
  try {
    const trigger = await ctx.mount();
    await act(async () => clickNode(trigger));
    let menu = ctx.openMenu();
    assert.ok(menu);
    assert.equal(menu.style.top, "246px");

    const observer = ctx.resizeObservers.at(-1);
    assert.ok(observer, "expected ResizeObserver while menu is open");
    assert.equal(observer.targets.has(ctx.log), true, "must observe message list content for layout shifts above");

    // Photo above loads (+54px) without any scroll event firing: menu moves down +54px with its button.
    ctx.setTriggerRect({ top: 274, bottom: 295, left: 420, right: 500, width: 80, height: 21 });
    await act(async () => observer.cb());
    menu = ctx.openMenu();
    assert.ok(menu);
    assert.equal(menu.style.top, "300px", "menu must follow trigger +54px down when content above grows");

    // If a layout shift pushes the trigger below .messages, the menu closes cleanly.
    ctx.setTriggerRect({ top: 660, bottom: 681, left: 420, right: 500, width: 80, height: 21 });
    await act(async () => observer.cb());
    assert.equal(Boolean(ctx.openMenu()), false, "menu must close when pushed below .messages by layout shift");
  } finally {
    await ctx.cleanup();
  }
});
