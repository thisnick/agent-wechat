import { isCancelledError, type QueryClient } from "@tanstack/react-query";
import { NativeApiError, type NativeOperation } from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import { pause } from "./session.ts";
import type { ContactChange, ContactDetailActions, ContactPrivacySnapshot } from "./contact-privacy.ts";
import { contactKey, type ContactSnapshot } from "./contact-queries.ts";

export type EditField = "privacy" | "remark" | "description" | "labels" | "star" | "block";
export type SaveState = "saving" | "syncing" | "unsynced" | "saved" | "failed" | "uncertain";
export type EditChange = Extract<ContactChange, { action: EditField }>;

const EDIT_ACTIONS: ReadonlySet<string> = new Set(["privacy", "remark", "description", "labels", "star", "block"]);

/** The submission's outcome is unknown: only Check (or Retry with the same key) may continue it. */
export class EditUncertain extends Error {
  readonly change: EditChange;
  constructor(change: EditChange) {
    super("contact_edit_uncertain");
    this.change = change;
  }
}

/** Another submission's outcome is still unknown; this edit waits and is not sent. */
export class EditBlocked extends Error {
  constructor() {
    super("contact_edit_blocked");
  }
}

/** WeChat answered and the change was not applied. */
export class EditFailed extends Error {
  readonly operation: NativeOperation;
  constructor(operation: NativeOperation) {
    super("contact_edit_failed");
    this.operation = operation;
  }
}

export const isEdit = (change: ContactChange | null | undefined): change is EditChange => !!change && EDIT_ACTIONS.has(change.action);

/** A stored submission that hasn't reached a final outcome. */
export const unsettled = (change: ContactChange | null | undefined): change is EditChange =>
  isEdit(change) && !["succeeded", "failed", "cancelled"].includes(change.operation?.state ?? "");

/** Whether an accepted operation is waiting for contact sync to project into the profile. */
export function operationAwaitsContactSync(operation: NativeOperation): boolean {
  const result = operation.result as { profileProjection?: unknown } | null;
  return result?.profileProjection === "awaiting_contact_sync";
}

/**
 * The one receipt slot a contact's friend edits share. A submission writes, updates
 * or clears it only while the slot is free, settled, or already holds its own key, so
 * an edit queued behind one whose outcome is unknown can't erase that receipt.
 */
export function editReceipts(
  cache: {
    readState<T>(account: string, id: string): T | undefined;
    writeState(account: string, id: string, value: unknown): void;
  },
  account: string,
  contactId: string,
) {
  const id = `contact-change:privacy:${contactId}`;
  return {
    /** A submission of unknown outcome left by an earlier card, if any. */
    restore(): EditChange | null {
      const stored = cache.readState<ContactChange>(account, id);
      return unsettled(stored) ? stored : null;
    },
    write(change: EditChange, value: EditChange | null) {
      const stored = cache.readState<ContactChange>(account, id);
      if (unsettled(stored) && stored.key !== change.key) throw new EditBlocked();
      cache.writeState(account, id, value);
    },
  };
}

/** The card closing or the account changing ended a read; neither is a failed save. */
export const interrupted = (error: unknown) => isCancelledError(error) || (error instanceof DOMException && error.name === "AbortError");
export const rejected = (error: unknown) =>
  error instanceof NativeApiError && error.status >= 400 && error.status < 500 && error.code !== "idempotency_conflict" && ![408, 429].includes(error.status);
/** A newer version or a queued edit: worth one fresh read and another attempt. */
export const retryLater = (error: unknown) =>
  error instanceof NativeApiError && ["stale_contact_privacy", "contact_privacy_pending"].includes(error.code ?? "");
/** Following an accepted operation outlives the card, like the receipt it updates. */
export const NEVER = new AbortController().signal;

export type ContactEditRunner = {
  submitEdit: (change: EditChange) => Promise<NativeOperation>;
  settle: (change: EditChange, first: NativeOperation) => Promise<NativeOperation>;
  attempt: (build: (snapshot: ContactPrivacySnapshot) => EditChange | null) => Promise<NativeOperation | null>;
  readFresh: () => Promise<ContactSnapshot>;
  refresh: () => void;
};

/** Build the shared submission, operation-settling, and fresh-read runner for one contact card. */
export function createContactEditRunner({
  connection,
  account,
  friendId,
  actions,
  read,
  changed,
}: {
  connection: Connection;
  account: string;
  friendId: string | null;
  actions: ContactDetailActions;
  read: (signal: AbortSignal) => Promise<ContactSnapshot>;
  changed: () => void;
}): ContactEditRunner {
  const queries = connection.session.contactQueries;
  const queryClient: QueryClient = queries.client;
  const client = connection.session.client;
  const id = friendId ?? "";
  const key = contactKey(account, id);
  const receipts = editReceipts(connection.cache, account, id);

  function refresh() {
    if (friendId) queries.invalidate(account, friendId);
  }

  async function readFresh(): Promise<ContactSnapshot> {
    for (let tries = 0; ; tries++) {
      const before = queryClient.getQueryState(key)?.dataUpdateCount ?? 0;
      try {
        const snapshot = await queryClient.fetchQuery({ queryKey: key, queryFn: () => read(NEVER), staleTime: 0 });
        const after = queryClient.getQueryState(key)?.dataUpdateCount ?? 0;
        // Unmounting useQuery cancels an in-flight refetch with revert=true, resolving fetchQuery with stale cached data.
        if (after === before && tries < 2) continue;
        return snapshot;
      } catch (error) {
        if (tries >= 2 || !isCancelledError(error)) throw error;
      }
    }
  }

  async function current(): Promise<ContactPrivacySnapshot> {
    const state = queryClient.getQueryState<ContactSnapshot>(key);
    const snapshot = !state?.data || state.isInvalidated || state.fetchStatus === "fetching" ? await readFresh() : state.data;
    if (!snapshot) throw new NativeApiError(409, "contact_privacy_unresolved");
    return snapshot;
  }

  async function settle(change: EditChange, first: NativeOperation): Promise<NativeOperation> {
    let operation = first;
    try {
      while (["queued", "running"].includes(operation.state)) {
        receipts.write(change, { ...change, operation });
        await pause(800, NEVER);
        operation = await client.operation(account, operation.id);
      }
    } catch {
      throw new EditUncertain({ ...change, operation });
    }
    if (operation.state === "needs_review") {
      receipts.write(change, { ...change, operation });
      throw new EditUncertain({ ...change, operation });
    }
    receipts.write(change, null);
    changed();
    if (operation.state !== "succeeded") throw new EditFailed(operation);
    return operation;
  }

  async function submitEdit(change: EditChange): Promise<NativeOperation> {
    receipts.write(change, change);
    await connection.cache.flush();
    let operation: NativeOperation;
    try {
      operation = await actions.submit(change);
    } catch (error) {
      if (!rejected(error)) throw new EditUncertain(change);
      receipts.write(change, null);
      throw error;
    }
    return settle(change, operation);
  }

  async function attempt(build: (snapshot: ContactPrivacySnapshot) => EditChange | null) {
    for (let tries = 0; ; tries++) {
      const change = build(await current());
      if (!change) return null;
      try {
        return await submitEdit(change);
      } catch (error) {
        if (tries >= 2 || !retryLater(error)) throw error;
        refresh();
      }
    }
  }

  return { submitEdit, settle, attempt, readFresh, refresh };
}
