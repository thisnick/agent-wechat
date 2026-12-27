import { type MutableRefObject, useEffect, useRef } from "react";
import {
  isEventKind,
  type NativeContact,
  type NativeContactRequest,
  type NativeContactSearch,
  type NativeOperation,
  type OfficialAccount,
} from "@agent-wechat/shared";
import type { Connection } from "../connection.ts";
import type { WechatLookupTarget } from "./omni-search-types.ts";

/** Stable structural fingerprint of one friend request's visible/actionable state. */
export function contactRequestSignature(request: NativeContactRequest): string {
  return JSON.stringify([
    request.id,
    request.peerId,
    request.displayName,
    request.direction,
    request.message,
    request.updatedAt,
    request.version,
    request.isContact,
    request.actionable,
    request.history.length,
  ]);
}

/** Structural fingerprint of a friend-request list (invariant to identical-content reloads). */
export function requestsListSignature(requests: readonly NativeContactRequest[]): string {
  return requests.map(contactRequestSignature).sort().join("\n");
}

/** Structural fingerprint of contact membership and labels (invariant to identical-content reloads). */
export function contactsMembershipSignature(contacts: readonly NativeContact[]): string {
  return contacts
    .filter(isFriendContact)
    .map((contact) => JSON.stringify([contact.id, contact.relation ?? "", contact.alias ?? "", contact.displayName]))
    .sort()
    .join("\n");
}

/** Structural fingerprint of followed Official Account IDs. */
export function officialAccountsMembershipSignature(accounts: readonly OfficialAccount[]): string {
  return accounts
    .map((item) => item.id)
    .sort()
    .join("\n");
}

function isFriendContact(contact: NativeContact): boolean {
  return contact.relation === "friend" || contact.relation === undefined;
}

function foldIdentity(value: string | null | undefined): string {
  return value?.trim().toLowerCase() ?? "";
}

function requestMatchesDisplayName(request: NativeContactRequest, foldedName: string): boolean {
  if (!foldedName) return false;
  return foldIdentity(request.displayName) === foldedName || foldIdentity(request.peerId) === foldedName;
}

function contactMatchesDisplayName(contact: NativeContact, foldedName: string): boolean {
  if (!foldedName) return false;
  return foldIdentity(contact.id) === foldedName || foldIdentity(contact.alias) === foldedName || foldIdentity(contact.displayName) === foldedName;
}

/**
 * Returns true only when `requests` or `contacts` genuinely changed in a way
 * that affects the currently displayed `found` WeChat person result.
 *
 * No-op list reloads (new array references with identical items) and unrelated
 * incoming requests from other people return `false` so neither an in-flight
 * refresh nor an unrelated displayed match is discarded.
 */
export function hasFoundPersonStateChanged({
  found,
  prevRequests,
  requests,
  prevContacts,
  contacts,
  awaitingDialogOutcome,
}: {
  found: NativeContactSearch;
  prevRequests: readonly NativeContactRequest[];
  requests: readonly NativeContactRequest[];
  prevContacts: readonly NativeContact[];
  contacts: readonly NativeContact[];
  awaitingDialogOutcome: boolean;
}): boolean {
  const requestsUnchanged = requestsListSignature(prevRequests) === requestsListSignature(requests);
  const contactsUnchanged = contactsMembershipSignature(prevContacts) === contactsMembershipSignature(contacts);
  if (requestsUnchanged && contactsUnchanged) return false;

  const findFriend = (list: readonly NativeContact[], id: string) => list.some((contact) => contact.id === id && isFriendContact(contact));

  if (found.request) {
    const targetReq = found.request;
    if (!requestsUnchanged) {
      const prevReq = prevRequests.find((item) => item.id === targetReq.id || item.peerId === targetReq.peerId);
      const currentReq = requests.find((item) => item.id === targetReq.id || item.peerId === targetReq.peerId);
      if (prevReq && !currentReq) return true;
      if (currentReq && contactRequestSignature(currentReq) !== contactRequestSignature(targetReq)) {
        if (!prevReq || contactRequestSignature(prevReq) !== contactRequestSignature(currentReq)) return true;
      }
    }
    if (!contactsUnchanged) {
      const peerId = found.contactId ?? targetReq.peerId;
      const wasFriend = findFriend(prevContacts, peerId);
      const isFriend = findFriend(contacts, peerId);
      if (found.contactId ? wasFriend && !isFriend : isFriend) return true;
    }
    return false;
  }

  if (found.contactId) {
    const wasFriend = findFriend(prevContacts, found.contactId);
    const isFriend = findFriend(contacts, found.contactId);
    if (wasFriend && !isFriend) return true;
    const hadRequest = prevRequests.some((item) => item.peerId === found.contactId);
    const hasRequest = requests.some((item) => item.peerId === found.contactId);
    if (hadRequest !== hasRequest) return true;
    return false;
  }

  const foldedName = foldIdentity(found.displayName);
  const prevRequestMap = new Map(prevRequests.map((item) => [item.id, contactRequestSignature(item)]));
  for (const item of requests) {
    if (prevRequestMap.get(item.id) === contactRequestSignature(item)) continue;
    if (requestMatchesDisplayName(item, foldedName)) return true;
    // After opening ContactDetailDialog from this stranger row, a new or updated
    // outgoing request belongs to them even when WeChat assigns an opaque stranger peerId.
    if (awaitingDialogOutcome && item.direction === "outgoing") return true;
  }

  const prevFriendIds = new Set(prevContacts.filter(isFriendContact).map((contact) => contact.id));
  for (const contact of contacts) {
    if (!isFriendContact(contact) || prevFriendIds.has(contact.id)) continue;
    if (contactMatchesDisplayName(contact, foldedName)) return true;
    if (awaitingDialogOutcome) return true;
  }

  return false;
}

