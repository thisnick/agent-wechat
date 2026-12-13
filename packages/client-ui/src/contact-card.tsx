import { useRef, useState } from "react";
import { Share2, Star } from "lucide-react";
import type { Connection } from "./connection.ts";
import { currentLanguage, t } from "./i18n.ts";
import { HubAvatar } from "./avatars.tsx";
import { MessageCardAvatar } from "./message-summary.tsx";
import type { ShareCardTarget } from "./contact-card-helpers.ts";
import { Icon } from "./ui.tsx";
import { ModalHeader } from "./primitives/modal-header.tsx";
import { useDismissableLayer } from "./use-dismissable-layer.ts";
import type { EditField } from "./contact-editor.ts";
import type { RequestSelection } from "./contact-requests.tsx";
import { SaveStatus } from "./contact-save-status.tsx";
import { ContactProfileSection } from "./contact-profile-section.tsx";
import { ContactLabelsPicker } from "./contact-labels-picker.tsx";
import { ContactMarksSection } from "./contact-marks-section.tsx";
import { useContactCardState } from "./contact-card-state.ts";
import { weComCompanyName } from "./wecom.ts";

/**
 * The single shared `ContactCard` (Option C1): contact-level fields and controls ONLY
 * (zero thread controls). Renders identically whether opened from a 1:1 chat header,
 * 1:1 chat side panel's compact identity row, OmniSearch, Group Details member click,
 * Contacts list, or Friend Requests / shared contact cards.
 */
