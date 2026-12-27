import { useState } from "react";
import { ArrowLeft, ArrowUpRight, BadgeCheck, BookOpen, MessageSquare, Newspaper, RefreshCw, Star, UserMinus } from "lucide-react";
import type { OfficialAccount, OfficialAccountArticleItem, OfficialAccountFeedItem } from "@agent-wechat/shared";
import { webAddress } from "../article-markdown.ts";
import { ArticleReaderDialog } from "../article-reader.tsx";
import { HubAvatar } from "../avatars.tsx";
import type { Connection } from "../connection.ts";
import { emojiText } from "../emoji-text.ts";
import { formatLocale, t } from "../i18n.ts";
import { InfiniteScrollSentinel } from "../infinite-scroll.tsx";
import { Spinner } from "../primitives/spinner.tsx";
import { router } from "../router.ts";
import type { ViewRoute } from "../routes.ts";
import { Notice, NoticeAction, NoticeDescription, NoticeTitle } from "../ui.tsx";
import { FollowOfficialAccountDialog, UnfollowOfficialAccountDialog } from "./official-account-dialogs.tsx";
import { officialAccountKindLabel } from "./official-accounts-sidebar.tsx";
import type { OfficialAccountsState } from "./use-official-accounts.ts";
import "./official-accounts.css";

type ActiveArticle = {
  messageId: string;
  accountName: string;
  item: OfficialAccountArticleItem;
};

function formatPushDate(value: string | undefined): string | null {
  if (!value) return null;
  const parsed = new Date(value);
  if (Number.isNaN(parsed.getTime())) return null;
  return parsed.toLocaleString(formatLocale(), { dateStyle: "medium", timeStyle: "short" });
}

function OfficialAccountProfileCard({
  connection,
  accountId,
  officialAccount,
  refreshing,
  starring,
  unfollowing,
  onRefresh,
  onToggleStar,
  onRequestUnfollow,
  onOpenChat,
}: {
  connection: Connection;
  accountId: string;
  officialAccount: OfficialAccount;
  refreshing: boolean;
  starring: boolean;
  unfollowing: boolean;
  onRefresh: () => void;
  onToggleStar: () => void;
  onRequestUnfollow: () => void;
  onOpenChat: () => void;
}) {
  const mutating = starring || unfollowing;
  return (
    <section className="oa-profile-card" aria-label={officialAccount.displayName}>
      <div className="oa-profile-head">
        <span className="oa-profile-avatar" aria-hidden="true">
          <HubAvatar connection={connection} account={accountId} username={officialAccount.id} name={officialAccount.displayName} />
        </span>
        <div className="oa-profile-meta">
          <div className="oa-profile-title-row">
            <h2>{emojiText(officialAccount.displayName)}</h2>
            {officialAccount.verified && (
              <span className="oa-pill is-verified">
                <BadgeCheck size={12} aria-hidden="true" />
                <span>{t("officialAccounts.verified")}</span>
              </span>
            )}
            <span className="oa-pill">{officialAccountKindLabel(officialAccount.kind)}</span>
            {officialAccount.starred && (
              <span className="oa-pill is-starred">
                <Star size={11} aria-hidden="true" />
                <span>{t("officialAccounts.starred")}</span>
              </span>
            )}
          </div>
          <p className="oa-profile-id">{t("officialAccounts.wechatIdLabel", { id: officialAccount.alias || officialAccount.id })}</p>
        </div>
        <div className="oa-profile-actions">
          {officialAccount.followed && (
            <button type="button" className="oa-action-btn" disabled={mutating} onClick={onToggleStar}>
              <Star size={14} aria-hidden="true" />
              <span>
                {starring ? t("officialAccounts.updating") : officialAccount.starred ? t("officialAccounts.unstarAction") : t("officialAccounts.starAction")}
              </span>
            </button>
          )}
          <button type="button" className="oa-action-btn" disabled={refreshing || mutating} onClick={onRefresh}>
            <RefreshCw size={14} className={refreshing ? "oa-spin" : undefined} aria-hidden="true" />
            <span>{refreshing ? t("officialAccounts.refreshing") : t("officialAccounts.refresh")}</span>
          </button>
          {officialAccount.followed && (
            <button type="button" className="oa-action-btn is-subtle-danger" disabled={mutating} onClick={onRequestUnfollow}>
              <UserMinus size={14} aria-hidden="true" />
              <span>{t("officialAccounts.unfollowAction")}</span>
            </button>
          )}
          <button type="button" className="oa-primary-btn" onClick={onOpenChat}>
            <MessageSquare size={14} aria-hidden="true" />
            <span>{t("officialAccounts.openChat")}</span>
          </button>
        </div>
      </div>

      {officialAccount.signature && <p className="oa-profile-bio">{emojiText(officialAccount.signature)}</p>}

      <div className="oa-profile-facts">
        {officialAccount.verifyInfo && <span className="oa-fact">{emojiText(officialAccount.verifyInfo)}</span>}
        {officialAccount.hasMenu && <span className="oa-fact">{t("officialAccounts.menuSummary", { count: officialAccount.menuItemCount })}</span>}
        {officialAccount.pinned && <span className="oa-fact">{t("officialAccounts.pinned")}</span>}
        {officialAccount.muted && <span className="oa-fact">{t("officialAccounts.muted")}</span>}
      </div>
    </section>
  );
}

