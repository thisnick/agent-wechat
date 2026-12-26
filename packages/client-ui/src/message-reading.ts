import {
  NativeApiError,
  WECHAT_APP_SUBTYPE,
  WECHAT_MESSAGE_TYPE,
  type MessageTranscript,
  type MessageTranslation,
  type NativeMessage,
  type NativeWeChatClient,
} from "@agent-wechat/shared";
import { useSyncExternalStore } from "react";
import { currentLanguage, subscribeLanguage, t } from "./i18n.ts";
import { readableError } from "./readable-error.ts";

/** Languages supported by WeChat's own message translation, each named in its own language. */
export const TRANSLATION_LANGUAGES = [
  { code: "en", label: "English" },
  { code: "zh_CN", label: "简体中文" },
  { code: "zh_TW", label: "繁體中文" },
  { code: "zh_HK", label: "繁體中文（香港）" },
  { code: "ja", label: "日本語" },
  { code: "ko", label: "한국어" },
  { code: "es", label: "Español" },
  { code: "fr", label: "Français" },
  { code: "de", label: "Deutsch" },
  { code: "pt", label: "Português" },
  { code: "it", label: "Italiano" },
  { code: "ru", label: "Русский" },
  { code: "id", label: "Bahasa Indonesia" },
  { code: "ms", label: "Bahasa Melayu" },
  { code: "th", label: "ไทย" },
  { code: "vi", label: "Tiếng Việt" },
  { code: "ar", label: "العربية" },
  { code: "tr", label: "Türkçe" },
] as const;

export type TranslationLanguageCode = (typeof TRANSLATION_LANGUAGES)[number]["code"];

const TRANSLATION_STORAGE_KEY = "agentwechat-translate-to";

const SUPPORTED_BY_CANONICAL = new Map<string, TranslationLanguageCode>(TRANSLATION_LANGUAGES.map((entry) => [entry.code.toLowerCase(), entry.code]));

const LABEL_BY_CODE = new Map<string, string>(TRANSLATION_LANGUAGES.map((entry) => [entry.code, entry.label]));

/** Normalize a language tag like `zh-cn` or `zh_CN` to one of WeChat's 18 codes, if supported. */
export function normalizeTranslationLanguage(raw: string | null | undefined): TranslationLanguageCode | null {
  if (!raw) return null;
  const trimmed = raw.trim().replaceAll("-", "_").toLowerCase();
  return SUPPORTED_BY_CANONICAL.get(trimmed) ?? null;
}

/** Display label for a translation target language code, falling back cleanly when empty or unknown. */
export function translationLanguageLabel(code: string | null | undefined): string {
  const normalized = normalizeTranslationLanguage(code);
  if (normalized) return LABEL_BY_CODE.get(normalized) ?? normalized;
  const trimmed = code?.trim();
  return trimmed ? trimmed : t("messageTranslation.translated");
}

/** Default target language derived from the current UI language. */
export function defaultTranslationLanguage(): TranslationLanguageCode {
  return currentLanguage() === "zh-CN" ? "zh_CN" : "en";
}

function readStoredTranslationLanguage(): TranslationLanguageCode | null {
  try {
    return normalizeTranslationLanguage(globalThis.localStorage?.getItem(TRANSLATION_STORAGE_KEY));
  } catch {
    return null;
  }
}

let savedTarget: TranslationLanguageCode | null = readStoredTranslationLanguage();
const prefListeners = new Set<() => void>();

function notifyPrefListeners() {
  for (const listener of prefListeners) listener();
}

export function preferredTranslationLanguage(): TranslationLanguageCode {
  return savedTarget ?? defaultTranslationLanguage();
}

export function setPreferredTranslationLanguage(code: string): TranslationLanguageCode {
  const normalized = normalizeTranslationLanguage(code) ?? defaultTranslationLanguage();
  savedTarget = normalized;
  try {
    globalThis.localStorage?.setItem(TRANSLATION_STORAGE_KEY, normalized);
  } catch {
    /* Optional preference storage. */
  }
  notifyPrefListeners();
  return normalized;
}

/** Reset in-memory preference cache (used by tests). */
export function resetPreferredTranslationLanguageForTest(): void {
  savedTarget = readStoredTranslationLanguage();
  notifyPrefListeners();
}

export function subscribePreferredTranslationLanguage(listener: () => void): () => void {
  prefListeners.add(listener);
  const stopLang = subscribeLanguage(() => {
    if (!savedTarget) listener();
  });
  return () => {
    prefListeners.delete(listener);
    stopLang();
  };
}

