import {
  NativeApiError,
  type NativeContactLabelRef,
  type NativeContactPrivacySettings,
  type NativeContactRequest,
  type NativeContactSearch,
  type NativeContactSearchRequest,
  type NativeOperation,
} from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import { t } from "./i18n.ts";

export type ContactPrivacy = NativeContactPrivacySettings;
/**
 * Settings and the account-bound version read from a contact's `privacy` and `privacyVersion`,
 * with the remark, star/block flags and labels read alongside them. The version guards all
 * `PATCH /contacts/{id}` edits, including WeCom contacts (where `privacy` is `null`).
 */
export type ContactPrivacySnapshot = {
  privacy: ContactPrivacy | null;
  version: string;
  remark: string | null;
  description: string | null;
  remarkImageRevision: string | null;
  remarkPending: boolean;
  starred: boolean;
  blocked: boolean;
  labels: NativeContactLabelRef[];
};
/** The daemon's limit for a remark, in UTF-8 bytes after trimming. */
export const MAX_CONTACT_REMARK_BYTES = 256;
/** The daemon's limit for a private description, in UTF-8 bytes after normalizing CRLF and trimming. */
export const MAX_CONTACT_DESCRIPTION_BYTES = 4096;
/** The daemon's input size limit for a private remark image (10 MiB). */
export const MAX_CONTACT_REMARK_IMAGE_BYTES = 10 * 1024 * 1024;
/** WeChat confirms a saved remark through a separate lookup that no event announces. */
export const REMARK_POLL_MS = 2_000;
export const REMARK_POLL_LIMIT = 30;
/** Friend edits save on their own: privacy after a short pause, text once typing stops. */
export const PRIVACY_AUTOSAVE_MS = 300;
export const REMARK_AUTOSAVE_MS = 800;
export const DESCRIPTION_AUTOSAVE_MS = 800;
/** How long a field says "Saved" after its change is confirmed. */
export const SAVED_FLASH_MS = 2_000;
export const defaultContactPrivacy = (): ContactPrivacy => ({
  chatsOnly: false,
  hideMyPosts: false,
  hideTheirPosts: false,
});
export function sameContactPrivacy(a: ContactPrivacy, b: ContactPrivacy) {
  return a.chatsOnly === b.chatsOnly && a.hideMyPosts === b.hideMyPosts && a.hideTheirPosts === b.hideTheirPosts;
}
export type ContactChange = { key: string; operation?: NativeOperation } & (
  | {
      action: "send";
      input: {
        recipientRef: string;
        message: string;
        privacy?: ContactPrivacy;
      };
    }
  | {
      action: "accept";
      requestId: string;
      version: string;
      privacy?: ContactPrivacy;
    }
  | { action: "delete"; requestId: string; version: string }
  | { action: "remove"; contactId: string }
  | {
      action: "privacy";
      contactId: string;
      input: { privacy: ContactPrivacy; expectedVersion: string };
    }
  | {
      action: "remark";
      contactId: string;
      /** `null` clears the remark. */
      input: { remark: string | null; expectedVersion: string };
    }
  | {
      action: "description";
      contactId: string;
      /** `null` clears the private description. */
      input: { description: string | null; expectedVersion: string };
    }
  | {
      action: "labels";
      contactId: string;
      input: { labelIds: number[]; expectedVersion: string };
    }
  | {
      action: "star";
      contactId: string;
      input: { starred: boolean; expectedVersion: string };
    }
  | {
      action: "block";
      contactId: string;
      input: { blocked: boolean; expectedVersion: string };
    }
);
/** Older pending receipts predate frozen targets and privacy choices. Keep their wire inputs unchanged. */
export function restoreContactChange(
  saved: ContactChange | undefined,
  target: { requestId?: string; version?: string; contactId?: string },
): ContactChange | undefined {
  if (!saved) return saved;
  if (saved.action === "accept" || saved.action === "delete")
    return {
      ...saved,
      requestId: saved.requestId ?? target.requestId!,
      version: saved.version ?? target.version!,
    };
  if (saved.action === "remove") return { ...saved, contactId: saved.contactId ?? target.contactId! };
  return saved;
}
/** Decide which card view Add contact opens from a search result, or null to show an error. */

/** Whether a contact ID is a WeCom (`@openim`) person rather than an ordinary or customer-service ID. */
export function isWecomContactId(id: string): boolean {
  return id.endsWith("@openim") && id.length > "@openim".length && !id.slice(0, -"@openim".length).includes("@");
}

/**
 * Build the `searchContacts` input for a contact card lookup.
 * WeCom (`@openim`) lookups use the exact `@openim` ID and pass `groupId` when opened from
 * an ordinary `@chatroom` group; ordinary lookups omit `groupId` (`wecom_contact_required`).
 */