/** Monotonic signal emitted when `ContactDetailDialog` receives a friend-request send operation. */
export type OmniContactSendEvent = {
  version: number;
  account?: string;
  operationId?: string;
  recipientRef?: string;
  outcome: "accepted" | "succeeded" | "rejected";
};

/** Build the next monotonic `OmniContactSendEvent` from a contact-card send operation. */
export function nextOmniContactSendEvent(
  current: OmniContactSendEvent | undefined,
  account: string,
  operation: Pick<NativeOperation, "id" | "state">,
  recipientRef?: string,
): OmniContactSendEvent {
  const outcome: OmniContactSendEvent["outcome"] =
    operation.state === "failed" || operation.state === "cancelled" ? "rejected" : operation.state === "succeeded" ? "succeeded" : "accepted";
  return {
    version: (current?.version ?? 0) + 1,
    account,
    operationId: operation.id,
    recipientRef,
    outcome,
  };
}

function clearPendingRefs(
  pendingRef: MutableRefObject<string | null>,
  openedRef: MutableRefObject<string | null> | undefined,
  acceptedRef: MutableRefObject<boolean>,
  operationIdRef: MutableRefObject<string | null>,
) {
  pendingRef.current = null;
  if (openedRef) openedRef.current = null;
  acceptedRef.current = false;
  operationIdRef.current = null;
}

/**
 * Reconciles a displayed On WeChat person lookup against live `requests` and
 * `contacts` updates without aborting in-flight lookups or wiping results on
 * no-op reloads or unrelated friend requests.
 *
 * Clears the pending stranger-card flag as soon as the contact card closes
 * without an accepted send operation so no later unrelated friend or request
 * can trigger an unasked-for WeChat lookup. When a send operation is accepted
 * (even while still `queued`), keeps the flag armed across card close until
 * the next outgoing request change arrives — or disarms immediately if the
 * queued operation later fails or cancels via `operation.updated`. When a send
 * operation reports `succeeded`, refreshes the active person lookup once right
 * away even if the friend-request list has not changed yet, and disarms so
 * subsequent list updates do not double-refresh.
 */