export function usePreferredTranslationLanguage(): TranslationLanguageCode {
  return useSyncExternalStore(subscribePreferredTranslationLanguage, preferredTranslationLanguage, preferredTranslationLanguage);
}

globalThis.addEventListener?.("storage", (event: StorageEvent) => {
  if (event.key !== TRANSLATION_STORAGE_KEY) return;
  savedTarget = normalizeTranslationLanguage(event.newValue);
  notifyPrefListeners();
});

/** Whether a message is a voice note that WeChat can transcribe. */
export function canTranscribeMessage(message: NativeMessage): boolean {
  return message.type === WECHAT_MESSAGE_TYPE.VOICE && !message.recall && Boolean(message.serverId);
}

/**
 * Whether a message can be translated by WeChat: a text message, a quoted reply's
 * reply text, or a voice note (which prompts to transcribe first when untranscribed).
 */
export function canTranslateMessage(message: NativeMessage): boolean {
  if (message.recall) return false;
  if (message.type === WECHAT_MESSAGE_TYPE.TEXT) return Boolean(message.body?.trim());
  if (message.type === WECHAT_MESSAGE_TYPE.APP && message.appMessageType === WECHAT_APP_SUBTYPE.QUOTE_REPLY) return Boolean(message.body?.trim());
  if (message.type === WECHAT_MESSAGE_TYPE.VOICE) return Boolean(message.serverId);
  return false;
}

export type TranslationNotice = {
  kind: "error" | "not_needed";
  text: string;
  retryable: boolean;
  targetLang: TranslationLanguageCode;
};

export type MessageReadingEntry = {
  transcribing: boolean;
  transcriptHidden: boolean;
  transcriptError: string;
  transcriptRetryable: boolean;
  transcriptNoSpeechConfirmed: boolean;
  transcriptOverride?: MessageTranscript;
  transcriptOverrideFrom?: string;
  translatingTo: TranslationLanguageCode | null;
  clearingTranslation: boolean;
  needsTranscriptForTranslation: TranslationLanguageCode | null;
  translationNotice: TranslationNotice | null;
  translationOverride?: MessageTranslation | null;
  translationOverrideFrom?: string;
};

export const EMPTY_READING_ENTRY: MessageReadingEntry = Object.freeze({
  transcribing: false,
  transcriptHidden: false,
  transcriptError: "",
  transcriptRetryable: false,
  transcriptNoSpeechConfirmed: false,
  translatingTo: null,
  clearingTranslation: false,
  needsTranscriptForTranslation: null,
  translationNotice: null,
});

function transcriptFingerprint(transcript: MessageTranscript | undefined): string {
  return transcript ? JSON.stringify([transcript.status, transcript.text, transcript.provider]) : "";
}

function translationFingerprint(translation: MessageTranslation | undefined): string {
  return translation ? JSON.stringify([translation.to ?? "", translation.text, translation.provider]) : "";
}

/** Resolve the active transcript for a message, letting newer server fetches win over stale local overrides. */
export function effectiveTranscript(message: NativeMessage, entry: MessageReadingEntry): MessageTranscript | undefined {
  if (message.recall) return undefined;
  if (entry.transcriptOverride !== undefined) {
    const serverKey = transcriptFingerprint(message.transcript);
    if (serverKey === entry.transcriptOverrideFrom || serverKey === transcriptFingerprint(entry.transcriptOverride)) {
      return entry.transcriptOverride;
    }
  }
  return message.transcript;
}

/** Resolve the active translation for a message, letting newer server fetches win over stale local overrides. */
export function effectiveTranslation(message: NativeMessage, entry: MessageReadingEntry): MessageTranslation | undefined {
  if (message.recall) return undefined;
  if (entry.translationOverride !== undefined) {
    const serverKey = translationFingerprint(message.translation);
    const overrideKey = translationFingerprint(entry.translationOverride ?? undefined);
    if (serverKey === entry.translationOverrideFrom || serverKey === overrideKey) {
      return entry.translationOverride ?? undefined;
    }
  }
  return message.translation;
}

const NON_RETRYABLE_TRANSCRIBE_CODES = new Set(["voice_message_required", "message_recalled", "forbidden", "unauthorized", "auth_required"]);

const NON_RETRYABLE_TRANSLATE_CODES = new Set([
  "invalid_translation_language",
  "translation_text_required",
  "translation_text_too_long",
  "translation_not_needed",
  "message_recalled",
  "forbidden",
  "unauthorized",
  "auth_required",
]);

