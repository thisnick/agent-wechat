import { useRef, useState } from "react";
import { BadgeCheck, UserPlus } from "lucide-react";
import type { FollowOfficialAccountRequest, OfficialAccountSearchResult } from "@agent-wechat/shared";
import { emojiText } from "../emoji-text.ts";
import { t } from "../i18n.ts";
import { Dialog } from "../primitives/dialog.tsx";
import { ModalHeader } from "../primitives/modal-header.tsx";
import { readableError } from "../session.ts";
import { Notice, NoticeDescription, NoticeTitle } from "../ui.tsx";
import { shouldResetFollowAttemptKey } from "../official-accounts/official-account-error.ts";
import { officialAccountKindLabel } from "../official-accounts/official-accounts-sidebar.tsx";
import "../official-accounts/official-accounts.css";

/**
 * Preview and follow dialog for an Official Account returned by OmniSearch's
 * explicit On WeChat lookup (reusing the Official Accounts card styling and
 * idempotent follow flow).
 */
export function OmniOfficialAccountPreviewDialog({
  match,
  onFollow,
  onOpenExisting,
  onClose,
}: {
  match: OfficialAccountSearchResult;
  onFollow: (input: FollowOfficialAccountRequest, idempotencyKey?: string) => Promise<string | null>;
  onOpenExisting: (id: string) => void;
  onClose: () => void;
}) {
  const followAttemptKeyRef = useRef<{ target: string; key: string } | null>(null);
  const [following, setFollowing] = useState(false);
  const [followError, setFollowError] = useState<string | null>(null);

  async function handleFollow() {
    if (following || !match.targetRef) return;
    const target = `ref:${match.targetRef}`;
    if (followAttemptKeyRef.current?.target !== target) {
      followAttemptKeyRef.current = { target, key: `oa-follow-${crypto.randomUUID()}` };
    }
    const idempotencyKey = followAttemptKeyRef.current.key;
    setFollowing(true);
    setFollowError(null);
    try {
      const canonical = await onFollow({ targetRef: match.targetRef }, idempotencyKey);
      followAttemptKeyRef.current = null;
      onClose();
      if (canonical) onOpenExisting(canonical);
    } catch (error) {
      if (shouldResetFollowAttemptKey(error)) {
        followAttemptKeyRef.current = null;
      }
      setFollowError(readableError(error));
    } finally {
      setFollowing(false);
    }
  }

  return (
    <Dialog
      size="md"
      labelledBy="omni-oa-preview-title"
      busy={following}
      closeDisabled={following}
      className="oa-dialog"
      onClose={onClose}
    >
      <ModalHeader
        titleId="omni-oa-preview-title"
        title={emojiText(match.displayName)}
        closeLabel={t("officialAccounts.close")}
        closeDisabled={following}
        onClose={onClose}
      />

      {followError && (
        <Notice tone="error">
          <NoticeTitle>{t("officialAccounts.couldntFollow")}</NoticeTitle>
          <NoticeDescription>{followError}</NoticeDescription>
        </Notice>
      )}

      <section className="oa-search-result" aria-label={match.displayName}>
        <div className="oa-profile-title-row">
          <span className="omni-kind-tag is-official">{t("omniSearch.tagOfficialAccount")}</span>
          {match.verified && (
            <span className="oa-pill is-verified">
              <BadgeCheck size={12} aria-hidden="true" />
              <span>{t("officialAccounts.verified")}</span>
            </span>
          )}
          <span className="oa-pill">{officialAccountKindLabel(match.kind)}</span>
        </div>
        {match.alias && <p className="oa-profile-id">{t("officialAccounts.wechatIdLabel", { id: match.alias })}</p>}
        {match.signature && <p className="oa-profile-bio">{emojiText(match.signature)}</p>}
        {(match.verifyInfo || match.hasMenu) && (
          <div className="oa-profile-facts">
            {match.verifyInfo && <span className="oa-fact">{emojiText(match.verifyInfo)}</span>}
            {match.hasMenu && <span className="oa-fact">{t("officialAccounts.menuSummary", { count: match.menuItemCount })}</span>}
          </div>
        )}
        <div className="oa-dialog-actions">
          {match.followed && match.existingAccountId ? (
            <>
              <span className="oa-pill">{t("officialAccounts.alreadyFollowed")}</span>
              <button
                type="button"
                className="oa-primary-btn"
                onClick={() => {
                  const targetId = match.existingAccountId;
                  onClose();
                  if (targetId) onOpenExisting(targetId);
                }}
              >
                <span>{t("officialAccounts.openAccount")}</span>
              </button>
            </>
          ) : (
            <button type="button" className="oa-primary-btn" disabled={following || !match.targetRef} onClick={() => void handleFollow()}>
              <UserPlus size={14} aria-hidden="true" />
              <span>{following ? t("officialAccounts.following") : t("officialAccounts.followAction")}</span>
            </button>
          )}
        </div>
      </section>
    </Dialog>
  );
}
