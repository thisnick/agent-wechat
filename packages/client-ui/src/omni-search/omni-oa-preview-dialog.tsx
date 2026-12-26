import type { FollowOfficialAccountRequest, OfficialAccountSearchResult } from "@agent-wechat/shared";
import { emojiText } from "../emoji-text.ts";
import { t } from "../i18n.ts";
import { OfficialAccountSearchResultCard, useOfficialAccountFollow } from "../official-accounts/official-account-dialogs.tsx";
import "../official-accounts/official-accounts.css";
import { Dialog } from "../primitives/dialog.tsx";
import { ModalHeader } from "../primitives/modal-header.tsx";
import { Notice, NoticeDescription, NoticeTitle } from "../ui.tsx";

/**
 * Preview and follow dialog for an Official Account returned by OmniSearch's
 * explicit On WeChat lookup, sharing the Official Accounts follow hook and
 * search-result card.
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
  const { following, followError, handleFollow } = useOfficialAccountFollow({ onFollow, onOpenExisting, onClose });

  return (
    <Dialog size="md" labelledBy="omni-oa-preview-title" busy={following} closeDisabled={following} className="oa-dialog" onClose={onClose}>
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

      <OfficialAccountSearchResultCard
        match={match}
        following={following}
        titleSlot={<span className="omni-kind-tag is-official">{t("omniSearch.tagOfficialAccount")}</span>}
        onFollowTarget={(targetRef) => void handleFollow({ targetRef })}
        onOpenExisting={onOpenExisting}
        onClose={onClose}
      />
    </Dialog>
  );
}