function isAbortError(error: unknown): boolean {
  return error instanceof DOMException && error.name === "AbortError";
}

function isRetryable(error: unknown, nonRetryableCodes: Set<string>): boolean {
  if (error instanceof NativeApiError) return !nonRetryableCodes.has(error.code);
  return true;
}

type ReadingClient = Pick<NativeWeChatClient, "transcribeMessage" | "translateMessage" | "clearMessageTranslation">;

type ReadingCallbacks = {
  onTranscript?: (accountId: string, messageId: string, transcript: MessageTranscript) => void;
  onTranslation?: (accountId: string, messageId: string, translation: MessageTranslation | undefined) => void;
};

function entryKey(accountId: string, messageId: string): string {
  return JSON.stringify([accountId, messageId]);
}

function accountOfKey(key: string): string | null {
  try {
    const parsed = JSON.parse(key);
    return Array.isArray(parsed) && typeof parsed[0] === "string" ? parsed[0] : null;
  } catch {
    return null;
  }
}

/** Per-connection reactive state for voice transcription and message translation. */
export class MessageReadingStore {
  private readonly client: ReadingClient;
  private readonly callbacks: ReadingCallbacks;
  private readonly entries = new Map<string, MessageReadingEntry>();
  private readonly transcribeControllers = new Map<string, AbortController>();
  private readonly translateControllers = new Map<string, { controller: AbortController; seq: number }>();
  private readonly translateSeqByKey = new Map<string, number>();
  private readonly listeners = new Set<() => void>();
  private translateSeq = 0;
  private closed = false;

