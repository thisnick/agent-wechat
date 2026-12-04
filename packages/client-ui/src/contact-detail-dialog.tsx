import { Share2 } from "lucide-react";
import { useEffect, useId, useMemo, useRef, useState, type ReactNode } from "react";
import {
  NativeApiError,
  type NativeGroupMember,
  type NativeOperation,
} from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import { t } from "./i18n.ts";
import { pause, readableError } from "./session.ts";
import { HubAvatar } from "./avatars.tsx";
import { MessageCardAvatar } from "./message-summary.tsx";
import { contactCardLabel } from "./message-summary-text.ts";
import {
  contactToCardSummary,
  isOfficialAccountContact,
  isShareableContactId,
  officialAccountCardKind,
  type ContactCardSummary,
  type ShareCardTarget,
} from "./contact-card-helpers.ts";
import { Icon } from "./ui.tsx";
import { ComposerHelp } from "./composer-help.tsx";
import {
  contactDetailActions,
  contactChangeActions,
  contactSearchTransition,
  restoreContactChange,
  defaultContactPrivacy,
  type ContactChange,
  type ContactPrivacy,
} from "./contact-privacy.ts";
import { useContactEditor, type EditField, type SaveState } from "./contact-editor.ts";
import {
  contactSelectionKey,
  requestLabel,
  type RequestSelection,
} from "./contact-requests.tsx";

