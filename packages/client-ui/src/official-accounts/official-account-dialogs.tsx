import { type FormEvent, useRef, useState } from "react";
import { BadgeCheck, Search, UserPlus } from "lucide-react";
import type { FollowOfficialAccountRequest, OfficialAccountSearchResult } from "@agent-wechat/shared";
import { emojiText } from "../emoji-text.ts";
import { t } from "../i18n.ts";
import { Dialog } from "../primitives/dialog.tsx";
import { ModalHeader } from "../primitives/modal-header.tsx";
import { readableError } from "../session.ts";
import { Notice, NoticeDescription, NoticeTitle } from "../ui.tsx";
import { shouldResetFollowAttemptKey } from "./official-account-error.ts";
import { officialAccountKindLabel } from "./official-accounts-sidebar.tsx";

/** Dialog to look up an Official Account by exact WeChat ID (or follow a direct gh_ ID). */
export function FollowOfficialAccountDialog({
  onSearch,
  onFollow,
  onOpenExisting,
  onClose,
}: {
  onSearch: (query: string) => Promise<OfficialAccountSearchResult>;
  onFollow: (input: FollowOfficialAccountRequest, idempotencyKey?: string) => Promise<string | null>;
  onOpenExisting: (id: string) => void;
  onClose: () => void;
}) {
  const inputRef = useRef<HTMLInputElement | null>(null);
  const followAttemptKeyRef = useRef<{ target: string; key: string } | null>(null);
  const [query, setQuery] = useState("");
  const [searching, setSearching] = useState(false);
  const [searchError, setSearchError] = useState<string | null>(null);
  const [match, setMatch] = useState<OfficialAccountSearchResult | null>(null);
  const [following, setFollowing] = useState(false);
  const [followError, setFollowError] = useState<string | null>(null);

  const trimmed = query.trim();
  const isDirectGhId = /^gh_[A-Za-z0-9_-]{3,}$/.test(trimmed);

  async function handleSearch(event: FormEvent) {
    event.preventDefault();
    if (!trimmed || searching || following) return;
    followAttemptKeyRef.current = null;
    setSearching(true);
    setSearchError(null);
    setFollowError(null);
    setMatch(null);
    try {
      const found = await onSearch(trimmed);
      setMatch(found);
    } catch (err) {
      setSearchError(readableError(err));
    } finally {
      setSearching(false);
    }
  }

  async function handleFollow(input: FollowOfficialAccountRequest) {
    if (following) return;
    const target = input.targetRef ? `ref:${input.targetRef}` : `id:${input.id ?? ""}`;
    if (followAttemptKeyRef.current?.target !== target) {
      followAttemptKeyRef.current = { target, key: `oa-follow-${crypto.randomUUID()}` };
    }
    const idempotencyKey = followAttemptKeyRef.current.key;
    setFollowing(true);
    setFollowError(null);
    try {
      const canonical = await onFollow(input, idempotencyKey);
      followAttemptKeyRef.current = null;
      onClose();
      if (canonical) onOpenExisting(canonical);
    } catch (err) {
      if (shouldResetFollowAttemptKey(err)) {
        followAttemptKeyRef.current = null;
      }
      setFollowError(readableError(err));
    } finally {
      setFollowing(false);
    }
  }

  return (
    <Dialog
      size="md"
      labelledBy="oa-follow-dialog-title"
      busy={searching || following}
      closeDisabled={following}
      initialFocusRef={inputRef}
      className="oa-dialog"
      onClose={onClose}
    >
      <ModalHeader
        titleId="oa-follow-dialog-title"
        title={t("officialAccounts.followDialogTitle")}
        subtitle={t("officialAccounts.followDialogDescription")}
        closeLabel={t("officialAccounts.close")}
        closeDisabled={following}
        onClose={onClose}
      />

      <form className="oa-dialog-search" onSubmit={(event) => void handleSearch(event)}>
        <div className="oa-dialog-input-wrap">
          <Search size={15} strokeWidth={1.8} aria-hidden="true" />
          <input
            ref={inputRef}
            type="text"
            value={query}
            placeholder={t("officialAccounts.searchIdPlaceholder")}
            aria-label={t("officialAccounts.searchIdPlaceholder")}
            disabled={searching || following}
            onChange={(event) => {
              followAttemptKeyRef.current = null;
              setQuery(event.target.value);
              setMatch(null);
              setSearchError(null);
              setFollowError(null);
            }}
          />
        </div>
        <button type="submit" className="oa-primary-btn" disabled={!trimmed || searching || following}>
          <span>{searching ? t("officialAccounts.searching") : t("officialAccounts.searchAction")}</span>
        </button>
      </form>

      {isDirectGhId && !match && (
        <div className="oa-dialog-direct">
          <button type="button" className="oa-action-btn" disabled={following || searching} onClick={() => void handleFollow({ id: trimmed })}>
            <UserPlus size={14} aria-hidden="true" />
            <span>{following ? t("officialAccounts.following") : t("officialAccounts.followDirectly")}</span>
          </button>
        </div>
      )}

      {searchError && (
        <Notice tone="error">
          <NoticeTitle>{t("officialAccounts.couldntSearch")}</NoticeTitle>
          <NoticeDescription>{searchError}</NoticeDescription>
        </Notice>
      )}

      {followError && (
        <Notice tone="error">
          <NoticeTitle>{t("officialAccounts.couldntFollow")}</NoticeTitle>
          <NoticeDescription>{followError}</NoticeDescription>
        </Notice>
      )}

      {match && (
        <section className="oa-search-result" aria-label={match.displayName}>
          <div className="oa-profile-title-row">
            <h3>{emojiText(match.displayName)}</h3>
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
          <div className="oa-profile-facts">
            {match.verifyInfo && <span className="oa-fact">{emojiText(match.verifyInfo)}</span>}
            {match.hasMenu && <span className="oa-fact">{t("officialAccounts.menuSummary", { count: match.menuItemCount })}</span>}
          </div>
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
              <button
                type="button"
                className="oa-primary-btn"
                disabled={following || !match.targetRef}
                onClick={() => {
                  if (match.targetRef) void handleFollow({ targetRef: match.targetRef });
                }}
              >
                <UserPlus size={14} aria-hidden="true" />
                <span>{following ? t("officialAccounts.following") : t("officialAccounts.followAction")}</span>
              </button>
            )}
          </div>
        </section>
      )}
    </Dialog>
  );
}

