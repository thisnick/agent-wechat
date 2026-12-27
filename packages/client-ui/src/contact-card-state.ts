import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { NativeApiError, type NativeGroupMember, type NativeOperation } from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import { t } from "./i18n.ts";
import { pause, readableError } from "./session.ts";
import {
  contactToCardSummary,
  isOfficialAccountContact,
  isShareableContactId,
  officialAccountCardKind,
  type ContactCardSummary,
  type ShareCardTarget,
} from "./contact-card-helpers.ts";
import { contactCardLabel } from "./message-summary-text.ts";
import {
  contactChangeActions,
  contactDetailActions,
  contactDiscoveryError,
  contactSearchRequest,
  contactSearchTransition,
  defaultContactPrivacy,
  keyedContactChange,
  restoreContactChange,
  type ContactChange,
  type ContactPrivacy,
} from "./contact-privacy.ts";
import { isEdit } from "./contact-edit-runner.ts";
import { useContactEditor } from "./contact-editor.ts";
import { requestLabel, type RequestSelection } from "./contact-requests.tsx";
import { usePeople } from "./session-people.ts";
import { isWeComContact } from "./wecom.ts";

/**
 * State and action handlers for `ContactCard`: resolves contact/member/card identity,
 * manages friend-edit autosave (`useContactEditor`), request/removal receipts, WeCom
 * group-context search, contact refresh, and card-sharing target.
 */
