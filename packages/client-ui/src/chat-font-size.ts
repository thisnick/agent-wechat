import { useSyncExternalStore } from "react";

export const CHAT_FONT_SIZE_STORAGE_KEY = "agentwechat-chat-font-size";

export const CHAT_FONT_SIZES = ["small", "default", "medium", "large", "xlarge", "xxlarge"] as const;
export type ChatFontSize = (typeof CHAT_FONT_SIZES)[number];

export const DEFAULT_CHAT_FONT_SIZE: ChatFontSize = "default";
export const DEFAULT_CHAT_FONT_SIZE_INDEX = CHAT_FONT_SIZES.indexOf(DEFAULT_CHAT_FONT_SIZE);

/** Primary message bubble body size in CSS pixels for each discrete level. */
export const CHAT_FONT_SIZE_PX: Readonly<Record<ChatFontSize, number>> = {
  small: 12,
  default: 13,
  medium: 14,
  large: 16,
  xlarge: 18,
  xxlarge: 20,
};

/** Parses a stored or external chat font size value; returns `null` when invalid. */
export function parseChatFontSize(value: string | null | undefined): ChatFontSize | null {
  if (!value) return null;
  return (CHAT_FONT_SIZES as readonly string[]).includes(value) ? (value as ChatFontSize) : null;
}

/** Returns the 0-based slider step index for a chat font size level. */
export function chatFontSizeIndex(size: ChatFontSize): number {
  const index = CHAT_FONT_SIZES.indexOf(size);
  return index >= 0 ? index : DEFAULT_CHAT_FONT_SIZE_INDEX;
}

/** Maps a slider step index to a clamped chat font size level. */
export function chatFontSizeAt(index: number): ChatFontSize {
  if (!Number.isFinite(index)) return DEFAULT_CHAT_FONT_SIZE;
  const clamped = Math.min(CHAT_FONT_SIZES.length - 1, Math.max(0, Math.round(index)));
  return CHAT_FONT_SIZES[clamped];
}

function readStoredChatFontSize(): ChatFontSize {
  try {
    return parseChatFontSize(globalThis.localStorage?.getItem(CHAT_FONT_SIZE_STORAGE_KEY)) ?? DEFAULT_CHAT_FONT_SIZE;
  } catch {
    return DEFAULT_CHAT_FONT_SIZE;
  }
}

/** Applies the active chat font size attribute to `document.documentElement`. */
export function applyChatFontSize(size: ChatFontSize): void {
  const root = typeof document !== "undefined" ? document.documentElement : null;
  if (!root || typeof root.setAttribute !== "function") return;
  if (size === DEFAULT_CHAT_FONT_SIZE) {
    root.removeAttribute("data-chat-font-size");
  } else {
    root.setAttribute("data-chat-font-size", size);
  }
}

let preference: ChatFontSize = readStoredChatFontSize();
const listeners = new Set<() => void>();
let storageBound = false;

function notify(): void {
  for (const listener of [...listeners]) listener();
}

function apply(next: ChatFontSize): void {
  const changed = next !== preference;
  preference = next;
  applyChatFontSize(next);
  if (changed) notify();
}

function ensureStorageListener(): void {
  if (storageBound || typeof globalThis.addEventListener !== "function") return;
  storageBound = true;
  globalThis.addEventListener("storage", (event: StorageEvent) => {
    if (event.key !== null && event.key !== CHAT_FONT_SIZE_STORAGE_KEY) return;
    const next = event.key === null ? readStoredChatFontSize() : (parseChatFontSize(event.newValue) ?? DEFAULT_CHAT_FONT_SIZE);
    apply(next);
  });
}

/** Current chat font size preference on this device. */
export function currentChatFontSize(): ChatFontSize {
  return preference;
}

/** Updates and persists the device's chat font size preference, applying immediately. */
export function setChatFontSize(next: ChatFontSize): void {
  const normalized = parseChatFontSize(next) ?? DEFAULT_CHAT_FONT_SIZE;
  try {
    if (normalized === DEFAULT_CHAT_FONT_SIZE) {
      globalThis.localStorage?.removeItem(CHAT_FONT_SIZE_STORAGE_KEY);
    } else {
      globalThis.localStorage?.setItem(CHAT_FONT_SIZE_STORAGE_KEY, normalized);
    }
  } catch {
    // Storage can be unavailable; the chosen size still applies until reload.
  }
  apply(normalized);
}

/** Subscribes to in-tab and cross-tab chat font size changes. */
export function subscribeChatFontSize(listener: () => void): () => void {
  ensureStorageListener();
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** React hook returning the active chat font size level and setter. */
export function useChatFontSize(): [ChatFontSize, (next: ChatFontSize) => void] {
  const size = useSyncExternalStore(subscribeChatFontSize, currentChatFontSize, currentChatFontSize);
  return [size, setChatFontSize];
}

ensureStorageListener();
applyChatFontSize(preference);