/** Confirmation dialog before unfollowing an Official Account. */
export function UnfollowOfficialAccountDialog({
  displayName,
  busy,
  onConfirm,
  onClose,
}: {
  displayName: string;
  busy: boolean;
  onConfirm: () => void;
  onClose: () => void;
}) {
  return (
    <Dialog
      size="sm"
      labelledBy="oa-unfollow-dialog-title"
      describedBy="oa-unfollow-dialog-description"
      busy={busy}
      closeDisabled={busy}
      className="oa-dialog"
      onClose={onClose}
    >
      <ModalHeader
        titleId="oa-unfollow-dialog-title"
        title={t("officialAccounts.unfollowDialogTitle", { name: displayName })}
        closeLabel={t("officialAccounts.close")}
        closeDisabled={busy}
        onClose={onClose}
      />
      <p id="oa-unfollow-dialog-description" className="oa-dialog-subtitle">
        {t("officialAccounts.unfollowDialogDescription")}
      </p>
      <div className="oa-dialog-actions">
        <button type="button" className="oa-action-btn" disabled={busy} onClick={onClose}>
          <span>{t("media.cancel")}</span>
        </button>
        <button type="button" className="oa-danger-btn" disabled={busy} onClick={onConfirm}>
          <span>{busy ? t("officialAccounts.unfollowing") : t("officialAccounts.unfollowAction")}</span>
        </button>
      </div>
    </Dialog>
  );
}