export function ContactCard({
  connection,
  account,
  selection,
  close,
  changed,
  open,
  remove,
  review,
  onShareCard,
  onFlushRef,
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
  onFlushRef?: (flush: () => void) => void;
}) {
  const state = useContactCardState({ connection, account, selection, changed, review });
  const { editor, receipt, removal, request, discovery, card, cardSummary, cardIsSelf, cardRecipientRef, friendId, contact } = state;
  const moreMenuRef = useRef<HTMLDetailsElement>(null);
  const [moreMenuOpen, setMoreMenuOpen] = useState(false);

  useDismissableLayer(moreMenuOpen, {
    isInside: (target) => Boolean(moreMenuRef.current?.contains(target)),
    onDismiss: () => {
      if (moreMenuRef.current) moreMenuRef.current.open = false;
    },
    onEscapeDismiss: () => {
      if (moreMenuRef.current) {
        moreMenuRef.current.open = false;
        moreMenuRef.current.querySelector("summary")?.focus();
      }
    },
  });

  onFlushRef?.(editor.flush);

  function closeCard() {
    editor.flush();
    close();
  }

  function statusFor(field: EditField) {
    return (
      <SaveStatus state={editor.status(field)} retry={editor.retry(field)} check={editor.check} retryOriginal={editor.retryOriginal} busy={editor.checking} />
    );
  }

  const statusText =
    !receipt?.operation || receipt.operation.state === "needs_review"
      ? t("contactsUi.checkBeforeRetry")
      : receipt.operation.state === "succeeded"
        ? receipt.action === "send" || receipt.action === "accept" || receipt.action === "delete" || receipt.action === "remove"
          ? t(
              (
                {
                  send: "contactsUi.sent",
                  accept: "contactsUi.accepted",
                  delete: "contactsUi.historyDeleted",
                  remove: "contactsUi.contactRemoved",
                } as const
              )[receipt.action],
            )
          : ""
        : receipt.operation.state === "failed"
          ? t("contactsUi.failed")
          : receipt.operation.state === "cancelled"
            ? t("contactsUi.cancelled")
            : t("contactsUi.working");

  const title = removal ? t("contactsUi.removeContact") : t("contactsUi.contactDetails");
  const showCardAddForm = !!cardRecipientRef && (state.cardAddExpanded || receipt?.action === "send");
  const showPrivacy =
    !removal &&
    (friendId
      ? !!(editor.snapshot?.privacy || editor.privacyEdited || editor.status("privacy"))
      : !!(discovery?.recipientRef || showCardAddForm || request?.actionable));
  const companyName = state.wecomContact ? weComCompanyName(state.contactClassification?.openIm, currentLanguage(), t("contactsUi.wecomFallback")) : null;
  const showStarButton = !!friendId && !removal && !editor.denied && !!(editor.snapshot || editor.status("star"));
  const showLabels = !!friendId && !removal && !state.wecomContact && !editor.denied && !!(editor.snapshot || editor.labels.length > 0);
  const starStatus = editor.status("star");
  const starDetail = editor.detail("star");

  return (
    <>
      <ModalHeader
        title={title}
        actions={
          showStarButton || (!removal && (request || friendId)) ? (
            <>
              {showStarButton && (
                <button
                  type="button"
                  className={`contact-star-btn${editor.starred ? " is-starred" : ""}`}
                  aria-label={t(editor.starred ? "contactsUi.unstarContact" : "contactsUi.starContact")}
                  aria-pressed={editor.starred}
                  disabled={editor.locked || starStatus === "saving"}
                  onClick={() => editor.setStarred(!editor.starred)}
                >
                  <Star size={16} strokeWidth={1.8} fill={editor.starred ? "currentColor" : "none"} aria-hidden="true" />
                </button>
              )}
              {!removal && (request || friendId) && (
                <details ref={moreMenuRef} className="contact-more" onToggle={(event) => setMoreMenuOpen(event.currentTarget.open)}>
                  <summary aria-label={t("contactsUi.moreActions")}>
                    <Icon name="more" />
                  </summary>
                  <div className="contact-more-menu">
                    {request && !receipt && (
                      <button
                        disabled={state.busy}
                        onClick={() => {
                          if (window.confirm(t("contactsUi.deleteExplanation"))) void state.change("delete");
                        }}
                      >
                        {t("contactsUi.deleteLocal")}
                      </button>
                    )}
                    {friendId && !editor.denied && (
                      <button disabled={state.locked || state.contactRefreshing} onClick={() => void state.refreshContact()}>
                        {t(state.contactRefreshing ? "contactsUi.refreshingContact" : "contactsUi.refreshPrivacy")}
                      </button>
                    )}
                    {friendId && remove && !editor.denied && !state.permissionDenied && !editor.permissionDenied && (
                      <button disabled={state.locked || state.contactRefreshing} onClick={() => remove({ id: friendId, displayName: state.name })}>
                        {t("contactsUi.removeContact")}
                      </button>
                    )}
                  </div>
                </details>
              )}
            </>
          ) : undefined
        }
        onClose={closeCard}
        closeLabel={t("contactsUi.close")}
      />

      <div className="contact-detail-identity">
        {card && cardSummary ? (
          <MessageCardAvatar
            connection={connection}
            account={account}
            messageId={card.messageId}
            contactId={cardSummary.contactId}
            avatarAvailable={cardSummary.avatarAvailable}
            cardKind={cardSummary.cardKind}
            name={state.name}
          />
        ) : (
          <HubAvatar connection={connection} account={account} username={state.peer ?? state.name} name={state.name} />
        )}
        <div>
          <h3>
            <span>{state.name}</span>
            {companyName && <span className="wecom-company">@{companyName}</span>}
            {cardSummary?.verified && (
              <>
                {" "}
                <span className="summary-badge is-verified">{t("messageSummary.verified")}</span>
              </>
            )}
            {cardSummary?.organization?.trim() && (
              <>
                {" "}
                <span className="summary-badge is-org">{cardSummary.organization.trim()}</span>
              </>
            )}
            {friendId && !removal && editor.blocked && <span className="contact-blocked-badge">{t("contactsUi.blockedBadge")}</span>}
          </h3>
          {state.shownRemark && state.nickname && state.nickname !== state.shownRemark && <p>{t("contactsUi.nicknameValue", { name: state.nickname })}</p>}
          {state.shownAlias && <p>{t("contactsUi.wechatIdValue", { id: state.shownAlias })}</p>}
          {cardSummary?.region && <p>{t("contactsUi.regionValue", { region: cardSummary.region })}</p>}
          {cardSummary?.certInfo && <p>{cardSummary.certInfo}</p>}
          {state.relationshipLabel && <p>{state.relationshipLabel}</p>}
        </div>
      </div>

      {(starStatus || starDetail) && (
        <div className="contact-star-feedback">
          {starStatus && statusFor("star")}
          {starDetail && (
            <small className="contact-field-problem" role="alert">
              {starDetail}
            </small>
          )}
        </div>
      )}

      {showLabels && (
        <ContactLabelsPicker
          connection={connection}
          account={account}
          labels={editor.labels}
          pendingLabelIds={editor.pendingLabelIds}
          disabled={editor.locked}
          status={statusFor("labels")}
          detail={editor.detail("labels")}
          onSave={editor.setLabelIds}
        />
      )}

      {friendId && !removal && <ContactProfileSection contact={state.savedContact} />}

      {removal && <p>{t("contactsUi.removeExplanation")}</p>}
      {!friendId && request?.actionable && (
        <div className="contact-latest-request">
          <small>{t("contactsUi.incoming")}</small>
          <p>{request.message}</p>
        </div>
      )}
      {discovery && !discovery.recipientRef && <p>{t("contactsUi.requestUnavailable")}</p>}
      {card && !cardIsSelf && !friendId && cardSummary?.cardKind === "personal" && state.loadingCardDetail && (
        <p role="status">{t("contactsUi.loadingResults")}</p>
      )}
      {card && !cardIsSelf && !friendId && cardSummary?.cardKind === "personal" && !state.loadingCardDetail && !cardRecipientRef && !receipt && (
        <p>{t("contactsUi.cardAddUnavailable")}</p>
      )}
      {!friendId && ((card && !cardIsSelf && cardSummary?.cardKind === "official_account") || state.contactOfficialKind === "official_account") && (
        <p>{t("contactsUi.officialAccountFollowNote")}</p>
      )}
      {card && !cardIsSelf && !friendId && (cardSummary?.cardKind === "wecom" || cardSummary?.cardKind === "customer_support") && (
        <p>{t("contactsUi.wecomCardNote")}</p>
      )}
      {(discovery?.recipientRef || showCardAddForm) && (
        <label className="contact-greeting">
          {t("contactsUi.greeting")}
          <textarea value={state.greeting} onChange={(e) => state.setGreeting(e.target.value)} maxLength={4096} disabled={state.locked} />
        </label>
      )}

      <ContactMarksSection
        isFriend={!!friendId}
        isWeCom={state.wecomContact}
        removal={!!removal}
        denied={editor.denied}
        hasSnapshot={!!editor.snapshot}
        hasPrivacy={!!editor.snapshot?.privacy || editor.privacyEdited}
        showPrivacy={showPrivacy}
        loading={editor.loading}
        waiting={editor.waiting}
        readError={editor.readError}
        locked={editor.locked}
        privacyLocked={friendId ? editor.locked : state.locked || state.permissionDenied}
        remarkInput={editor.remarkInput}
        remarkValue={editor.remarkValue}
        remarkTooLong={editor.remarkTooLong}
        remarkDetail={editor.detail("remark")}
        remarkStatus={statusFor("remark")}
        onRemarkChange={editor.setRemark}
        onRemarkBlur={editor.leaveRemark}
        privacy={state.privacy}
        privacyStatus={friendId ? statusFor("privacy") : null}
        privacyDetail={editor.detail("privacy")}
        onPrivacyChange={friendId ? editor.setPrivacy : state.setInitialPrivacy}
        blocked={editor.blocked}
        blockStatus={statusFor("block")}
        blockDetail={editor.detail("block")}
        onBlockChange={editor.setBlocked}
      />

      {request && request.history.length > 0 && (
        <details className="contact-detail-history" aria-label={t("contactsUi.requestHistory")}>
          <summary>
            {t("contactsUi.requestHistory")} · {request.history.length}
          </summary>
          {request.history.map((h, i) => (
            <div className="request-history" key={`${h.serverId}:${i}`}>
              <small>
                {t(`contactsUi.${h.direction === "outgoing" ? "sent" : "incoming"}`)} · {new Date(h.createdAt * 1000).toLocaleString()}
              </small>
              <p>{h.message}</p>
            </div>
          ))}
        </details>
      )}
      {request?.direction === "outgoing" && !friendId && <p>{t("contactsUi.sentExplanation")}</p>}
      {receipt && (
        <p role="status" className="contact-change-status">
          {statusText}
        </p>
      )}
      {state.error && <p role="alert">{state.error}</p>}

      <div className="contact-request-actions">
        {state.shareTarget && onShareCard && (
          <button
            type="button"
            disabled={state.busy}
            onClick={() => {
              const target = state.shareTarget;
              if (!target) return;
              editor.flush();
              onShareCard(target);
            }}
          >
            <Share2 className="icon" aria-hidden="true" strokeWidth={1.7} />
            {t("contactsUi.shareCard")}
          </button>
        )}
        {cardRecipientRef && state.cardAddExpanded && !receipt && (
          <button type="button" disabled={state.busy} onClick={() => state.setCardAddExpanded(false)}>
            {t("contactsUi.cancel")}
          </button>
        )}
        {receipt && state.retryOriginal && (
          <button type="button" disabled={state.busy} onClick={() => void state.submit(receipt)}>
            {t("contactsUi.retryOriginal")}
          </button>
        )}
        {receipt && (
          <button type="button" disabled={state.busy} onClick={() => void state.check()}>
            {t("contactsUi.checkStatus")}
          </button>
        )}
        {friendId && open && (
          <button
            type="button"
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
        {cardRecipientRef && !state.cardAddExpanded && !receipt && (
          <button type="button" className="contact-primary-action" disabled={state.busy} onClick={() => state.setCardAddExpanded(true)}>
            <Icon name="user-plus" />
            {t("contactsUi.addContact")}
          </button>
        )}
        {contact && !friendId && !state.contactOfficialKind && !receipt && (
          <button
            type="button"
            className="contact-primary-action"
            disabled={state.busy || state.loadingMemberDetail}
            onClick={() => void state.findForRequest()}
          >
            <Icon name="user-plus" />
            {t("contactsUi.addContact")}
          </button>
        )}
        {!receipt && (removal || discovery?.recipientRef || (cardRecipientRef && state.cardAddExpanded) || request?.actionable) && (
          <button
            type="button"
            className="contact-primary-action"
            disabled={
              state.busy || (!removal && state.permissionDenied) || ((!!discovery || (!!cardRecipientRef && state.cardAddExpanded)) && !state.greeting.trim())
            }
            onClick={() => void state.change(removal ? "remove" : discovery || (cardRecipientRef && state.cardAddExpanded) ? "send" : "accept")}
          >
            {removal
              ? t("contactsUi.removeContact")
              : discovery || (cardRecipientRef && state.cardAddExpanded)
                ? t("contactsUi.sendRequest")
                : t("contactsUi.accept")}
          </button>
        )}
      </div>
    </>
  );
}