  constructor(client: ReadingClient, callbacks: ReadingCallbacks = {}) {
    this.client = client;
    this.callbacks = callbacks;
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  entry(accountId: string, messageId: string): MessageReadingEntry {
    return this.entries.get(entryKey(accountId, messageId)) ?? EMPTY_READING_ENTRY;
  }

  hasOverrides(): boolean {
    for (const entry of this.entries.values()) {
      if (entry.transcriptOverride !== undefined || entry.translationOverride !== undefined || entry.transcriptNoSpeechConfirmed) {
        return true;
      }
    }
    return false;
  }

  private reconcileOne(message: NativeMessage): boolean {
    const key = entryKey(message.accountId, message.id);
    const current = this.entries.get(key);
    if (!current) return false;
    let next: MessageReadingEntry | null = null;
    if (current.transcriptOverride !== undefined) {
      const serverKey = transcriptFingerprint(message.transcript);
      const overrideKey = transcriptFingerprint(current.transcriptOverride);
      if (serverKey === overrideKey || serverKey !== current.transcriptOverrideFrom) {
        next = { ...(next ?? current) };
        delete next.transcriptOverride;
        delete next.transcriptOverrideFrom;
      }
    }
    if (current.transcriptNoSpeechConfirmed && message.transcript && (message.transcript.status !== "failed" || Boolean(message.transcript.text.trim()))) {
      next = { ...(next ?? current), transcriptNoSpeechConfirmed: false };
    }
    if (current.translationOverride !== undefined) {
      const serverKey = translationFingerprint(message.translation);
      const overrideKey = translationFingerprint(current.translationOverride ?? undefined);
      if (serverKey === overrideKey || serverKey !== current.translationOverrideFrom) {
        next = { ...(next ?? current) };
        delete next.translationOverride;
        delete next.translationOverrideFrom;
      }
    }
    if (!next) return false;
    this.entries.set(key, next);
    return true;
  }

  /**
   * Drop local transcript/translation overrides once a message has been observed carrying
   * the override's value (or a newer server value), so any subsequent server change wins
   * even if it returns to the value held before the local action.
   */
  reconcileMessage(message: NativeMessage): void {
    if (this.reconcileOne(message)) this.emit();
  }

  reconcileMessages(messages: readonly NativeMessage[]): void {
    let changed = false;
    for (const message of messages) {
      if (this.reconcileOne(message)) changed = true;
    }
    if (changed) this.emit();
  }

  private emit(): void {
    for (const listener of this.listeners) listener();
  }

  private update(accountId: string, messageId: string, patch: Partial<MessageReadingEntry>): MessageReadingEntry {
    const key = entryKey(accountId, messageId);
    const current = this.entries.get(key) ?? EMPTY_READING_ENTRY;
    const next: MessageReadingEntry = { ...current, ...patch };
    this.entries.set(key, next);
    this.emit();
    return next;
  }

  hideTranscript(message: NativeMessage): void {
    this.update(message.accountId, message.id, { transcriptHidden: true });
  }

  showTranscript(message: NativeMessage): void {
    this.update(message.accountId, message.id, { transcriptHidden: false });
  }

  dismissTranslationNotice(message: NativeMessage): void {
    this.update(message.accountId, message.id, {
      translationNotice: null,
      needsTranscriptForTranslation: null,
    });
  }

  async transcribe(message: NativeMessage): Promise<MessageTranscript | null> {
    if (this.closed || !canTranscribeMessage(message)) return null;
    const key = entryKey(message.accountId, message.id);
    if (this.transcribeControllers.has(key)) return null;
    const controller = new AbortController();
    this.transcribeControllers.set(key, controller);
    this.update(message.accountId, message.id, {
      transcribing: true,
      transcriptHidden: false,
      transcriptError: "",
      transcriptRetryable: false,
      transcriptNoSpeechConfirmed: false,
    });
    const transcriptBase = transcriptFingerprint(message.transcript);
    try {
      const result = await this.client.transcribeMessage(message.accountId, message.id, controller.signal);
      if (this.closed || controller.signal.aborted) return null;
      const hasDoneText = result.status === "done" && Boolean(result.text.trim());
      const noSpeechConfirmed = result.status === "failed" && !result.text.trim();
      this.update(message.accountId, message.id, {
        transcribing: false,
        transcriptHidden: false,
        transcriptError: "",
        transcriptRetryable: false,
        transcriptNoSpeechConfirmed: noSpeechConfirmed,
        transcriptOverride: result,
        transcriptOverrideFrom: transcriptBase,
        ...(hasDoneText ? { needsTranscriptForTranslation: null } : {}),
      });
      this.callbacks.onTranscript?.(message.accountId, message.id, result);
      return result;
    } catch (error) {
      if (this.closed || controller.signal.aborted || isAbortError(error)) return null;
      this.update(message.accountId, message.id, {
        transcribing: false,
        transcriptNoSpeechConfirmed: false,
        transcriptError: readableError(error),
        transcriptRetryable: isRetryable(error, NON_RETRYABLE_TRANSCRIBE_CODES),
      });
      return null;
    } finally {
      if (this.transcribeControllers.get(key) === controller) this.transcribeControllers.delete(key);
    }
  }

  async requestTranslate(message: NativeMessage, target?: string): Promise<void> {
    if (this.closed || !canTranslateMessage(message)) return;
    const to = normalizeTranslationLanguage(target) ?? preferredTranslationLanguage();
    const current = this.entry(message.accountId, message.id);
    if (message.type === WECHAT_MESSAGE_TYPE.VOICE) {
      const transcript = effectiveTranscript(message, current);
      if (transcript?.status !== "done" || !transcript.text.trim()) {
        this.update(message.accountId, message.id, {
          needsTranscriptForTranslation: to,
          translationNotice: null,
        });
        return;
      }
    }
    await this.translate(message, to, false);
  }

  async transcribeAndTranslate(message: NativeMessage, target?: string): Promise<void> {
    if (this.closed || !canTranscribeMessage(message)) return;
    const to = normalizeTranslationLanguage(target) ?? preferredTranslationLanguage();
    this.update(message.accountId, message.id, {
      needsTranscriptForTranslation: null,
      translationNotice: null,
    });
    const transcript = await this.transcribe(message);
    if (this.closed || !transcript || transcript.status !== "done" || !transcript.text.trim()) return;
    await this.translate({ ...message, transcript }, to, false);
  }

  async translate(message: NativeMessage, target: string, rememberPreference = true): Promise<void> {
    if (this.closed || !canTranslateMessage(message)) return;
    const to = rememberPreference ? setPreferredTranslationLanguage(target) : (normalizeTranslationLanguage(target) ?? preferredTranslationLanguage());
    const key = entryKey(message.accountId, message.id);
    const previous = this.translateControllers.get(key);
    if (previous) previous.controller.abort();
    const controller = new AbortController();
    const seq = ++this.translateSeq;
    const translationBase = translationFingerprint(message.translation);
    this.translateSeqByKey.set(key, seq);
    this.translateControllers.set(key, { controller, seq });
    this.update(message.accountId, message.id, {
      translatingTo: to,
      clearingTranslation: false,
      needsTranscriptForTranslation: null,
      translationNotice: null,
    });
    try {
      const result = await this.client.translateMessage(message.accountId, message.id, to, controller.signal);
      if (this.closed || this.translateSeqByKey.get(key) !== seq) return;
      this.update(message.accountId, message.id, {
        translatingTo: null,
        needsTranscriptForTranslation: null,
        translationNotice: null,
        translationOverride: result,
        translationOverrideFrom: translationBase,
      });
      this.callbacks.onTranslation?.(message.accountId, message.id, result);
    } catch (error) {
      if (this.closed || this.translateSeqByKey.get(key) !== seq || isAbortError(error)) return;
      if (error instanceof NativeApiError && error.code === "voice_transcript_required") {
        this.update(message.accountId, message.id, {
          translatingTo: null,
          needsTranscriptForTranslation: to,
          translationNotice: null,
        });
        return;
      }
      if (error instanceof NativeApiError && error.code === "translation_not_needed") {
        this.update(message.accountId, message.id, {
          translatingTo: null,
          translationNotice: {
            kind: "not_needed",
            text: t("messageTranslation.alreadyInLanguage", { language: translationLanguageLabel(to) }),
            retryable: false,
            targetLang: to,
          },
        });
        return;
      }
      this.update(message.accountId, message.id, {
        translatingTo: null,
        translationNotice: {
          kind: "error",
          text: readableError(error),
          retryable: isRetryable(error, NON_RETRYABLE_TRANSLATE_CODES),
          targetLang: to,
        },
      });
    } finally {
      if (this.translateControllers.get(key)?.seq === seq) this.translateControllers.delete(key);
    }
  }

  async clearTranslation(message: NativeMessage): Promise<void> {
    if (this.closed) return;
    const key = entryKey(message.accountId, message.id);
    const active = this.translateControllers.get(key);
    if (active) {
      active.controller.abort();
      this.translateControllers.delete(key);
    }
    const seq = ++this.translateSeq;
    const translationBase = translationFingerprint(message.translation);
    this.translateSeqByKey.set(key, seq);
    this.update(message.accountId, message.id, {
      clearingTranslation: true,
      translatingTo: null,
      needsTranscriptForTranslation: null,
      translationNotice: null,
    });
    try {
      await this.client.clearMessageTranslation(message.accountId, message.id);
      if (this.closed || this.translateSeqByKey.get(key) !== seq) return;
      this.update(message.accountId, message.id, {
        clearingTranslation: false,
        translationNotice: null,
        translationOverride: null,
        translationOverrideFrom: translationBase,
      });
      this.callbacks.onTranslation?.(message.accountId, message.id, undefined);
    } catch (error) {
      if (this.closed || this.translateSeqByKey.get(key) !== seq) return;
      this.update(message.accountId, message.id, {
        clearingTranslation: false,
        translationNotice: {
          kind: "error",
          text: readableError(error),
          retryable: false,
          targetLang: preferredTranslationLanguage(),
        },
      });
    }
  }

  invalidateMessage(accountId: string, messageId: string): void {
    const key = entryKey(accountId, messageId);
    this.transcribeControllers.get(key)?.abort();
    this.transcribeControllers.delete(key);
    this.translateControllers.get(key)?.controller.abort();
    this.translateControllers.delete(key);
    this.translateSeqByKey.delete(key);
    if (this.entries.delete(key)) this.emit();
  }

  clearAccount(accountId: string): void {
    let changed = false;
    for (const [key, controller] of this.transcribeControllers) {
      if (accountOfKey(key) === accountId) {
        controller.abort();
        this.transcribeControllers.delete(key);
      }
    }
    for (const [key, item] of this.translateControllers) {
      if (accountOfKey(key) === accountId) {
        item.controller.abort();
        this.translateControllers.delete(key);
      }
    }
    for (const key of [...this.translateSeqByKey.keys()]) {
      if (accountOfKey(key) === accountId) this.translateSeqByKey.delete(key);
    }
    for (const key of [...this.entries.keys()]) {
      if (accountOfKey(key) === accountId) {
        this.entries.delete(key);
        changed = true;
      }
    }
    if (changed) this.emit();
  }

  close(): void {
    this.closed = true;
    for (const controller of this.transcribeControllers.values()) controller.abort();
    this.transcribeControllers.clear();
    for (const item of this.translateControllers.values()) item.controller.abort();
    this.translateControllers.clear();
    this.translateSeqByKey.clear();
    this.entries.clear();
  }
}
