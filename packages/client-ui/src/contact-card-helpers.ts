import {
  NativeApiError,
  type MessageSummary,
  type NativeContact,
  type NativeSendIntent,
  type NativeThread,
  type NativeWeChatClient,
} from "@agent-wechat/shared";

export type ContactCardSummary = Extract<MessageSummary, { kind: "contact_card" }>;

/** Terminal or timed-out outcome of a contact-card send intent. */
export class ContactCardSendError extends Error {
  /** True only when the server confirmed the send failed or was cancelled before acceptance. */
  readonly retryable: boolean;
  readonly code?: string;
  constructor(message: string, retryable: boolean, code?: string) {
    super(message);
    this.name = "ContactCardSendError";
    this.retryable = retryable;
    this.code = code;
  }
}

/**
 * Whether retrying should mint a fresh idempotency key instead of inspecting or
 * replaying the previous send intent.
 */
export function shouldResetContactCardSendKey(
  error: unknown,
  hadSendId: boolean,
): boolean {
  if (error instanceof ContactCardSendError) return error.retryable;
  if (
    !hadSendId &&
    error instanceof NativeApiError &&
    error.status >= 400 &&
    error.status < 500 &&
    error.status !== 408 &&
    error.status !== 429 &&
    error.code !== "idempotency_conflict" &&
    error.code !== "operation_in_progress"
  ) {
    return true;
  }
  return false;
}

