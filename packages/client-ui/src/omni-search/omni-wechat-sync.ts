import { type MutableRefObject, useEffect, useRef } from "react";
import type { NativeContact, NativeContactRequest, NativeContactSearch, OfficialAccount } from "@agent-wechat/shared";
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

/**
 * Reconciles a displayed On WeChat person lookup against live `requests` and
 * `contacts` updates without aborting in-flight lookups or wiping results on
 * no-op reloads or unrelated friend requests.
 *
 * Clears the pending stranger-card flag as soon as the contact card closes
 * without reporting a submitted change so no later unrelated friend or request
 * can trigger an unasked-for WeChat lookup.
 */
export function useOmniPersonSync({
  requests,
  contacts,
  foundPerson,
  lookupKey,
  personTargetVisible,
  suspended = false,
  contactChangeVersion = 0,
  pendingPersonRefreshQueryRef,
  cardOpenedForQueryRef,
  onRefreshStart,
  refreshFound,
  invalidateTarget,
}: {
  requests: readonly NativeContactRequest[];
  contacts: readonly NativeContact[];
  foundPerson: NativeContactSearch | null;
  lookupKey: string;
  personTargetVisible: boolean;
  suspended?: boolean;
  contactChangeVersion?: number;
  pendingPersonRefreshQueryRef: MutableRefObject<string | null>;
  cardOpenedForQueryRef?: MutableRefObject<string | null>;
  onRefreshStart?: () => void;
  refreshFound: (target: WechatLookupTarget) => void;
  invalidateTarget: (target: WechatLookupTarget) => void;
}) {
  const prevRequestsRef = useRef(requests);
  const prevContactsRef = useRef(contacts);
  const wasSuspendedRef = useRef(suspended);
  const prevContactChangeVersionRef = useRef(contactChangeVersion);
  const changeObservedRef = useRef(false);
  const reloadSeenAfterChangeRef = useRef(false);

  useEffect(() => {
    const prevRequests = prevRequestsRef.current;
    const prevContacts = prevContactsRef.current;
    const wasSuspended = wasSuspendedRef.current;
    const prevChangeVersion = prevContactChangeVersionRef.current;
    prevRequestsRef.current = requests;
    prevContactsRef.current = contacts;
    wasSuspendedRef.current = suspended;
    prevContactChangeVersionRef.current = contactChangeVersion;

    if (cardOpenedForQueryRef && cardOpenedForQueryRef.current !== lookupKey) {
      cardOpenedForQueryRef.current = null;
    }
    if (pendingPersonRefreshQueryRef.current !== lookupKey) {
      changeObservedRef.current = false;
      reloadSeenAfterChangeRef.current = false;
    }

    const changeReported = contactChangeVersion !== prevChangeVersion;
    if (changeReported) {
      if (pendingPersonRefreshQueryRef.current === lookupKey) {
        changeObservedRef.current = true;
        reloadSeenAfterChangeRef.current = false;
      } else if (cardOpenedForQueryRef?.current === lookupKey) {
        // An in-flight send submitted just before the card closed finished and called changed().
        pendingPersonRefreshQueryRef.current = lookupKey;
        changeObservedRef.current = true;
        reloadSeenAfterChangeRef.current = false;
      }
    }

    // Closing the contact card without a pending post-send reload clears the flag immediately
    // so later unrelated friend or request updates never trigger an unasked-for lookup.
    if (wasSuspended && !suspended && pendingPersonRefreshQueryRef.current === lookupKey && (!changeObservedRef.current || reloadSeenAfterChangeRef.current)) {
      pendingPersonRefreshQueryRef.current = null;
      changeObservedRef.current = false;
      reloadSeenAfterChangeRef.current = false;
    }

    const awaitingDialogOutcome = pendingPersonRefreshQueryRef.current === lookupKey;
    if (!foundPerson) return;

    if (
      !hasFoundPersonStateChanged({
        found: foundPerson,
        prevRequests,
        requests,
        prevContacts,
        contacts,
        awaitingDialogOutcome,
      })
    ) {
      if (!changeReported && awaitingDialogOutcome && changeObservedRef.current && requests !== prevRequests) {
        reloadSeenAfterChangeRef.current = true;
        if (!suspended) {
          pendingPersonRefreshQueryRef.current = null;
          if (cardOpenedForQueryRef) cardOpenedForQueryRef.current = null;
          changeObservedRef.current = false;
          reloadSeenAfterChangeRef.current = false;
        }
      }
      return;
    }

    pendingPersonRefreshQueryRef.current = null;
    if (cardOpenedForQueryRef) cardOpenedForQueryRef.current = null;
    changeObservedRef.current = false;
    reloadSeenAfterChangeRef.current = false;
    if (personTargetVisible) {
      onRefreshStart?.();
      refreshFound("person");
    } else {
      invalidateTarget("person");
    }
  }, [
    requests,
    contacts,
    foundPerson,
    lookupKey,
    personTargetVisible,
    suspended,
    contactChangeVersion,
    pendingPersonRefreshQueryRef,
    cardOpenedForQueryRef,
    onRefreshStart,
    refreshFound,
    invalidateTarget,
  ]);
}