export function useOmniPersonSync({
  connection,
  account,
  requests,
  contacts,
  foundPerson,
  lookupKey,
  personTargetVisible,
  suspended = false,
  contactSendEvent,
  pendingPersonRefreshQueryRef,
  cardOpenedForQueryRef,
  onRefreshStart,
  refreshFound,
  invalidateTarget,
}: {
  connection?: Connection;
  account?: string;
  requests: readonly NativeContactRequest[];
  contacts: readonly NativeContact[];
  foundPerson: NativeContactSearch | null;
  lookupKey: string;
  personTargetVisible: boolean;
  suspended?: boolean;
  contactSendEvent?: OmniContactSendEvent;
  pendingPersonRefreshQueryRef: MutableRefObject<string | null>;
  cardOpenedForQueryRef?: MutableRefObject<string | null>;
  onRefreshStart?: () => void;
  refreshFound: (target: WechatLookupTarget) => void;
  invalidateTarget: (target: WechatLookupTarget) => void;
}) {
  const prevRequestsRef = useRef(requests);
  const prevContactsRef = useRef(contacts);
  const wasSuspendedRef = useRef(suspended);
  const prevSendVersionRef = useRef(contactSendEvent?.version ?? 0);
  const sendAcceptedRef = useRef(false);
  const acceptedOperationIdRef = useRef<string | null>(null);
  const terminalFailedOpIdsRef = useRef<Set<string>>(new Set());

  // Disarm a queued send that fails or cancels on the server after (or right before) the card receives HTTP 202.
  useEffect(() => {
    if (!connection || !account) return;
    terminalFailedOpIdsRef.current.clear();
    return connection.session.onEvent?.((event, eventAccount) => {
      if (eventAccount !== account || !isEventKind(event, "operation.updated")) return;
      if (event.data.state !== "failed" && event.data.state !== "cancelled") return;
      const failedIds = terminalFailedOpIdsRef.current;
      failedIds.add(event.data.id);
      if (failedIds.size > 32) {
        const oldest = failedIds.values().next().value;
        if (oldest !== undefined) failedIds.delete(oldest);
      }
      if (!acceptedOperationIdRef.current || event.data.id !== acceptedOperationIdRef.current) return;
      clearPendingRefs(pendingPersonRefreshQueryRef, cardOpenedForQueryRef, sendAcceptedRef, acceptedOperationIdRef);
    });
  }, [connection, account, pendingPersonRefreshQueryRef, cardOpenedForQueryRef]);

  useEffect(() => {
    const prevRequests = prevRequestsRef.current;
    const prevContacts = prevContactsRef.current;
    const wasSuspended = wasSuspendedRef.current;
    const prevSendVersion = prevSendVersionRef.current;
    const sendVersion = contactSendEvent?.version ?? 0;
    prevRequestsRef.current = requests;
    prevContactsRef.current = contacts;
    wasSuspendedRef.current = suspended;
    prevSendVersionRef.current = sendVersion;

    const refreshOrInvalidate = () => {
      clearPendingRefs(pendingPersonRefreshQueryRef, cardOpenedForQueryRef, sendAcceptedRef, acceptedOperationIdRef);
      if (personTargetVisible) {
        onRefreshStart?.();
        refreshFound("person");
      } else {
        invalidateTarget("person");
      }
    };

    if (cardOpenedForQueryRef && cardOpenedForQueryRef.current !== lookupKey) {
      cardOpenedForQueryRef.current = null;
    }
    if (pendingPersonRefreshQueryRef.current !== lookupKey) {
      pendingPersonRefreshQueryRef.current = null;
      sendAcceptedRef.current = false;
      acceptedOperationIdRef.current = null;
    }

    const sendMatchesAccount = !contactSendEvent?.account || !account || contactSendEvent.account === account;
    const sendMatchesRecipient =
      !contactSendEvent?.recipientRef || (Boolean(foundPerson?.recipientRef) && contactSendEvent.recipientRef === foundPerson?.recipientRef);
    if (sendVersion !== prevSendVersion && contactSendEvent && sendMatchesAccount && sendMatchesRecipient) {
      const alreadyFailed = Boolean(contactSendEvent.operationId && terminalFailedOpIdsRef.current.has(contactSendEvent.operationId));
      const matchesActiveCard = pendingPersonRefreshQueryRef.current === lookupKey || cardOpenedForQueryRef?.current === lookupKey;
      if (contactSendEvent.outcome === "succeeded") {
        if (matchesActiveCard) {
          if (foundPerson) {
            refreshOrInvalidate();
            return;
          }
          clearPendingRefs(pendingPersonRefreshQueryRef, cardOpenedForQueryRef, sendAcceptedRef, acceptedOperationIdRef);
        }
      } else if (contactSendEvent.outcome === "accepted" && !alreadyFailed) {
        if (matchesActiveCard) {
          pendingPersonRefreshQueryRef.current = lookupKey;
          sendAcceptedRef.current = true;
          acceptedOperationIdRef.current = contactSendEvent.operationId ?? null;
        }
      } else {
        clearPendingRefs(pendingPersonRefreshQueryRef, cardOpenedForQueryRef, sendAcceptedRef, acceptedOperationIdRef);
      }
    }

    // Closing the contact card without an accepted send clears the pending flag immediately
    // so later unrelated friend or request updates never trigger an unasked-for lookup.
    if (wasSuspended && !suspended && pendingPersonRefreshQueryRef.current === lookupKey && !sendAcceptedRef.current) {
      pendingPersonRefreshQueryRef.current = null;
      acceptedOperationIdRef.current = null;
    }

    const awaitingDialogOutcome = pendingPersonRefreshQueryRef.current === lookupKey;
    if (!foundPerson) return;

    if (!hasFoundPersonStateChanged({ found: foundPerson, prevRequests, requests, prevContacts, contacts, awaitingDialogOutcome })) {
      return;
    }

    refreshOrInvalidate();
  }, [
    account,
    requests,
    contacts,
    foundPerson,
    lookupKey,
    personTargetVisible,
    suspended,
    contactSendEvent,
    pendingPersonRefreshQueryRef,
    cardOpenedForQueryRef,
    onRefreshStart,
    refreshFound,
    invalidateTarget,
  ]);
}
