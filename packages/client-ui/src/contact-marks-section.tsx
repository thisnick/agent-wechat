import { useId, useState, type ReactNode, type RefObject } from "react";
import { t } from "./i18n.ts";
import type { ContactPrivacy } from "./contact-privacy.ts";
import { InfoPopover } from "./info-popover.tsx";

/**
 * Friend & request controls inside `ContactCard`:
 * - Remark (autosaved; ordinary & WeCom)
 * - Moments privacy (`Chats only ⓘ` + `Hide My Posts` / `Hide Their Posts` for ordinary;
 *   only `Hide Their Posts` for WeCom requests; omitted for saved WeCom contacts)
 * - Block switch (ordinary & WeCom friends; turning ON opens inline confirm strip)
 * - Quiet `WeCom contact ⓘ` footer for WeCom contacts (no bulky warning box)
 */
export function ContactMarksSection({
  isFriend,
  isWeCom,
  removal,
  denied,
  hasSnapshot,
  hasPrivacy,
  showPrivacy,
  loading,
  waiting,
  readError,
  locked,
  privacyLocked,
  remarkInput,
  remarkValue,
  remarkTooLong,
  remarkDetail,
  remarkStatus,
  onRemarkChange,
  onRemarkBlur,
  privacy,
  privacyStatus,
  privacyDetail,
  onPrivacyChange,
  blocked,
  blockStatus,
  blockDetail,
  onBlockChange,
}: {
  isFriend: boolean;
  isWeCom: boolean;
  removal: boolean;
  denied: boolean;
  hasSnapshot: boolean;
  hasPrivacy: boolean;
  showPrivacy: boolean;
  loading: boolean;
  waiting: boolean;
  readError: string;
  locked: boolean;
  privacyLocked: boolean;
  remarkInput: RefObject<HTMLInputElement | null>;
  remarkValue: string;
  remarkTooLong: boolean;
  remarkDetail: string | null;
  remarkStatus?: ReactNode;
  onRemarkChange: (value: string) => void;
  onRemarkBlur: () => void;
  privacy: ContactPrivacy;
  privacyStatus?: ReactNode;
  privacyDetail: string | null;
  onPrivacyChange: (value: ContactPrivacy) => void;
  blocked: boolean;
  blockStatus?: ReactNode;
  blockDetail: string | null;
  onBlockChange: (value: boolean) => void;
}) {
  const remarkFieldId = useId();
  const [confirmBlock, setConfirmBlock] = useState(false);

  const showRemark = isFriend && !removal && !denied && (hasSnapshot || !!remarkStatus);
  const showBlock = isFriend && !removal && !denied && (hasSnapshot || !!blockStatus);
  // Saved WeCom contacts have no Moments privacy; WeCom requests allow only Hide Their Posts.
  const showOrdinaryPrivacy = showPrivacy && !isWeCom && (!isFriend || hasPrivacy || !!privacyStatus);
  const showWeComRequestPrivacy = showPrivacy && isWeCom && !isFriend;

  return (
    <>
      {showRemark && (
        <div className="contact-remark">
          <div className="contact-field-heading">
            <label htmlFor={remarkFieldId}>{t("contactsUi.remark")}</label>
            {remarkStatus}
          </div>
          <input
            ref={remarkInput}
            id={remarkFieldId}
            value={remarkValue}
            placeholder={t("contactsUi.remarkPlaceholder")}
            disabled={locked}
            aria-invalid={remarkTooLong || !!remarkDetail || undefined}
            onChange={(e) => onRemarkChange(e.target.value)}
            onBlur={onRemarkBlur}
          />
          {(remarkTooLong || remarkDetail) && (
            <small className="contact-field-problem" role="alert">
              {remarkTooLong ? t("contactsUi.remarkTooLong") : remarkDetail}
            </small>
          )}
        </div>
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
                  <input
                    id={`${remarkFieldId}-chats-only`}
                    type="checkbox"
                    role="switch"
                    aria-checked={privacy.chatsOnly}
                    checked={privacy.chatsOnly}
                    onChange={(e) => onPrivacyChange({ ...privacy, chatsOnly: e.target.checked })}
                  />
                </div>
                {!privacy.chatsOnly && (
                  <>
                    <label className="contact-switch-row">
                      <span>{t("contactsUi.hideMyPosts")}</span>
                      <input
                        type="checkbox"
                        role="switch"
                        aria-checked={privacy.hideMyPosts}
                        checked={privacy.hideMyPosts}
                        onChange={(e) => onPrivacyChange({ ...privacy, hideMyPosts: e.target.checked })}
                      />
                    </label>
                    <label className="contact-switch-row">
                      <span>{t("contactsUi.hideTheirPosts")}</span>
                      <input
                        type="checkbox"
                        role="switch"
                        aria-checked={privacy.hideTheirPosts}
                        checked={privacy.hideTheirPosts}
                        onChange={(e) => onPrivacyChange({ ...privacy, hideTheirPosts: e.target.checked })}
                      />
                    </label>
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
                <label className="contact-switch-row">
                  <span>{t("contactsUi.hideTheirPosts")}</span>
                  <input
                    type="checkbox"
                    role="switch"
                    aria-checked={privacy.hideTheirPosts}
                    checked={privacy.hideTheirPosts}
                    onChange={(e) => onPrivacyChange({ chatsOnly: false, hideMyPosts: false, hideTheirPosts: e.target.checked })}
                  />
                </label>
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
            <input
              id={`${remarkFieldId}-block`}
              type="checkbox"
              role="switch"
              aria-checked={blocked || confirmBlock}
              className="contact-switch-destructive"
              disabled={locked}
              checked={blocked || confirmBlock}
              onChange={(e) => {
                if (e.target.checked) {
                  setConfirmBlock(true);
                } else if (confirmBlock && !blocked) {
                  setConfirmBlock(false);
                } else {
                  setConfirmBlock(false);
                  onBlockChange(false);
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
                    onBlockChange(true);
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

      {isWeCom && !removal && (
        <div className="contact-wecom-footer">
          <InfoPopover triggerText={t("contactsUi.wecomContact")} label={t("contactsUi.aboutWecomContact")}>
            {t("contactsUi.wecomContactPopover")}
          </InfoPopover>
        </div>
      )}
    </>
  );
}