export function useContactCardState({
  connection,
  account,
  selection,
  changed,
  onSendOperation,
  review,
}: {
  connection: Connection;
  account: string;
  selection: RequestSelection;
  changed: () => void;
  onSendOperation?: (operation: Pick<NativeOperation, "id" | "state">) => void;
  review: (selection: RequestSelection) => void;
}) {
  const actions = useMemo(() => contactDetailActions(connection, account), [connection, account]);
  const lookupAbort = useRef<AbortController | null>(null);
  const refreshAbort = useRef<AbortController | null>(null);
  useEffect(
    () => () => {
      lookupAbort.current?.abort();
      refreshAbort.current?.abort();
    },
    [connection, account],
  );

  const request = "request" in selection ? selection.request : null;
  const discovery = "discovery" in selection ? selection.discovery : null;
  const contact = "contact" in selection ? selection.contact : null;
  const removal = "removeContact" in selection ? selection.removeContact : null;
  const card = "card" in selection ? selection.card : null;
  const [cardDetail, setCardDetail] = useState<ContactCardSummary | null>(null);
  const [loadingCardDetail, setLoadingCardDetail] = useState(false);
  const [cardAddExpanded, setCardAddExpanded] = useState(false);

  const cardSummary = cardDetail ?? card?.summary ?? null;
  const cardIsSelf = cardSummary?.isSelf === true;
  const cardContactId = !cardIsSelf ? (cardSummary?.contactId ?? null) : null;
  const cardRecipientRef = !cardIsSelf && !cardContactId && cardSummary?.cardKind === "personal" ? (cardSummary.recipientRef ?? null) : null;

  useEffect(() => {
    if (!card || card.summary.isSelf || card.summary.contactId || card.summary.cardKind !== "personal" || card.summary.recipientRef) {
      return;
    }
    let cancelled = false;
    setLoadingCardDetail(true);
    void connection.session.client
      .message(account, card.messageId)
      .then((msg) => {
        if (!cancelled && msg.summary && msg.summary.kind === "contact_card") setCardDetail(msg.summary);
      })
      .catch(() => {})
      .finally(() => {
        if (!cancelled) setLoadingCardDetail(false);
      });
    return () => {
      cancelled = true;
    };
  }, [card, connection, account]);

  const snap = useSyncExternalStore(
    (listener) => connection.session.subscribe(listener),
    () => connection.session.snapshot(),
  );
  const resolvedContactId = contact?.id ?? cardContactId;
  const savedContact = resolvedContactId ? snap.contacts.find((row) => row.id === resolvedContactId) : undefined;
  // Someone who is not a friend is read when their card opens.
  const contactSettled = usePeople(connection.session, [resolvedContactId]);
  const needsMemberDetail = Boolean(
    contactSettled &&
      contact?.id &&
      contact?.groupId &&
      !savedContact &&
      !(contact.nickname && contact.alias) &&
      typeof connection.session.client.groupMember === "function",
  );
  const [memberDetail, setMemberDetail] = useState<NativeGroupMember | null>(null);
  const [loadingMemberDetail, setLoadingMemberDetail] = useState(needsMemberDetail);

  useEffect(() => {
    setMemberDetail(null);
    const contactId = contact?.id;
    const groupId = contact?.groupId;
    if (!needsMemberDetail || !contactId || !groupId) {
      setLoadingMemberDetail(false);
      return;
    }
    const controller = new AbortController();
    setLoadingMemberDetail(true);
    void connection.session.client
      .groupMember(account, groupId, contactId, controller.signal)
      .then((lookup) => {
        if (!controller.signal.aborted && lookup.state === "present" && lookup.member && lookup.member.id === contactId) {
          setMemberDetail(lookup.member);
        }
      })
      .catch(() => {})
      .finally(() => {
        if (!controller.signal.aborted) setLoadingMemberDetail(false);
      });
    return () => controller.abort();
  }, [needsMemberDetail, contact?.id, contact?.groupId, connection, account]);

  const nickname = savedContact?.nickname ?? contact?.nickname ?? memberDetail?.nickname ?? null;
  const alias = savedContact?.alias ?? contact?.alias ?? memberDetail?.alias ?? null;
  const memberDisplayName = memberDetail?.nickname?.trim() || memberDetail?.displayName?.trim() || memberDetail?.roomDisplayName?.trim() || "";
  const friendId =
    (savedContact?.relation === "friend" ? resolvedContactId : null) ??
    (cardContactId && !savedContact && contactSettled ? cardContactId : null) ??
    (request?.isContact ? request.peerId : null);
  const contactClassification =
    savedContact?.classification ?? memberDetail?.classification ?? (contact ? snap.threads.find((row) => row.id === contact.id)?.classification : undefined);
  const peer = contact?.id ?? cardContactId ?? friendId ?? removal?.id ?? request?.peerId;
  const wecomContact =
    isWeComContact({ id: peer, classification: contactClassification }) ||
    discovery?.source === "wecom" ||
    cardSummary?.cardKind === "wecom" ||
    cardSummary?.cardKind === "customer_support";
  const contactOfficialKind = contact ? officialAccountCardKind({ id: contact.id, classification: contactClassification }) : null;

  const relationshipLabel =
    friendId || removal
      ? t("contactsUi.saved")
      : cardIsSelf
        ? t("contactsUi.yourAccount")
        : cardSummary
          ? cardSummary.cardKind === "personal"
            ? t("contactsUi.notFriendsYet")
            : contactCardLabel(cardSummary.cardKind)
          : request
            ? requestLabel(request)
            : contactOfficialKind
              ? contactCardLabel(contactOfficialKind)
              : savedContact?.relation === "non_contact"
                ? t("contactsUi.notFriendsYet")
                : null;

  const [contactRefreshing, setContactRefreshing] = useState(false);
  const editor = useContactEditor({
    connection,
    account,
    friendId,
    actions,
    paused: contactRefreshing,
    fallbackRemark: savedContact?.remark,
    fallbackDescription: savedContact?.description,
    fallbackRemarkImageRevision: savedContact?.remarkImageRevision,
    fallbackStarred: savedContact?.starred,
    fallbackBlocked: savedContact?.blocked,
    fallbackLabels: savedContact?.labels,
    changed,
  });

  const [receiptId] = useState(
    () =>
      `contact-change:${removal ? `remove:${removal.id}` : contact ? `privacy:${contact.id}` : card ? `card:${card.messageId}` : request ? `${request.id}:${request.version}` : discovery?.recipientRef}`,
  );
  const [receipt, setReceipt] = useState<ContactChange | undefined>(() => {
    const saved = restoreContactChange(connection.cache.readState<ContactChange>(account, receiptId) ?? undefined, {
      requestId: request?.id,
      version: request?.version,
      contactId: removal?.id,
    });
    if (isEdit(saved)) return undefined;
    return (removal || contact) && saved?.operation && ["succeeded", "failed", "cancelled"].includes(saved.operation.state) ? undefined : saved;
  });
  const [greeting, setGreeting] = useState(() => (receipt?.action === "send" ? receipt.input.message : ""));
  const [initialPrivacy, setInitialPrivacy] = useState<ContactPrivacy>(() =>
    receipt?.action === "send"
      ? (receipt.input.privacy ?? defaultContactPrivacy())
      : receipt?.action === "accept"
        ? (receipt.privacy ?? defaultContactPrivacy())
        : defaultContactPrivacy(),
  );
  const privacy = friendId ? editor.privacy : initialPrivacy;

  const liveRemark = !friendId
    ? undefined
    : editor.acceptedRemark !== undefined
      ? editor.acceptedRemark
      : editor.snapshot && !editor.snapshot.remarkPending
        ? editor.snapshot.remark
        : undefined;
  const shownRemark = liveRemark !== undefined ? liveRemark : savedContact?.remark;
  const remarkName = liveRemark || (liveRemark === null && savedContact?.remark ? nickname : null) || undefined;
  const name =
    remarkName ||
    savedContact?.displayName?.trim() ||
    (contact?.displayName?.trim() && contact.displayName.trim() !== contact.id ? contact.displayName.trim() : "") ||
    memberDisplayName ||
    contact?.displayName?.trim() ||
    cardSummary?.nickname?.trim() ||
    (cardSummary?.username?.trim() && !cardSummary.username.trim().endsWith("@stranger") ? cardSummary.username.trim() : "") ||
    (cardSummary ? contactCardLabel(cardSummary.cardKind) : "") ||
    removal?.displayName?.trim() ||
    request?.displayName?.trim() ||
    discovery?.displayName?.trim() ||
    "";

  const shareTarget: ShareCardTarget | null = useMemo(() => {
    if (removal || wecomContact || snap.capabilities.contactCardSend !== true) return null;
    if (card && cardSummary) {
      if (cardIsSelf) return { summary: cardSummary, contactId: "self", previewMessageId: card.messageId };
      const shareId =
        (cardContactId && isShareableContactId(cardContactId) ? cardContactId : null) ??
        (cardSummary.username?.trim() && isShareableContactId(cardSummary.username.trim()) ? cardSummary.username.trim() : null);
      return shareId ? { summary: cardSummary, contactId: shareId, previewMessageId: card.messageId } : null;
    }
    const shareContactId =
      friendId ?? (contact?.id && isOfficialAccountContact({ id: contact.id, classification: savedContact?.classification }) ? contact.id : null);
    if (shareContactId && isShareableContactId(shareContactId)) {
      return {
        summary: contactToCardSummary(savedContact ?? { id: shareContactId, displayName: name || shareContactId }),
        contactId: shareContactId,
      };
    }
    return null;
  }, [removal, wecomContact, snap.capabilities.contactCardSend, card, cardSummary, cardIsSelf, cardContactId, contact, friendId, savedContact, name]);

  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [retryOriginal, setRetryOriginal] = useState(false);
  const [permissionDenied, setPermissionDenied] = useState(false);

  async function findForRequest() {
    if (!contact || busy) return;
    lookupAbort.current?.abort();
    const abort = new AbortController();
    lookupAbort.current = abort;
    setBusy(true);
    setError("");
    try {
      const searchInput = contactSearchRequest(contact, alias);
      const result = await connection.session.client.searchContacts(account, searchInput, abort.signal);
      if (abort.signal.aborted || connection.session.snapshot().account !== account) return;
      const next = contactSearchTransition(result);
      if (next) review(next);
      else setError(t("contactsUi.requestUnavailable"));
    } catch (caught) {
      if (!abort.signal.aborted) {
        setError(contactDiscoveryError(caught));
      }
    } finally {
      if (!abort.signal.aborted) setBusy(false);
    }
  }

  async function refreshContact() {
    if (!friendId || refreshAbort.current) return;
    const session = connection.session;
    const abort = new AbortController();
    refreshAbort.current = abort;
    const signal = AbortSignal.any([abort.signal, AbortSignal.timeout(125_000)]);
    const unsubscribe = session.subscribe(() => {
      const current = session.snapshot();
      if (current.account !== account || current.signInRequired === account) abort.abort();
    });
    setContactRefreshing(true);
    setError("");
    try {
      let operation = await session.client.refreshContact(account, friendId, signal);
      while (["queued", "running"].includes(operation.state)) {
        await pause(700, signal);
        signal.throwIfAborted();
        operation = await session.client.operation(account, operation.id, signal);
      }
      signal.throwIfAborted();
      if (
        operation.state !== "succeeded" ||
        !operation.result ||
        typeof operation.result !== "object" ||
        !("recordCount" in operation.result) ||
        operation.result.recordCount !== 1
      ) {
        throw Error(t("contactsUi.contactRefreshFailed"));
      }
      editor.refresh();
      void session.refreshConversations(account, true).catch(() => {});
    } catch {
      if (!abort.signal.aborted) setError(t("contactsUi.contactRefreshFailed"));
    } finally {
      unsubscribe();
      if (refreshAbort.current === abort) refreshAbort.current = null;
      if (!abort.signal.aborted) setContactRefreshing(false);
    }
  }

  const ended = !!receipt?.operation && ["succeeded", "failed", "cancelled", "needs_review"].includes(receipt.operation.state);
  const completedFriendAction = !!friendId && receipt?.operation?.state === "succeeded" && ["accept", "delete"].includes(receipt.action);
  const locked = busy || (!!receipt && !completedFriendAction);

  const save = (value: ContactChange) => {
    connection.cache.writeState(account, receiptId, value);
    setReceipt(value);
  };
  const finished = (pending: ContactChange, operation: NativeOperation) => {
    save({ ...pending, operation });
    if (pending.action === "send") onSendOperation?.(operation);
    if (["succeeded", "failed", "cancelled", "needs_review"].includes(operation.state)) changed();
  };

  async function submit(pending: ContactChange) {
    if (busy) return;
    setBusy(true);
    setError("");
    setRetryOriginal(false);
    try {
      await connection.cache.flush();
      finished(pending, await actions.submit(pending));
    } catch (caught) {
      setError(readableError(caught));
      if (caught instanceof NativeApiError && caught.status === 403 && ["send", "accept"].includes(pending.action)) {
        setPermissionDenied(true);
        setError(t("contactsUi.privacyPermission"));
      }
      if (
        caught instanceof NativeApiError &&
        caught.status >= 400 &&
        caught.status < 500 &&
        caught.code !== "idempotency_conflict" &&
        ![408, 429].includes(caught.status)
      ) {
        connection.cache.writeState(account, receiptId, null);
        setReceipt(undefined);
        changed();
      }
    } finally {
      setBusy(false);
    }
  }

  async function change(action: ContactChange["action"]) {
    if (locked || (receipt && !completedFriendAction) || (permissionDenied && ["send", "accept"].includes(action))) return;
    const key = crypto.randomUUID();
    const activeRecipientRef = discovery?.recipientRef ?? cardRecipientRef;
    const requestPrivacy: ContactPrivacy = wecomContact ? { chatsOnly: false, hideMyPosts: false, hideTheirPosts: privacy.hideTheirPosts } : { ...privacy };
    let pending: ContactChange;
    if (action === "send" && activeRecipientRef) {
      pending = { key, action, input: { recipientRef: activeRecipientRef, message: greeting, privacy: requestPrivacy } };
    } else if (action === "accept" && request?.actionable) {
      pending = { key, action, requestId: request.id, version: request.version, privacy: requestPrivacy };
    } else if (action === "delete" && request) {
      pending = { key, action, requestId: request.id, version: request.version };
    } else if (action === "remove" && removal) {
      pending = { key, action, contactId: removal.id };
    } else {
      return;
    }
    save(pending);
    await submit(pending);
  }

  async function check() {
    if (!receipt || busy) return;
    setBusy(true);
    setError("");
    setRetryOriginal(false);
    try {
      const client = connection.session.client;
      if (!receipt.operation && !keyedContactChange(receipt.action)) {
        setRetryOriginal(true);
        return;
      }
      const operation = receipt.operation ? await client.operation(account, receipt.operation.id) : await client.contactMutationByKey(account, receipt.key);
      if (
        operation.accountId !== account ||
        operation.kind !== "contact_mutation" ||
        (operation.result as { action?: unknown } | null)?.action !== contactChangeActions[receipt.action] ||
        (receipt.operation && operation.id !== receipt.operation.id)
      ) {
        throw Error(t("contactsUi.operationMismatch"));
      }
      finished(receipt, operation);
    } catch (caught) {
      setError(readableError(caught));
      if (!receipt.operation && caught instanceof NativeApiError && caught.status === 404) setRetryOriginal(true);
    } finally {
      setBusy(false);
    }
  }

  useEffect(() => {
    if (!receipt?.operation || ended || busy) return;
    const timer = setTimeout(() => void check(), 800);
    return () => clearTimeout(timer);
  }, [receipt, ended, busy]);

  return {
    request,
    discovery,
    contact,
    removal,
    card,
    cardSummary,
    cardIsSelf,
    cardRecipientRef,
    loadingCardDetail,
    cardAddExpanded,
    setCardAddExpanded,
    savedContact,
    contactClassification,
    contactOfficialKind,
    wecomContact,
    nickname,
    shownAlias: alias ?? cardSummary?.alias ?? null,
    shownRemark,
    name,
    peer,
    friendId,
    relationshipLabel,
    loadingMemberDetail: loadingMemberDetail || !contactSettled,
    contactRefreshing,
    editor,
    receipt,
    greeting,
    setGreeting,
    privacy,
    setInitialPrivacy,
    shareTarget,
    busy,
    error,
    retryOriginal,
    permissionDenied,
    locked,
    findForRequest,
    refreshContact,
    submit,
    change,
    check,
  };
}