/** A field's autosave state, shown at the end of its heading. */
function SaveStatus({
  state,
  retry,
  check,
  retryOriginal,
  busy,
}: {
  state: SaveState | null;
  retry?: () => void;
  check: () => void;
  retryOriginal?: () => void;
  busy: boolean;
}) {
  return (
    <span className={`contact-save-status${state ? ` contact-save-${state}` : ""}`} role="status">
      {state && (
        <>
          {state === "saving" || state === "syncing" ? (
            <span className="contact-save-spinner" aria-hidden="true" />
          ) : (
            <Icon name={state === "saved" ? "check" : state === "unsynced" ? "info" : "alert"} />
          )}
          {t(
            ({
              saving: "contactsUi.saving",
              syncing: "contactsUi.syncing",
              unsynced: "contactsUi.notSynced",
              saved: "contactsUi.savedField",
              failed: "contactsUi.notSaved",
              uncertain: "contactsUi.notConfirmed",
            } as const)[state],
          )}
          {state === "failed" && retry && (
            <button type="button" onClick={retry}>{t("contactsUi.retry")}</button>
          )}
          {state === "uncertain" && (
            <button type="button" disabled={busy} onClick={check}>{t("contactsUi.check")}</button>
          )}
          {state === "uncertain" && retryOriginal && (
            <button type="button" disabled={busy} onClick={retryOriginal}>{t("contactsUi.retry")}</button>
          )}
        </>
      )}
    </span>
  );
}
function PrivacyFields({
  value,
  disabled,
  change,
  hint,
  status,
}: {
  value: ContactPrivacy;
  disabled: boolean;
  change: (value: ContactPrivacy) => void;
  hint: ReactNode;
  status?: ReactNode;
}) {
  return (
    <fieldset className="contact-privacy-fields" disabled={disabled} aria-label={t("contactsUi.privacy")}>
      {/* Controls in the first legend stay usable while the fieldset is disabled. */}
      <legend>
        {t("contactsUi.privacy")}
        <ComposerHelp label={t("contactsUi.aboutPrivacy")} icon="info" className="contact-hint">{hint}</ComposerHelp>
        {status}
      </legend>
      <div className="contact-access-options">
        {[false, true].map((chatsOnly) => (
          <label key={String(chatsOnly)}>
            <input
              type="radio"
              name="contact-access"
              checked={value.chatsOnly === chatsOnly}
              onChange={() => change({ ...value, chatsOnly })}
            />
            <span>
              {t(chatsOnly ? "contactsUi.chatsOnly" : "contactsUi.fullAccess")}
            </span>
          </label>
        ))}
      </div>
      {!value.chatsOnly && (
        <div className="contact-moments-options">
          {(["hideMyPosts", "hideTheirPosts"] as const).map((key) => (
            <label key={key}>
              <span>
                {t(
                  key === "hideMyPosts"
                    ? "contactsUi.hideMyPosts"
                    : "contactsUi.hideTheirPosts",
                )}
              </span>
              <input
                type="checkbox"
                role="switch"
                checked={value[key]}
                onChange={(e) => change({ ...value, [key]: e.target.checked })}
              />
            </label>
          ))}
        </div>
      )}
    </fieldset>
  );
}
export function ContactDetailDialog({
  connection,
  account,
  selection,
  close,
  changed,
  open,
  remove,
  review,
  onShareCard,
}: {
  connection: Connection;
  account: string;
  selection: RequestSelection;
  close: () => void;
  changed: () => void;
  open?: (id: string) => void;
  remove?: (contact: { id: string; displayName: string }) => void;
  review: (selection: RequestSelection) => void;
  onShareCard?: (target: ShareCardTarget) => void;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const actions = useMemo(
    () => contactDetailActions(connection, account),
    [connection, account],
  );
  const lookupAbort = useRef<AbortController | null>(null);
  const refreshAbort = useRef<AbortController | null>(null);
  useEffect(() => () => {
    lookupAbort.current?.abort();
    refreshAbort.current?.abort();
  }, [connection, account]);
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
  const cardRecipientRef =
    !cardIsSelf && !cardContactId && cardSummary?.cardKind === "personal"
      ? (cardSummary.recipientRef ?? null)
      : null;

  useEffect(() => {
    if (
      !card ||
      card.summary.isSelf ||
      card.summary.contactId ||
      card.summary.cardKind !== "personal" ||
      card.summary.recipientRef
    ) {
      return;
    }
    let cancelled = false;
    setLoadingCardDetail(true);
    void connection.session.client
      .message(account, card.messageId)
      .then((msg) => {
        if (cancelled) return;
        if (msg.summary && msg.summary.kind === "contact_card") {
          setCardDetail(msg.summary);
        }
      })
      .catch(() => {})
      .finally(() => {
        if (!cancelled) setLoadingCardDetail(false);
      });
    return () => {
      cancelled = true;
    };
  }, [card, connection, account]);

  const snap = connection.session.snapshot();
  const resolvedContactId = contact?.id ?? cardContactId;
  const savedContact = resolvedContactId
    ? snap.contacts.find((row) => row.id === resolvedContactId)
    : undefined;
  const hasSavedContact = Boolean(savedContact);
  const needsMemberDetail = Boolean(
    contact?.id &&
      contact?.groupId &&
      !hasSavedContact &&
      !(contact.nickname && contact.alias) &&
      typeof connection.session.client.groupMember === "function",
  );
  const [memberDetail, setMemberDetail] = useState<NativeGroupMember | null>(null);
  const [loadingMemberDetail, setLoadingMemberDetail] = useState(needsMemberDetail);
  useEffect(() => {
    setMemberDetail(null);
    if (!needsMemberDetail) {
      setLoadingMemberDetail(false);
      return;
    }
    const contactId = contact!.id;
    const groupId = contact!.groupId!;
    const controller = new AbortController();
    setLoadingMemberDetail(true);
    void connection.session.client
      .groupMember(account, groupId, contactId, controller.signal)
      .then((lookup) => {
        if (
          !controller.signal.aborted &&
          lookup.state === "present" &&
          lookup.member &&
          lookup.member.id === contactId
        ) {
          setMemberDetail(lookup.member);
        }
      })
      .catch(() => {
        // Fallback to the initial contact label if member lookup fails.
      })
      .finally(() => {
        if (!controller.signal.aborted) setLoadingMemberDetail(false);
      });
    return () => controller.abort();
  }, [
    needsMemberDetail,
    contact?.id,
    contact?.groupId,
    connection,
    account,
  ]);
  const nickname = savedContact?.nickname ?? contact?.nickname ?? memberDetail?.nickname ?? null;
  const alias = savedContact?.alias ?? contact?.alias ?? memberDetail?.alias ?? null;
  const memberDisplayName =
    memberDetail?.nickname?.trim() ||
    memberDetail?.displayName?.trim() ||
    memberDetail?.roomDisplayName?.trim() ||
    "";
  const friendId =
    (savedContact?.relation === "friend" ? resolvedContactId : null) ??
    (cardContactId && !savedContact ? cardContactId : null) ??
    (request?.isContact ? request.peerId : null);
  const contactClassification =
    savedContact?.classification ??
    (contact
      ? snap.threads.find((row) => row.id === contact.id)?.classification
      : undefined);
  const contactOfficialKind = contact
    ? officialAccountCardKind({
        id: contact.id,
        classification: contactClassification,
      })
    : null;
  const relationshipLabel = friendId || removal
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
  const peer = contact?.id ?? cardContactId ?? friendId ?? removal?.id ?? request?.peerId;
  const [contactRefreshing, setContactRefreshing] = useState(false);
  // Friend edits (remark and privacy) autosave through their own queries and mutations.
  const editor = useContactEditor({
    connection,
    account,
    friendId,
    actions,
    paused: contactRefreshing,
    fallbackRemark: savedContact?.remark,
    changed,
  });
  const [receiptId] = useState(
    () =>
      `contact-change:${removal ? `remove:${removal.id}` : contact ? `privacy:${contact.id}` : card ? `card:${card.messageId}` : request ? `${request.id}:${request.version}` : discovery?.recipientRef}`,
  );
  const [receipt, setReceipt] = useState<ContactChange | undefined>(() => {
    const saved = restoreContactChange(
      connection.cache.readState<ContactChange>(account, receiptId) ??
        undefined,
      {
        requestId: request?.id,
        version: request?.version,
        contactId: removal?.id,
      },
    );
    // Friend edits keep their own receipts; this one is for request and removal actions.
    if (saved?.action === "privacy" || saved?.action === "remark") return undefined;
    return (removal || contact) &&
      saved?.operation &&
      ["succeeded", "failed", "cancelled"].includes(saved.operation.state)
      ? undefined
      : saved;
  });
  const [greeting, setGreeting] = useState(() =>
    receipt?.action === "send" ? receipt.input.message : "",
  );
  const [initialPrivacy, setInitialPrivacy] = useState<ContactPrivacy>(() =>
    receipt?.action === "send"
      ? (receipt.input.privacy ?? defaultContactPrivacy())
      : receipt?.action === "accept"
        ? (receipt.privacy ?? defaultContactPrivacy())
        : defaultContactPrivacy(),
  );
  const privacy = friendId ? editor.privacy : initialPrivacy;
  const remarkFieldId = useId();
  // A point read is newer than the catalog row. Name the contact by an accepted
  // remark, or by the nickname after a clear the catalog hasn't caught up with.
  const liveRemark = !friendId ? undefined
    : editor.acceptedRemark !== undefined ? editor.acceptedRemark
    : editor.snapshot && !editor.snapshot.remarkPending ? editor.snapshot.remark
    : undefined;
  const shownRemark = liveRemark !== undefined ? liveRemark : savedContact?.remark;
  const remarkName = liveRemark
    || (liveRemark === null && savedContact?.remark ? nickname : null)
    || undefined;
  const name =
    remarkName ||
    savedContact?.displayName?.trim() ||
    (contact?.displayName?.trim() && contact.displayName.trim() !== contact.id
      ? contact.displayName.trim()
      : "") ||
    memberDisplayName ||
    contact?.displayName?.trim() ||
    cardSummary?.nickname?.trim() ||
    (cardSummary?.username?.trim() && !cardSummary.username.trim().endsWith("@stranger")
      ? cardSummary.username.trim()
      : "") ||
    (cardSummary ? contactCardLabel(cardSummary.cardKind) : "") ||
    removal?.displayName?.trim() ||
    request?.displayName?.trim() ||
    discovery?.displayName?.trim() ||
    "";
  const shareTarget: ShareCardTarget | null = useMemo(() => {
    if (removal || snap.capabilities.contactCardSend !== true) return null;
    if (card && cardSummary) {
      if (cardIsSelf) {
        return {
          summary: cardSummary,
          contactId: "self",
          previewMessageId: card.messageId,
        };
      }
      const shareId =
        (cardContactId && isShareableContactId(cardContactId)
          ? cardContactId
          : null) ??
        (cardSummary.username?.trim() &&
        isShareableContactId(cardSummary.username.trim())
          ? cardSummary.username.trim()
          : null);
      if (shareId) {
        return {
          summary: cardSummary,
          contactId: shareId,
          previewMessageId: card.messageId,
        };
      }
      return null;
    }
    const shareContactId =
      friendId ??
      (contact?.id &&
      isOfficialAccountContact({
        id: contact.id,
        classification: savedContact?.classification,
      })
        ? contact.id
        : null);
    if (shareContactId && isShareableContactId(shareContactId)) {
      return {
        summary: contactToCardSummary(
          savedContact ?? {
            id: shareContactId,
            displayName: name || shareContactId,
          },
        ),
        contactId: shareContactId,
      };
    }
    return null;
  }, [
    removal,
    snap.capabilities.contactCardSend,
    card,
    cardSummary,
    cardIsSelf,
    cardContactId,
    contact,
    friendId,
    savedContact,
    name,
  ]);
  const [busy, setBusy] = useState(false),
    [error, setError] = useState(""),
    [retryOriginal, setRetryOriginal] = useState(false);
  const [permissionDenied, setPermissionDenied] = useState(false);
  async function findForRequest() {
    if (!contact || busy) return;
    lookupAbort.current?.abort();
    const abort = new AbortController();
    lookupAbort.current = abort;
    setBusy(true);
    setError("");
    try {
      const result = await connection.session.client.searchContacts(
        account, alias || contact.id, abort.signal,
      );
      if (abort.signal.aborted || connection.session.snapshot().account !== account) return;
      const next = contactSearchTransition(result);
      if (next) review(next);
      else setError(t("contactsUi.requestUnavailable"));
    } catch (error) {
      if (!abort.signal.aborted) setError(error instanceof NativeApiError && error.code === "contact_discovery_rejected"
        ? t("contactsUi.discoveryRejected") : t("contactsUi.discoveryUnavailable"));
    } finally {
      if (!abort.signal.aborted) setBusy(false);
    }
  }
  const ended =
    !!receipt?.operation &&
    ["succeeded", "failed", "cancelled", "needs_review"].includes(
      receipt.operation.state,
    );
  const completedFriendAction =
    !!friendId &&
    receipt?.operation?.state === "succeeded" &&
    ["accept", "delete"].includes(receipt.action);
  const editableReceipt = completedFriendAction;
  const locked = busy || (!!receipt && !editableReceipt);
  useEffect(() => {
    const dialog = ref.current!;
    dialog.showModal();
    return () => dialog.close();
  }, []);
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
      if (operation.state !== "succeeded" || !operation.result
        || typeof operation.result !== "object" || !("recordCount" in operation.result)
        || operation.result.recordCount !== 1) {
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
  const save = (value: ContactChange) => {
    connection.cache.writeState(account, receiptId, value);
    setReceipt(value);
  };
  const finished = (pending: ContactChange, operation: NativeOperation) => {
    save({ ...pending, operation });
    if (
      ["succeeded", "failed", "cancelled", "needs_review"].includes(
        operation.state,
      )
    )
      changed();
  };
  async function submit(pending: ContactChange) {
    if (busy) return;
    setBusy(true);
    setError("");
    setRetryOriginal(false);
    try {
      await connection.cache.flush();
      finished(pending, await actions.submit(pending));
    } catch (e) {
      setError(readableError(e));
      if (
        e instanceof NativeApiError &&
        e.status === 403 &&
        ["send", "accept"].includes(pending.action)
      ) {
        setPermissionDenied(true);
        setError(t("contactsUi.privacyPermission"));
      }
      if (
        e instanceof NativeApiError &&
        e.status >= 400 &&
        e.status < 500 &&
        e.code !== "idempotency_conflict" &&
        ![408, 429].includes(e.status)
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
    if (
      locked ||
      (receipt && !editableReceipt) ||
      (permissionDenied && ["send", "accept"].includes(action))
    )
      return;
    const key = crypto.randomUUID();
    const activeRecipientRef = discovery?.recipientRef ?? cardRecipientRef;
    let pending: ContactChange;
    if (action === "send" && activeRecipientRef)
      pending = {
        key,
        action,
        input: {
          recipientRef: activeRecipientRef,
          message: greeting,
          privacy: { ...privacy },
        },
      };
    else if (action === "accept" && request?.actionable)
      pending = {
        key,
        action,
        requestId: request.id,
        version: request.version,
        privacy: { ...privacy },
      };
    else if (action === "delete" && request)
      pending = {
        key,
        action,
        requestId: request.id,
        version: request.version,
      };
    else if (action === "remove" && removal)
      pending = { key, action, contactId: removal.id };
    else return;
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
      const operation = receipt.operation
        ? await client.operation(account, receipt.operation.id)
        : await client.contactMutationByKey(account, receipt.key);
      if (
        operation.accountId !== account ||
        operation.kind !== "contact_mutation" ||
        (operation.result as { action?: unknown } | null)?.action !==
          contactChangeActions[receipt.action] ||
        (receipt.operation && operation.id !== receipt.operation.id)
      )
        throw Error(t("contactsUi.operationMismatch"));
      finished(receipt, operation);
    } catch (e) {
      setError(readableError(e));
      if (!receipt.operation && e instanceof NativeApiError && e.status === 404)
        setRetryOriginal(true);
    } finally {
      setBusy(false);
    }
  }
  useEffect(() => {
    if (!receipt?.operation || ended || busy) return;
    const timer = setTimeout(() => void check(), 800);
    return () => clearTimeout(timer);
  }, [receipt, ended, busy]);
  function statusFor(field: EditField) {
    return (
      <SaveStatus
        state={editor.status(field)}
        retry={editor.retry(field)}
        check={editor.check}
        retryOriginal={editor.retryOriginal}
        busy={editor.checking}
      />
    );
  }
  /** Closing the card saves a remark still waiting for its typing pause. */
  function closeCard() {
    editor.flush();
    close();
  }
  const statusText =
    !receipt?.operation || receipt.operation.state === "needs_review"
      ? t("contactsUi.checkBeforeRetry")
      : receipt.operation.state === "succeeded"
        ? receipt.action === "privacy" || receipt.action === "remark"
          ? ""
          : t(
              (
                {
                  send: "contactsUi.sent",
                  accept: "contactsUi.accepted",
                  delete: "contactsUi.historyDeleted",
                  remove: "contactsUi.contactRemoved",
                } as const
              )[receipt.action],
            )
        : receipt.operation.state === "failed"
          ? t("contactsUi.failed")
          : receipt.operation.state === "cancelled"
            ? t("contactsUi.cancelled")
            : t("contactsUi.working");
  const title = removal
    ? t("contactsUi.removeContact")
    : t("contactsUi.contactDetails");
  const showCardAddForm =
    !!cardRecipientRef && (cardAddExpanded || receipt?.action === "send");
  const showPrivacy = !removal && (friendId
    ? !!(editor.snapshot || editor.privacyEdited || editor.loading || editor.readError || editor.status("privacy"))
    : !!(discovery?.recipientRef || showCardAddForm || request?.actionable));
  const shownAlias = alias ?? cardSummary?.alias ?? null;
  return (
    <dialog
      ref={ref}
      className="contact-request-dialog contact-detail-dialog"
      aria-label={title}
      onCancel={(e) => {
        e.preventDefault();
        closeCard();
      }}
      onClose={close}
    >
      <div className="contact-request-heading">
        <h2>{title}</h2>
        {!removal && (request || friendId) && <details className="contact-more">
          <summary aria-label={t("contactsUi.moreActions")}><Icon name="more" /></summary>
          <div className="contact-more-menu">
            {request && !receipt && (
              <button
                disabled={busy}
                onClick={() => {
                  if (window.confirm(t("contactsUi.deleteExplanation"))) void change("delete");
                }}
              >
                {t("contactsUi.deleteLocal")}
              </button>
            )}
            {friendId && !editor.denied && (
              <button
                disabled={locked || contactRefreshing}
                onClick={() => void refreshContact()}
              >
                {t(contactRefreshing ? "contactsUi.refreshingContact" : "contactsUi.refreshPrivacy")}
              </button>
            )}
            {friendId && remove && !editor.denied && !permissionDenied && !editor.permissionDenied && (
              <button
                disabled={locked || contactRefreshing}
                onClick={() => remove({ id: friendId, displayName: name })}
              >
                {t("contactsUi.removeContact")}
              </button>
            )}
          </div>
        </details>}
        <button onClick={closeCard} aria-label={t("contactsUi.close")}>
          <Icon name="close" />
        </button>
      </div>
      <div className="contact-detail-identity">
        {card && cardSummary ? (
          <MessageCardAvatar
            connection={connection}
            account={account}
            messageId={card.messageId}
            contactId={cardSummary.contactId}
            avatarAvailable={cardSummary.avatarAvailable}
            cardKind={cardSummary.cardKind}
            name={name}
          />
        ) : (
          <HubAvatar
            connection={connection}
            account={account}
            username={peer ?? name}
            name={name}
          />
        )}
        <div>
          <h3>
            {name}
            {cardSummary?.verified && (
              <>
                {" "}
                <span className="summary-badge is-verified">
                  {t("messageSummary.verified")}
                </span>
              </>
            )}
            {cardSummary?.organization?.trim() && (
              <>
                {" "}
                <span className="summary-badge is-org">
                  {cardSummary.organization.trim()}
                </span>
              </>
            )}
          </h3>
          {shownRemark && nickname && nickname !== shownRemark && (
            <p>{t("contactsUi.nicknameValue", { name: nickname })}</p>
          )}
          {shownAlias && <p>{t("contactsUi.wechatIdValue", { id: shownAlias })}</p>}
          {cardSummary?.region && (
            <p>{t("contactsUi.regionValue", { region: cardSummary.region })}</p>
          )}
          {cardSummary?.certInfo && <p>{cardSummary.certInfo}</p>}
          {relationshipLabel && <p>{relationshipLabel}</p>}
        </div>
      </div>
      {removal && <p>{t("contactsUi.removeExplanation")}</p>}
      {!friendId && request?.actionable && <div className="contact-latest-request"><small>{t("contactsUi.incoming")}</small><p>{request.message}</p></div>}
      {discovery && !discovery.recipientRef && (
        <p>{t("contactsUi.requestUnavailable")}</p>
      )}
      {card && !cardIsSelf && !friendId && cardSummary?.cardKind === "personal" && loadingCardDetail && (
        <p role="status">{t("contactsUi.loadingResults")}</p>
      )}
      {card && !cardIsSelf && !friendId && cardSummary?.cardKind === "personal" && !loadingCardDetail && !cardRecipientRef && !receipt && (
        <p>{t("contactsUi.cardAddUnavailable")}</p>
      )}
      {!friendId &&
        ((card && !cardIsSelf && cardSummary?.cardKind === "official_account") ||
          contactOfficialKind === "official_account") && (
          <p>{t("contactsUi.officialAccountFollowNote")}</p>
        )}
      {card && !cardIsSelf && !friendId && (cardSummary?.cardKind === "wecom" || cardSummary?.cardKind === "customer_support") && (
        <p>{t("contactsUi.wecomCardNote")}</p>
      )}
      {(discovery?.recipientRef || showCardAddForm) && (
        <label className="contact-greeting">
          {t("contactsUi.greeting")}
          <textarea
            value={greeting}
            onChange={(e) => setGreeting(e.target.value)}
            maxLength={4096}
            disabled={locked}
          />
        </label>
      )}
      {friendId && !removal && !editor.denied && (editor.snapshot || editor.status("remark")) && (
        <div className="contact-remark">
          <div className="contact-field-heading">
            <label htmlFor={remarkFieldId}>{t("contactsUi.remark")}</label>
            <ComposerHelp label={t("contactsUi.aboutRemarks")} icon="info" className="contact-hint">
              {t("contactsUi.remarkHint")}
            </ComposerHelp>
            {statusFor("remark")}
          </div>
          <input
            ref={editor.remarkInput}
            id={remarkFieldId}
            value={editor.remarkValue}
            placeholder={t("contactsUi.remarkPlaceholder")}
            disabled={editor.locked}
            aria-invalid={editor.remarkTooLong || !!editor.detail("remark") || undefined}
            onChange={(e) => editor.setRemark(e.target.value)}
            onBlur={editor.leaveRemark}
          />
          {(editor.remarkTooLong || editor.detail("remark")) && (
            <small className="contact-field-problem" role="alert">
              {editor.remarkTooLong ? t("contactsUi.remarkTooLong") : editor.detail("remark")}
            </small>
          )}
        </div>
      )}
      {showPrivacy && (
        <section className="contact-detail-privacy">
          {editor.loading && (
            <p role="status">
              {t(
                editor.waiting
                  ? "contactsUi.privacyWaiting"
                  : "contactsUi.privacyLoading",
              )}
            </p>
          )}
          {editor.readError && (
            <div role="alert">
              <p>{editor.readError}</p>
              <p>{t("contactsUi.privacyUnavailable")}</p>
            </div>
          )}
          {(!friendId || (!editor.denied && (editor.snapshot || editor.status("privacy")))) && (
            <PrivacyFields
              hint={t(friendId ? "contactsUi.privacyForContact" : "contactsUi.privacyBeforeRequest")}
              status={friendId ? statusFor("privacy") : null}
              value={privacy}
              disabled={friendId ? editor.locked : locked || permissionDenied}
              change={friendId ? editor.setPrivacy : setInitialPrivacy}
            />
          )}
          {friendId && editor.detail("privacy") && (
            <small className="contact-field-problem" role="alert">{editor.detail("privacy")}</small>
          )}
        </section>
      )}
      {request && request.history.length > 0 && (
        <details
          className="contact-detail-history"
          aria-label={t("contactsUi.requestHistory")}
        >
          <summary>{t("contactsUi.requestHistory")} · {request.history.length}</summary>
          {request.history.map((h, i) => (
            <div className="request-history" key={`${h.serverId}:${i}`}>
              <small>
                {t(
                  `contactsUi.${h.direction === "outgoing" ? "sent" : "incoming"}`,
                )}{" "}
                · {new Date(h.createdAt * 1000).toLocaleString()}
              </small>
              <p>{h.message}</p>
            </div>
          ))}
        </details>
      )}
      {request?.direction === "outgoing" && !friendId && (
        <p>{t("contactsUi.sentExplanation")}</p>
      )}
      {receipt && (
        <p role="status" className="contact-change-status">
          {statusText}
        </p>
      )}
      {error && <p role="alert">{error}</p>}
      <div className="contact-request-actions">
        {shareTarget && onShareCard && (
          <button
            type="button"
            disabled={busy}
            onClick={() => {
              editor.flush();
              onShareCard(shareTarget);
            }}
          >
            <Share2 className="icon" aria-hidden="true" strokeWidth={1.7} />
            {t("contactsUi.shareCard")}
          </button>
        )}
        {cardRecipientRef && cardAddExpanded && !receipt && (
          <button
            type="button"
            disabled={busy}
            onClick={() => setCardAddExpanded(false)}
          >
            {t("contactsUi.cancel")}
          </button>
        )}
        {receipt && retryOriginal && (
          <button disabled={busy} onClick={() => void submit(receipt)}>
            {t("contactsUi.retryOriginal")}
          </button>
        )}
        {receipt && (
          <button disabled={busy} onClick={() => void check()}>
            {t("contactsUi.checkStatus")}
          </button>
        )}
        {friendId && open && (
          <button
            className="contact-primary-action"
            onClick={() => {
              closeCard();
              open(friendId);
            }}
          >
            <Icon name="chat" />
            {t("contactsUi.message")}
          </button>
        )}
        {cardRecipientRef && !cardAddExpanded && !receipt && (
          <button
            type="button"
            className="contact-primary-action"
            disabled={busy}
            onClick={() => setCardAddExpanded(true)}
          >
            <Icon name="user-plus" />
            {t("contactsUi.addContact")}
          </button>
        )}
        {contact && !friendId && !contactOfficialKind && !receipt && (
          <button className="contact-primary-action" disabled={busy || loadingMemberDetail} onClick={() => void findForRequest()}>
            <Icon name="user-plus" />
            {t("contactsUi.addContact")}
          </button>
        )}
        {!receipt &&
          (removal || discovery?.recipientRef || (cardRecipientRef && cardAddExpanded) || request?.actionable) && (
            <button
              className="contact-primary-action"
              disabled={
                busy ||
                (!removal && permissionDenied) ||
                ((!!discovery || (!!cardRecipientRef && cardAddExpanded)) && !greeting.trim())
              }
              onClick={() =>
                void change(
                  removal
                    ? "remove"
                    : discovery || (cardRecipientRef && cardAddExpanded)
                      ? "send"
                      : "accept",
                )
              }
            >
              {removal
                ? t("contactsUi.removeContact")
                : discovery || (cardRecipientRef && cardAddExpanded)
                  ? t("contactsUi.sendRequest")
                  : t("contactsUi.accept")}
            </button>
          )}
      </div>
    </dialog>
  );
}

/** Conversation details opens the same card and uses its membership/permission checks. */
export function ContactDetails({
  connection,
  account,
  id,
  name,
  onShareCard,
}: {
  connection: Connection;
  account: string;
  id: string;
  name: string;
  onShareCard?: (target: ShareCardTarget) => void;
}) {
  const [selection, setSelection] = useState<RequestSelection | null>(null);
  return (
    <div className="detail-section">
      <button
        className="omni-action"
        onClick={() => setSelection({ contact: { id, displayName: name } })}
      >
        {t("contactsUi.details")}
      </button>
      {selection && (
        <ContactDetailDialog
          key={contactSelectionKey(selection)}
          connection={connection}
          account={account}
          selection={selection}
          review={setSelection}
          close={() => setSelection(null)}
          open={() => setSelection(null)}
          remove={(contact) => setSelection({ removeContact: contact })}
          onShareCard={
            onShareCard
              ? (target) => {
                  setSelection(null);
                  onShareCard(target);
                }
              : undefined
          }
          changed={() => {
            void connection.session.refresh().catch(() => {});
          }}
        />
      )}
    </div>
  );
}
