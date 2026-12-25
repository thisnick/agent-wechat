import { useId, useState, type ReactNode } from "react";
import type { Connection } from "./connection.ts";
import type { useContactEditor } from "./contact-editor.ts";
import { ContactPrivateNotes } from "./contact-private-notes.tsx";
import type { ContactPrivacy } from "./contact-privacy.ts";
import { t } from "./i18n.ts";
import { InfoPopover } from "./info-popover.tsx";
import { Switch } from "./primitives/switch.tsx";

/**
 * Friend & request controls inside `ContactCard`:
 * - Private notes (remark, description, remark image for ordinary; remark only for WeCom)
 * - Moments privacy (`Chats only ⓘ` + `Hide My Posts` / `Hide Their Posts` for ordinary;
 *   only `Hide Their Posts` for WeCom requests; omitted for saved WeCom contacts)
 * - Block switch (ordinary & WeCom friends; turning ON opens inline confirm strip)
 */
export function ContactMarksSection({
  connection,
  account,
  friendId,
  contactName,
  isFriend,
  isWeCom,
  removal,
  showPrivacy,
  privacyLocked,
  editor,
  changed,
  privacy,
  privacyStatus,
  onPrivacyChange,
  blockStatus,
}: {
  connection: Connection;
  account: string;
  friendId: string | null;
  contactName: string;
  isFriend: boolean;
  isWeCom: boolean;
  removal: boolean;
  showPrivacy: boolean;
  privacyLocked: boolean;
  editor: ReturnType<typeof useContactEditor>;
  changed: () => void;
  privacy: ContactPrivacy;
  privacyStatus?: ReactNode;
  onPrivacyChange: (value: ContactPrivacy) => void;
  blockStatus?: ReactNode;
}) {
  const remarkFieldId = useId();
  const [confirmBlock, setConfirmBlock] = useState(false);

  const { denied, loading, waiting, readError, locked, blocked } = editor;
  const hasSnapshot = !!editor.snapshot;
  const hasPrivacy = !!editor.snapshot?.privacy || editor.privacyEdited;
  const remarkState = editor.status("remark");
  const descriptionState = editor.status("description");
  const privacyDetail = editor.detail("privacy");
  const blockDetail = editor.detail("block");

  const showNotes = isFriend && !!friendId && !removal && !denied && (hasSnapshot || !!remarkState || !!descriptionState);
  const showBlock = isFriend && !removal && !denied && (hasSnapshot || !!blockStatus);
  // Saved WeCom contacts have no Moments privacy; WeCom requests allow only Hide Their Posts.
  const showOrdinaryPrivacy = showPrivacy && !isWeCom && (!isFriend || hasPrivacy || !!privacyStatus);
  const showWeComRequestPrivacy = showPrivacy && isWeCom && !isFriend;

  return (
    <>
      {showNotes && (
        <ContactPrivateNotes
          connection={connection}
          account={account}
          friendId={friendId}
          contactName={contactName}
          isWeCom={isWeCom}
          locked={locked}
          checking={editor.checking}
          remarkInput={editor.remarkInput}
          remarkValue={editor.remarkValue}
          remarkTooLong={editor.remarkTooLong}
          remarkDetail={editor.detail("remark")}
          remarkState={remarkState}
          remarkRetry={editor.retry("remark")}
          onRemarkChange={editor.setRemark}
          onRemarkBlur={editor.leaveRemark}
          descriptionInput={editor.descriptionInput}
          descriptionValue={editor.descriptionValue}
          descriptionBytes={editor.descriptionBytes}
          descriptionTooLong={editor.descriptionTooLong}
          descriptionInvalidChars={editor.descriptionInvalidChars}
          descriptionEdited={editor.descriptionEdited}
          descriptionDetail={editor.detail("description")}
          descriptionState={descriptionState}
          descriptionRetry={editor.retry("description")}
          onDescriptionChange={editor.setDescription}
          onDescriptionBlur={editor.leaveDescription}
          remarkImageRevision={editor.remarkImageRevision}
          remarkPending={editor.remarkPending}
          dataReads={editor.dataReads}
          getDataReads={editor.getDataReads}
          onCheckEdit={editor.check}
          onRetryOriginalEdit={editor.retryOriginal}
          onRefreshContact={editor.refresh}
          changed={changed}
        />
      )}

      {(showOrdinaryPrivacy || showWeComRequestPrivacy || (isFriend && !removal && (loading || !!readError))) && (
        <section className="contact-detail-privacy">
          {loading && <p role="status">{t(waiting ? "contactsUi.privacyWaiting" : "contactsUi.privacyLoading")}</p>}
          {readError && (
            <div role="alert">
              <p>{readError}</p>
              {!isWeCom && <p>{t("contactsUi.privacyUnavailable")}</p>}
            </div>
          )}
          {showOrdinaryPrivacy && (!isFriend || (!denied && (hasSnapshot || !!privacyStatus))) && (
            <fieldset className="contact-privacy-fields" disabled={privacyLocked} aria-label={t("contactsUi.privacy")}>
              {/* Controls in the first legend stay usable while the fieldset is disabled. */}
              <legend className="contact-field-heading">
                <span className="contact-section-label">{t("contactsUi.privacy")}</span>
                {privacyStatus}
              </legend>
              <div className="contact-switch-list">
                <div className="contact-switch-row">
                  <span className="contact-switch-label-group">
                    <label htmlFor={`${remarkFieldId}-chats-only`}>{t("contactsUi.chatsOnly")}</label>
                    <InfoPopover label={t("contactsUi.aboutChatsOnly")}>{t("contactsUi.chatsOnlyPopover")}</InfoPopover>
                  </span>
                  <Switch id={`${remarkFieldId}-chats-only`} checked={privacy.chatsOnly} onChange={(chatsOnly) => onPrivacyChange({ ...privacy, chatsOnly })} />
                </div>
                {!privacy.chatsOnly && (
                  <>
                    <div className="contact-switch-row">
                      <label htmlFor={`${remarkFieldId}-hide-my-posts`}>{t("contactsUi.hideMyPosts")}</label>
                      <Switch
                        id={`${remarkFieldId}-hide-my-posts`}
                        checked={privacy.hideMyPosts}
                        onChange={(hideMyPosts) => onPrivacyChange({ ...privacy, hideMyPosts })}
                      />
                    </div>
                    <div className="contact-switch-row">
                      <label htmlFor={`${remarkFieldId}-hide-their-posts`}>{t("contactsUi.hideTheirPosts")}</label>
                      <Switch
                        id={`${remarkFieldId}-hide-their-posts`}
                        checked={privacy.hideTheirPosts}
                        onChange={(hideTheirPosts) => onPrivacyChange({ ...privacy, hideTheirPosts })}
                      />
                    </div>
                  </>
                )}
              </div>
            </fieldset>
          )}
          {showWeComRequestPrivacy && (
            <fieldset className="contact-privacy-fields" disabled={privacyLocked} aria-label={t("contactsUi.privacy")}>
              <legend className="contact-field-heading">
                <span className="contact-section-label">{t("contactsUi.privacy")}</span>
              </legend>
              <div className="contact-switch-list">
                <div className="contact-switch-row">
                  <label htmlFor={`${remarkFieldId}-wecom-hide-their-posts`}>{t("contactsUi.hideTheirPosts")}</label>
                  <Switch
                    id={`${remarkFieldId}-wecom-hide-their-posts`}
                    checked={privacy.hideTheirPosts}
                    onChange={(hideTheirPosts) => onPrivacyChange({ chatsOnly: false, hideMyPosts: false, hideTheirPosts })}
                  />
                </div>
              </div>
            </fieldset>
          )}
          {isFriend && privacyDetail && (
            <small className="contact-field-problem" role="alert">
              {privacyDetail}
            </small>
          )}
        </section>
      )}

      {showBlock && (
        <section className="contact-block-section">
          <div className="contact-switch-row">
            <span className="contact-switch-label-group">
              <label htmlFor={`${remarkFieldId}-block`}>{t("contactsUi.block")}</label>
              {blockStatus}
            </span>
            <Switch
              id={`${remarkFieldId}-block`}
              tone="destructive"
              disabled={locked}
              checked={blocked || confirmBlock}
              onChange={(nextChecked) => {
                if (nextChecked) {
                  setConfirmBlock(true);
                } else if (confirmBlock && !blocked) {
                  setConfirmBlock(false);
                } else {
                  setConfirmBlock(false);
                  editor.setBlocked(false);
                }
              }}
            />
          </div>
          {confirmBlock && !blocked && (
            <section className="contact-block-confirm" aria-label={t("contactsUi.blockConfirmTitle")}>
              <p>{t("contactsUi.blockConfirmDetail")}</p>
              <div className="contact-block-confirm-actions">
                <button type="button" onClick={() => setConfirmBlock(false)}>
                  {t("contactsUi.cancel")}
                </button>
                <button
                  type="button"
                  className="contact-danger-action"
                  disabled={locked}
                  onClick={() => {
                    setConfirmBlock(false);
                    editor.setBlocked(true);
                  }}
                >
                  {t("contactsUi.blockConfirmAction")}
                </button>
              </div>
            </section>
          )}
          {blockDetail && (
            <small className="contact-field-problem" role="alert">
              {blockDetail}
            </small>
          )}
        </section>
      )}
    </>
  );
}