function FeedPushCard({
  connection,
  accountId,
  here,
  push,
  showAccountLink,
  onReadArticle,
}: {
  connection: Connection;
  accountId: string;
  here: { server: string; account: string };
  push: OfficialAccountFeedItem;
  showAccountLink: boolean;
  onReadArticle: (article: ActiveArticle) => void;
}) {
  const pushDate = formatPushDate(push.createdAt);

  return (
    <article className="oa-push-card">
      <header className="oa-push-head">
        {showAccountLink ? (
          <button type="button" className="oa-push-author" onClick={() => router.push({ name: "official-account", ...here, officialAccount: push.accountId })}>
            <span className="oa-push-avatar" aria-hidden="true">
              <HubAvatar connection={connection} account={accountId} username={push.accountId} name={push.accountName} />
            </span>
            <span className="oa-push-author-name">{emojiText(push.accountName)}</span>
            <span className="oa-pill">{officialAccountKindLabel(push.accountKind)}</span>
          </button>
        ) : (
          <span className="oa-push-author-static">
            <span className="oa-push-author-name">{emojiText(push.accountName)}</span>
          </span>
        )}
        {pushDate && (
          <time className="oa-push-date" dateTime={push.createdAt}>
            {pushDate}
          </time>
        )}
      </header>

      <div className="oa-push-items">
        {push.articles.map((item, position) => {
          const title = item.title.trim() || item.digest?.trim() || t("officialAccounts.articlePosition", { index: item.index + 1 });
          const href = item.url ? webAddress(item.url) : null;
          const isCover = position === 0;
          return (
            <div key={item.index} className={`oa-article-row${isCover ? " is-cover" : ""}`}>
              <div className="oa-article-copy">
                <div className="oa-article-title-line">
                  <h3 className="oa-article-title">{emojiText(title)}</h3>
                  {push.articles.length > 1 && (
                    <span className="oa-article-index">
                      {isCover ? t("officialAccounts.coverArticle") : t("officialAccounts.articlePosition", { index: item.index + 1 })}
                    </span>
                  )}
                </div>
                {item.digest?.trim() && item.digest.trim() !== title && <p className="oa-article-digest">{emojiText(item.digest.trim())}</p>}
              </div>
              <div className="oa-article-actions">
                {item.articleReadable && (
                  <button
                    type="button"
                    className="oa-read-btn"
                    aria-haspopup="dialog"
                    aria-label={t("officialAccounts.readArticleTitle", { title })}
                    onClick={() => onReadArticle({ messageId: push.messageId, accountName: push.accountName, item })}
                  >
                    <BookOpen size={14} aria-hidden="true" />
                    <span>{t("officialAccounts.readArticle")}</span>
                  </button>
                )}
                {href && (
                  <a className="oa-link-btn" href={href} target="_blank" rel="noopener noreferrer">
                    <span>{t("officialAccounts.openOriginal")}</span>
                    <ArrowUpRight size={13} aria-hidden="true" />
                  </a>
                )}
              </div>
            </div>
          );
        })}
      </div>
    </article>
  );
}