export function contactSearchRequest(contact: { id: string; groupId?: string | null }, alias?: string | null): string | NativeContactSearchRequest {
  if (isWecomContactId(contact.id)) {
    const groupId = contact.groupId?.trim();
    const isOrdinaryGroup =
      !!groupId && groupId.endsWith("@chatroom") && groupId.length > "@chatroom".length && !groupId.slice(0, -"@chatroom".length).includes("@");
    return isOrdinaryGroup ? { query: contact.id, groupId } : contact.id;
  }
  return alias || contact.id;
}

/** Format a `searchContacts` failure for the contact card and omni-search. */
export function contactDiscoveryError(error: unknown): string {
  if (error instanceof NativeApiError) {
    if (error.code === "contact_discovery_rejected") return t("contactsUi.discoveryRejected");
    if (error.code === "wecom_context_required") return t("contactsUi.wecomContextRequired");
  }
  return t("contactsUi.discoveryUnavailable");
}

export function contactSearchTransition(result: NativeContactSearch): { request: NativeContactRequest } | { discovery: NativeContactSearch } | null {
  if (result.request && (result.request.actionable || result.request.isContact)) {
    return { request: result.request };
  }
  if (result.recipientRef) return { discovery: result };
  return null;
}
export const contactChangeActions = {
  send: "send_request",
  accept: "accept_request",
  delete: "delete_request",
  remove: "remove_contact",
  privacy: "update_privacy",
  remark: "update_remark",
  description: "update_description",
  labels: "set_labels",
  star: "star",
  block: "block",
} as const;
/** Whether a change is sent with its key, so a lost reply can be looked up by it. The others are safe to send again. */
export const keyedContactChange = (action: ContactChange["action"]) => action === "send" || action === "accept";
/** The dialog keeps frozen inputs here so an inspected retry cannot change its intent. */
export interface ContactDetailActions {
  submit(change: ContactChange): Promise<NativeOperation>;
}
/** Translate card actions to the typed SDK without changing frozen intent inputs. */
export function contactDetailActions(connection: Connection, account: string): ContactDetailActions {
  const client = connection.session.client;
  return {
    submit: (change) => {
      switch (change.action) {
        case "send":
          return client.sendContactRequest(account, change.input, change.key);
        case "accept":
          return client.acceptContactRequest(account, change.requestId, { expectedVersion: change.version, privacy: change.privacy }, change.key);
        // These set a value or delete local history, so they take no key.
        case "delete":
          return client.deleteContactRequest(account, change.requestId, change.version);
        case "remove":
          return client.removeContact(account, change.contactId);
        case "privacy":
        case "remark":
        case "description":
        case "labels":
        case "star":
        case "block":
          return client.updateContact(account, change.contactId, change.input);
      }
    },
  };
}

/** Read-only reconciliation for a canonical snapshot still waiting on contact sync. */
export async function readContactPrivacyWithPendingRetry<T = ContactPrivacySnapshot | undefined>(
  read: (signal: AbortSignal) => Promise<T>,
  signal: AbortSignal,
  options: {
    timeoutMs?: number;
    pending?: () => void;
    wait?: (milliseconds: number, signal: AbortSignal) => Promise<void>;
  } = {},
): Promise<T> {
  const deadline = new AbortController();
  const active = AbortSignal.any([signal, deadline.signal]);
  const timer = setTimeout(() => deadline.abort(), options.timeoutMs ?? 10_000);
  const delays = [250, 500, 1000, 1500, 2000, 2000, 2500];
  const wait =
    options.wait ??
    ((milliseconds: number, waiting: AbortSignal) =>
      new Promise<void>((resolve) => {
        if (waiting.aborted) {
          resolve();
          return;
        }
        const done = () => {
          clearTimeout(pause);
          waiting.removeEventListener("abort", done);
          resolve();
        };
        const pause = setTimeout(done, milliseconds);
        waiting.addEventListener("abort", done, { once: true });
      }));
  let lastPending: NativeApiError | undefined;
  try {
    for (let attempt = 0; ; attempt++) {
      active.throwIfAborted();
      try {
        const value = await read(active);
        active.throwIfAborted();
        return value;
      } catch (error) {
        active.throwIfAborted();
        if (!(error instanceof NativeApiError) || error.status !== 409 || error.code !== "contact_privacy_pending") throw error;
        lastPending = error;
        options.pending?.();
        if (attempt === delays.length) throw error;
        await wait(delays[attempt], active);
      }
    }
  } catch (error) {
    if (signal.aborted) signal.throwIfAborted();
    if (deadline.signal.aborted && lastPending) throw lastPending;
    throw error;
  } finally {
    clearTimeout(timer);
  }
}
