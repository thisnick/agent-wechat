import { useId, useState, type ReactNode, type RefObject } from "react";
import { t } from "./i18n.ts";
import type { ContactPrivacy } from "./contact-privacy.ts";
import { InfoPopover } from "./info-popover.tsx";
import { Switch } from "./primitives/switch.tsx";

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
    </>
  );
}