export type WaitContactCardSendOptions = {
  signal?: AbortSignal;
  timeoutMs?: number;
  pollMs?: number;
  pause?: (ms: number, signal: AbortSignal) => Promise<void>;
  formatErrorCode?: (code: string) => string;
  fallbackMessage?: string;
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
 * Poll a contact-card send intent until it settles or times out.
 * Distinguishes definitive failures (`failed` / `cancelled`) from uncertain
 * outcomes (`needs_review` or polling timeout while `queued` / `submitting`).
 */
export async function waitContactCardSend(
  client: Pick<NativeWeChatClient, "send">,
  account: string,
  initial: NativeSendIntent,
  options: WaitContactCardSendOptions = {},
): Promise<NativeSendIntent> {
  const {
    signal,
    timeoutMs = 30_000,
    pollMs = 300,
    pause = defaultPause,
    formatErrorCode,
    fallbackMessage = "Contact card could not be sent.",
  } = options;
  let current = initial;
  const deadline = Date.now() + timeoutMs;
  const waitSignal = signal ?? new AbortController().signal;
  while (
    (current.state === "queued" || current.state === "submitting") &&
    Date.now() < deadline
  ) {
    await pause(pollMs, waitSignal);
    waitSignal.throwIfAborted();
    current = await client.send(account, current.id, signal);
  }
  if (current.state === "accepted") return current;
  const code = current.errorCode?.trim() || undefined;
  const message =
    code && formatErrorCode ? formatErrorCode(code) : fallbackMessage;
  if (current.state === "failed" || current.state === "cancelled") {
    throw new ContactCardSendError(message, true, code);
  }
  throw new ContactCardSendError(fallbackMessage, false, code);
}

export type ShareCardTarget = {
  summary: ContactCardSummary;
  contactId: string;
  previewMessageId?: string;
};

export type ShareCardAttempt = {
  key: string;
  sendId?: string;
};

/** Stable attempt key persisted across Share dialog opens for one account session. */
export function shareCardAttemptKey(
  account: string,
  threadId: string,
  target: Pick<ShareCardTarget, "contactId">,
): string {
  return `${account}\0${threadId}\0${target.contactId}`;
}

export type ContactCardDraft = {
  key: string;
  contactId: string;
  summary: ContactCardSummary;
  sendId?: string;
  busy?: boolean;
  error?: string;
};

/** Whether a contact username can be used to construct a fresh type-42 contact card. */
export function isShareableContactId(username: string | null | undefined): boolean {
  if (!username) return false;
  const trimmed = username.trim();
  if (
    !trimmed ||
    trimmed.length > 256 ||
    /\s/.test(trimmed) ||
    trimmed === "filehelper" ||
    trimmed.endsWith("@chatroom") ||
    trimmed.endsWith("@im.chatroom") ||
    trimmed.endsWith("@openim") ||
    trimmed.endsWith("@kefu.openim") ||
    trimmed.endsWith("@stranger")
  ) {
    return false;
  }
  return true;
}

/** Whether a saved contact row represents an Official / Business account. */
export function isOfficialAccountContact(contact: Pick<NativeContact, "id" | "classification">): boolean {
  return (
    contact.classification?.category === "business" ||
    contact.id.startsWith("gh_") ||
    contact.id === "weixin"
  );
}

/** Card kind for an Official / Business account, or null for non-business contacts. */
export function officialAccountCardKind(
  contact: Pick<NativeContact, "id" | "classification">,
): "official_account" | "photo_account" | null {
  if (!isOfficialAccountContact(contact)) return null;
  return contact.classification?.businessKind === "photo_account"
    ? "photo_account"
    : "official_account";
}

/** Whether a saved contact row should appear in the composer Share Contact picker. */
export function isShareableContact(contact: Pick<NativeContact, "id" | "classification" | "relation">): boolean {
  if (!isShareableContactId(contact.id)) return false;
  if (contact.relation && contact.relation !== "friend") return false;
  const category = contact.classification?.category;
  if (
    category === "group" ||
    category === "system" ||
    category === "openim" ||
    category === "openim_customer_service"
  ) {
    return false;
  }
  return true;
}

/** Clean secondary subline for a contact card; never reveals opaque `@stranger` tokens. */
export function contactCardSubline(summary: ContactCardSummary): string | undefined {
  const cert = summary.certInfo?.trim();
  if (cert) return cert;
  const alias = summary.alias?.trim();
  if (alias) return alias;
  const region = summary.region?.trim();
  if (region) return region;
  const username = summary.username?.trim();
  if (summary.nickname?.trim() && username && !username.endsWith("@stranger")) {
    return username;
  }
  return undefined;
}

export type MessageSenderCardTarget = {
  senderId: string;
  groupId?: string;
};

/** Resolve the contact-card target for clicking a message's sender avatar, or null if unavailable. */
export function messageSenderCardTarget(
  message: {
    threadId: string;
    senderId?: string | null;
    direction?: string | null;
  },
  ownUsername?: string | null,
  thread?: Pick<NativeThread, "kind" | "classification"> | null,
): MessageSenderCardTarget | null {
  if (message.direction !== "incoming") return null;
  const threadId = message.threadId.trim();
  if (!threadId) return null;
  const isGroup =
    thread?.kind === "group" ||
    thread?.classification?.category === "group" ||
    threadId.endsWith("@chatroom") ||
    threadId.endsWith("@im.chatroom") ||
    threadId.endsWith("@qy_g");
  if (
    !isGroup &&
    (thread?.kind === "system" ||
      thread?.classification?.category === "system")
  ) {
    return null;
  }
  const senderId = isGroup
    ? (message.senderId?.trim() ?? "")
    : message.senderId?.trim() || threadId;
  if (!senderId) return null;
  const own = ownUsername?.trim() || "";
  if (
    senderId === "filehelper" ||
    senderId === "weixin" ||
    (own && senderId === own) ||
    senderId.endsWith("@chatroom") ||
    senderId.endsWith("@im.chatroom") ||
    senderId.endsWith("@qy_g")
  ) {
    return null;
  }
  return isGroup ? { senderId, groupId: threadId } : { senderId };
}

/** Build a uniform ContactCardSummary from a saved contact row (or fallback display info). */
export function contactToCardSummary(
  contact: {
    id: string;
    displayName?: string | null;
    nickname?: string | null;
    alias?: string | null;
    classification?: NativeContact["classification"];
  },
  options: { isSelf?: boolean } = {},
): ContactCardSummary {
  const cardKind: ContactCardSummary["cardKind"] =
    officialAccountCardKind({
      id: contact.id,
      classification: contact.classification,
    }) ?? "personal";
  // Never leak a private remark on a shared card; prefer public nickname when available.
  const nickname = contact.nickname?.trim() || contact.displayName?.trim() || contact.id;
  return {
    kind: "contact_card",
    cardKind,
    nickname,
    username: contact.id,
    alias: contact.alias?.trim() || undefined,
    contactId: contact.id,
    isSelf: options.isSelf ? true : undefined,
    avatarAvailable: true,
  };
}