/** Right-hand workspace pane for Official Accounts: combined article feed or one account's profile and articles. */
export function OfficialAccountsWorkspace({
  connection,
  here,
  view,
  officialAccounts,
  mobileFeedOpen = false,
  onCloseMobileFeed,
  onOpenChat,
}: {
  connection: Connection;
  here: { server: string; account: string };
  view: Extract<ViewRoute, { name: "official-accounts" | "official-account" }>;
  officialAccounts: OfficialAccountsState;
  mobileFeedOpen?: boolean;
  onCloseMobileFeed?: () => void;
  onOpenChat: (threadId: string) => void;
}) {
  const [activeArticle, setActiveArticle] = useState<ActiveArticle | null>(null);
  const [confirmUnfollow, setConfirmUnfollow] = useState<{ account: string; target: OfficialAccount } | null>(null);
  const selectedId = view.name === "official-account" ? view.officialAccount : null;
  const selected = officialAccounts.selectedAccount;
  const refreshingSelected = selectedId != null && officialAccounts.refreshingAccountId === selectedId;
  const showBack = Boolean(selectedId) || mobileFeedOpen;
  const starringSelected = selectedId != null && officialAccounts.mutatingAction?.accountId === selectedId && officialAccounts.mutatingAction.kind === "star";
  const unfollowingSelected =
    selectedId != null && officialAccounts.mutatingAction?.accountId === selectedId && officialAccounts.mutatingAction.kind === "unfollow";
  const activeConfirmUnfollow =
    confirmUnfollow && confirmUnfollow.account === here.account && confirmUnfollow.target.id === selectedId ? confirmUnfollow.target : null;
  const sameLoadError = Boolean(officialAccounts.accountsError && officialAccounts.feedError && officialAccounts.accountsError === officialAccounts.feedError);

  return (
    <main className="workspace oa-workspace">
      <header className="oa-topbar">
        <div className="oa-topbar-left">
          {showBack && (
            <button
              type="button"
              className="oa-back-btn"
              aria-label={t("officialAccounts.backToList")}
              onClick={() => {
                if (selectedId) {
                  router.push({ name: "official-accounts", ...here });
                } else {
                  onCloseMobileFeed?.();
                }
              }}
            >
              <ArrowLeft size={16} aria-hidden="true" />
            </button>
          )}
          <h2 className="oa-topbar-title">{selected ? emojiText(selected.displayName) : t("officialAccounts.feedHeading")}</h2>
        </div>
        {!selectedId && officialAccounts.accounts.length > 0 && (
          <span className="oa-topbar-count">{t("officialAccounts.accountsCount", { count: officialAccounts.accounts.length })}</span>
        )}
      </header>

      <div className="oa-scroll">
        <div className="oa-canvas">
          {officialAccounts.routeUnsupported ? (
            <Notice>
              <NoticeTitle>{t("officialAccounts.hubUpdateTitle")}</NoticeTitle>
              <NoticeDescription>{t("officialAccounts.hubUpdateDescription")}</NoticeDescription>
            </Notice>
          ) : (
            <>
              {officialAccounts.accountsError && (
                <Notice tone="error">
                  <NoticeTitle>{t("officialAccounts.couldntLoadList")}</NoticeTitle>
                  <NoticeDescription>{officialAccounts.accountsError}</NoticeDescription>
                  <NoticeAction>
                    <button type="button" onClick={officialAccounts.reloadAll}>
                      {t("officialAccounts.retry")}
                    </button>
                  </NoticeAction>
                </Notice>
              )}

              {selectedId && selected && (
                <OfficialAccountProfileCard
                  connection={connection}
                  accountId={here.account}
                  officialAccount={selected}
                  refreshing={refreshingSelected}
                  starring={starringSelected}
                  unfollowing={unfollowingSelected}
                  onRefresh={() => void officialAccounts.refreshAccount(selected.id)}
                  onToggleStar={() => void officialAccounts.toggleStarAccount(selected.id, !selected.starred)}
                  onRequestUnfollow={() => setConfirmUnfollow({ account: here.account, target: selected })}
                  onOpenChat={() => onOpenChat(selected.id)}
                />
              )}

              {selectedId && !selected && !officialAccounts.selectedAccountLoading && !officialAccounts.accountsError && (
                <Notice tone="error">
                  <NoticeTitle>{t("officialAccounts.accountNotFound")}</NoticeTitle>
                </Notice>
              )}

              {officialAccounts.mutationError && (
                <Notice tone="error">
                  <NoticeTitle>
                    {officialAccounts.mutationError.kind === "unfollow" ? t("officialAccounts.couldntUnfollow") : t("officialAccounts.couldntUpdateStar")}
                  </NoticeTitle>
                  <NoticeDescription>{officialAccounts.mutationError.message}</NoticeDescription>
                  <NoticeAction>
                    <button type="button" onClick={officialAccounts.clearMutationError}>
                      {t("main.dismiss")}
                    </button>
                  </NoticeAction>
                </Notice>
              )}

              {officialAccounts.refreshError && (
                <Notice tone="error">
                  <NoticeTitle>{t("officialAccounts.couldntRefresh")}</NoticeTitle>
                  <NoticeDescription>{officialAccounts.refreshError}</NoticeDescription>
                  <NoticeAction>
                    <button type="button" onClick={officialAccounts.clearRefreshFeedback}>
                      {t("main.dismiss")}
                    </button>
                  </NoticeAction>
                </Notice>
              )}

              {officialAccounts.refreshNotice && (
                <Notice>
                  <NoticeDescription>{t("officialAccounts.refreshedNotice")}</NoticeDescription>
                </Notice>
              )}

              {sameLoadError ? null : officialAccounts.feedError ? (
                <Notice tone="error">
                  <NoticeTitle>{t("officialAccounts.couldntLoadFeed")}</NoticeTitle>
                  <NoticeDescription>{officialAccounts.feedError}</NoticeDescription>
                  <NoticeAction>
                    <button type="button" onClick={officialAccounts.reloadAll}>
                      {t("officialAccounts.retry")}
                    </button>
                  </NoticeAction>
                </Notice>
              ) : officialAccounts.feedLoading && officialAccounts.feedItems.length === 0 ? (
                <div className="oa-loading-state" role="status">
                  <Spinner size="md" />
                  <span>{t("officialAccounts.loadingFeed")}</span>
                </div>
              ) : officialAccounts.feedItems.length === 0 && !officialAccounts.feedNextCursor ? (
                <div className="oa-empty-state">
                  <span className="oa-empty-icon" aria-hidden="true">
                    <Newspaper size={22} strokeWidth={1.6} />
                  </span>
                  <p>{selectedId ? t("officialAccounts.noArticlesForAccount") : t("officialAccounts.noArticlesYet")}</p>
                </div>
              ) : (
                <div className="oa-feed-list">
                  {officialAccounts.feedItems.map((push) => (
                    <FeedPushCard
                      key={push.messageId}
                      connection={connection}
                      accountId={here.account}
                      here={here}
                      push={push}
                      showAccountLink={selectedId === null}
                      onReadArticle={setActiveArticle}
                    />
                  ))}
                  <InfiniteScrollSentinel
                    hasMore={Boolean(officialAccounts.feedNextCursor)}
                    cursor={officialAccounts.feedNextCursor}
                    loading={officialAccounts.feedLoadingMore}
                    error={officialAccounts.feedLoadMoreError}
                    onLoadMore={officialAccounts.loadMoreFeed}
                    loadingLabel={t("officialAccounts.loadingMore")}
                    retryLabel={t("officialAccounts.retry")}
                  />
                </div>
              )}
            </>
          )}
        </div>
      </div>

      {activeArticle && (
        <ArticleReaderDialog
          source={{ kind: "message", accountId: here.account, messageId: activeArticle.messageId, itemIndex: activeArticle.item.index }}
          fallbackTitle={activeArticle.item.title}
          fallbackSource={activeArticle.accountName}
          fallbackUrl={activeArticle.item.url}
          connection={connection}
          close={() => setActiveArticle(null)}
        />
      )}

      {officialAccounts.followDialogOpen && (
        <FollowOfficialAccountDialog
          onSearch={officialAccounts.searchAccount}
          onFollow={officialAccounts.followAccount}
          onOpenExisting={(id) => router.push({ name: "official-account", ...here, officialAccount: id })}
          onClose={() => officialAccounts.setFollowDialogOpen(false)}
        />
      )}

      {activeConfirmUnfollow && (
        <UnfollowOfficialAccountDialog
          displayName={activeConfirmUnfollow.displayName}
          busy={officialAccounts.mutatingAction?.accountId === activeConfirmUnfollow.id && officialAccounts.mutatingAction.kind === "unfollow"}
          onConfirm={() => {
            const target = activeConfirmUnfollow;
            void officialAccounts.unfollowAccount(target.id).then((ok) => {
              setConfirmUnfollow(null);
              if (ok) router.push({ name: "official-accounts", ...here });
            });
          }}
          onClose={() => setConfirmUnfollow(null)}
        />
      )}
    </main>
  );
}
