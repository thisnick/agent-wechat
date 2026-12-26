import {
  isClawBotChat,
  NativeApiError,
  WECHAT_APP_SUBTYPE,
  WECHAT_MESSAGE_TYPE,
  type MessageForwardMode,
  type NativeMessage,
  type NativeOperation,
  type NativeWeChatClient,
} from "@agent-wechat/shared";
import { isDefiniteAdmissionRefusal } from "./admission-errors.ts";
import { t } from "./i18n.ts";
import { messageSummary } from "./thread-preview.ts";

const FORWARDABLE_APP_SUBTYPES = new Set([1, 3, 4, 5, 6, 8, 19, 24, 33, 36, 50, 51, 53, 57, 63, 68, 82, 87, 92, 93, 101, 105, 111, 130, 132, 135, 139]);

/** Whether a single stored message can be forwarded. */
export function canForwardMessage(message: Pick<NativeMessage, "type" | "appMessageType" | "recall" | "summary">): boolean {
  if (message.recall) return false;
  if (message.type >= 10000) return false;
  if (message.type === 34 || message.type === 35 || message.type === 50 || message.type === 66) {
    return false;
  }
  if (message.type === 42 || message.type === 67) {
    if (message.summary?.kind === "contact_card" && message.summary.cardKind === "wecom") {
      return false;
    }
    return true;
  }
  if ([1, 3, 43, 47, 48].includes(message.type)) {
    return true;
  }
  if (message.type === 49) {
    return typeof message.appMessageType === "number" && FORWARDABLE_APP_SUBTYPES.has(message.appMessageType);
  }
  return false;
}

/** Whether a message can be included inside a combine-and-forward (`49/19`) record. */
export function canCombineMessage(message: Pick<NativeMessage, "type" | "appMessageType" | "recall" | "summary">): boolean {
  if (!canForwardMessage(message)) return false;
  // Contact cards (42 personal/OA, 67 customer support) can be forwarded one-by-one, never combined.
  if (message.type === 42 || message.type === 67) return false;
  return true;
}

/** Whether a ClawBot chat takes what forwarding this message on its own sends: text, an image, a video or a file. */
function clawBotTakes(message: Pick<NativeMessage, "type" | "appMessageType">): boolean {
  if (message.type === WECHAT_MESSAGE_TYPE.APP)
    return message.appMessageType === WECHAT_APP_SUBTYPE.FILE || message.appMessageType === WECHAT_APP_SUBTYPE.QUOTE_REPLY;
  return message.type === WECHAT_MESSAGE_TYPE.TEXT || message.type === WECHAT_MESSAGE_TYPE.IMAGE || message.type === WECHAT_MESSAGE_TYPE.VIDEO;
}

/** Whether these messages can be forwarded to this chat in this way. */
export function canForwardTo(chat: string, mode: MessageForwardMode, messages: readonly Pick<NativeMessage, "type" | "appMessageType">[]): boolean {
  return !isClawBotChat(chat) || (mode === "separate" && messages.every(clawBotTakes));
}

/** Terminal or timed-out outcome of a message-forward operation. */
export class ForwardError extends Error {
  /** True only when the server confirmed failure/cancellation with zero remote acceptance. */
  readonly retryable: boolean;
  readonly code?: string;
  readonly partial: boolean;
  constructor(message: string, retryable: boolean, code?: string, partial = false) {
    super(message);
    this.name = "ForwardError";
    this.retryable = retryable;
    this.code = code;
    this.partial = partial;
  }
}

export type ForwardAttempt = {
  key: string;
  operationId?: string;
};

/** Stable attempt key persisted across Forward dialog opens for one account session. */
export function forwardAttemptKey(
  account: string,
  destination: string,
  mode: MessageForwardMode,
  messageIds: readonly string[],
  title?: string,
  note?: string,
): string {
  return JSON.stringify([account, destination, mode, messageIds, title?.trim() || "", note || ""]);
}

/**
 * Whether retrying should mint a fresh idempotency key instead of inspecting or
 * replaying the previous forward operation.
 */
export function shouldResetForwardKey(error: unknown, hadOperationId: boolean): boolean {
  if (error instanceof ForwardError) return error.retryable;
  if (error instanceof NativeApiError && (error.status === 404 || error.status === 410)) {
    return true;
  }
  if (!hadOperationId && isDefiniteAdmissionRefusal(error)) {
    return true;
  }
  return false;
}

export type WaitForwardOperationOptions = {
  signal?: AbortSignal;
  timeoutMs?: number;
  pollMs?: number;
  pause?: (ms: number, signal: AbortSignal) => Promise<void>;
  formatErrorCode?: (code: string) => string;
  fallbackMessage?: string;
  uncertainMessage?: string;
};

function defaultPause(ms: number, signal: AbortSignal): Promise<void> {
  return new Promise((resolve) => {
    if (signal.aborted) {
      resolve();
      return;
    }
    const done = () => {
      clearTimeout(timer);
      signal.removeEventListener("abort", done);
      resolve();
    };
    const timer = setTimeout(done, ms);
    signal.addEventListener("abort", done, { once: true });
  });
}

/**
 * Poll a `message_forward` operation until it settles or times out.
 * Distinguishes definitive pre-acceptance failures (`failed`/`cancelled` with `partial !== true`)
 * from partial or uncertain outcomes (`needs_review` or timeout), which must keep the same key.
 */
export async function waitForwardOperation(
  client: Pick<NativeWeChatClient, "operation">,
  account: string,
  initial: NativeOperation,
  options: WaitForwardOperationOptions = {},
): Promise<NativeOperation> {
  const {
    signal,
    timeoutMs = 30_000,
    pollMs = 300,
    pause = defaultPause,
    formatErrorCode,
    fallbackMessage = "Could not forward messages.",
    uncertainMessage = "Forward status is uncertain. Check the destination chat before trying again.",
  } = options;
  let current = initial;
  const deadline = Date.now() + timeoutMs;
  const waitSignal = signal ?? new AbortController().signal;
  while ((current.state === "queued" || current.state === "running" || current.state === "submitting") && Date.now() < deadline) {
    await pause(pollMs, waitSignal);
    waitSignal.throwIfAborted();
    current = await client.operation(account, current.id, signal);
  }
  if (current.state === "succeeded") return current;
  const res = current.result && typeof current.result === "object" && !Array.isArray(current.result) ? (current.result as Record<string, unknown>) : {};
  const partial = res.partial === true;
  const code = typeof res.code === "string" && res.code.trim() ? res.code.trim() : undefined;
  const formatted = code && formatErrorCode ? formatErrorCode(code) : undefined;
  if ((current.state === "failed" || current.state === "cancelled") && !partial) {
    throw new ForwardError(formatted ?? fallbackMessage, true, code, false);
  }
  throw new ForwardError(partial ? (formatted ?? uncertainMessage) : uncertainMessage, false, code, partial);
}

/** Short single-line localized label describing a message inside the forward preview list. */
export function forwardMessagePreviewText(message: NativeMessage): string {
  const body = message.body?.trim();
  if (message.type === 49 && message.appMessageType === 6 && body) {
    return `${t("threadPreview.labelFile")}: ${body}`.replace(/\s+/g, " ").slice(0, 140);
  }
  return messageSummary(message, null).text.slice(0, 140);
}
