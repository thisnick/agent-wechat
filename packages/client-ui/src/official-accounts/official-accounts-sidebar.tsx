import { useMemo } from "react";
import { BadgeCheck, Newspaper, Plus, RefreshCw, Search, Star } from "lucide-react";
import type { OfficialAccount, OfficialAccountKind } from "@agent-wechat/shared";
import { HubAvatar } from "../avatars.tsx";
import type { Connection } from "../connection.ts";
import type { LocalHubStatus } from "../desktop.ts";
import { emojiText } from "../emoji-text.ts";
import { t } from "../i18n.ts";
import { router } from "../router.ts";
import type { Account, SessionState } from "../session.ts";
import { CloseButton, Notice, NoticeDescription, NoticeTitle } from "../ui.tsx";
import type { OfficialAccountFilterId, OfficialAccountsState } from "./use-official-accounts.ts";
import "../primitives/spinner.css";
import "./official-accounts.css";

const FILTER_OPTIONS: readonly OfficialAccountFilterId[] = ["all", "subscription", "service", "starred"];

export function officialAccountKindLabel(kind: OfficialAccountKind): string {
  switch (kind) {
    case "subscription":
      return t("officialAccounts.kindSubscription");
    case "service":
      return t("officialAccounts.kindService");
    default:
      return t("officialAccounts.kindOther");
  }
}

function filterChipLabel(filter: OfficialAccountFilterId): string {
  switch (filter) {
    case "all":
      return t("officialAccounts.filterAll");
    case "subscription":
      return t("officialAccounts.filterSubscription");
    case "service":
      return t("officialAccounts.filterService");
    case "starred":
      return t("officialAccounts.filterStarred");
  }
}

function matchesFilter(account: OfficialAccount, filter: OfficialAccountFilterId, query: string): boolean {
  if (filter === "subscription" && account.kind !== "subscription") return false;
  if (filter === "service" && account.kind !== "service") return false;
  if (filter === "starred" && !account.starred) return false;
  const trimmed = query.trim().toLowerCase();
  if (!trimmed) return true;
  const terms = trimmed.split(/\s+/).filter(Boolean);
  const haystack = [account.displayName, account.nickname, account.alias, account.id, account.signature, account.verifyInfo]
    .filter((value): value is string => Boolean(value))
    .join(" ")
    .toLowerCase();
  return terms.every((term) => haystack.includes(term));
}

/** Left-hand sidebar for the Official Accounts tab: filters, combined feed shortcut, and followed accounts. */
export function OfficialAccountsSidebar({
  connection,
  state,
  account,
  simulator,
  here,
  selectedId,
  officialAccounts,
  onOpenFeed,
  localHubBanner,
  localHubStatus,
  setFocusTroubleshoot,
}: {
  connection: Connection;
  state: SessionState;
  account: Account | undefined;
  simulator: boolean;
  here: { server: string; account: string };
  selectedId: string | null;
  officialAccounts: OfficialAccountsState;
  onOpenFeed: () => void;
  localHubBanner: string | null;
  localHubStatus: LocalHubStatus | null;
  setFocusTroubleshoot: (focus: boolean) => void;
}) {
  const visibleAccounts = useMemo(
    () => officialAccounts.accounts.filter((item) => matchesFilter(item, officialAccounts.filter, officialAccounts.searchQuery)),
    [officialAccounts.accounts, officialAccounts.filter, officialAccounts.searchQuery],
  );
  const refreshing = officialAccounts.accountsLoading || officialAccounts.feedLoading;

  return (
    <aside className="sidebar oa-sidebar">
      <div className="side-head oa-side-head">
        <div className="eyebrow">{account?.alias || "AgentWechat"}</div>
        <div className="title-row oa-title-row">
          <h1>{t("officialAccounts.heading")}</h1>
          <div className="oa-title-actions">
            {!officialAccounts.routeUnsupported && (
              <button
                type="button"
                className="oa-icon-btn"
                aria-label={t("officialAccounts.followButton")}
                title={t("officialAccounts.followButton")}
                onClick={() => officialAccounts.setFollowDialogOpen(true)}
              >
                <Plus size={15} strokeWidth={2} aria-hidden="true" />
              </button>
            )}
            <button
              type="button"
              className={`oa-icon-btn${refreshing ? " is-spinning" : ""}`}
              aria-label={t("main.refresh")}
              title={t("main.refresh")}
              disabled={refreshing}
              onClick={officialAccounts.reloadAll}
            >
              <RefreshCw size={14} strokeWidth={1.9} aria-hidden="true" />
            </button>
          </div>
        </div>
        {!officialAccounts.routeUnsupported && (
          <>
            <div className="search oa-search">
              <Search size={15} strokeWidth={1.8} aria-hidden="true" />
              <input
                type="search"
                value={officialAccounts.searchQuery}
                placeholder={t("officialAccounts.filterPlaceholder")}
                aria-label={t("officialAccounts.filterPlaceholder")}
                onChange={(event) => officialAccounts.setSearchQuery(event.target.value)}
              />
              {officialAccounts.searchQuery && (
                <CloseButton
                  size="xs"
                  shape="circle"
                  className="oa-search-clear"
                  label={t("officialAccounts.clearFilter")}
                  title={false}
                  onClick={() => officialAccounts.setSearchQuery("")}
                />
              )}
            </div>
            <div className="oa-filters" role="toolbar" aria-label={t("officialAccounts.filterByKind")}>
              {FILTER_OPTIONS.map((option) => (
                <button
                  key={option}
                  type="button"
                  className="filter-chip"
                  aria-pressed={officialAccounts.filter === option}
                  onClick={() => officialAccounts.setFilter(option)}
                >
                  {filterChipLabel(option)}
                </button>
              ))}
            </div>
          </>
        )}
      </div>

      <div className="oa-sidebar-scroll">
        {officialAccounts.routeUnsupported ? (
          <div className="oa-sidebar-unsupported">
            <Notice>
              <NoticeTitle>{t("officialAccounts.hubUpdateTitle")}</NoticeTitle>
              <NoticeDescription>{t("officialAccounts.hubUpdateDescription")}</NoticeDescription>
            </Notice>
          </div>
        ) : (
          <>
            <button
              type="button"
              className={`oa-all-row${selectedId === null ? " selected" : ""}`}
              aria-current={selectedId === null ? "page" : undefined}
              onClick={onOpenFeed}
            >
              <span className="oa-all-icon" aria-hidden="true">
                <Newspaper size={16} strokeWidth={1.75} />
              </span>
              <span className="oa-row-copy">
                <strong className="oa-row-name">{t("officialAccounts.allAccounts")}</strong>
                <span className="oa-row-preview">{t("officialAccounts.allAccountsHint")}</span>
              </span>
            </button>

            <section className="oa-accounts-section" aria-label={t("officialAccounts.accountsHeading")}>
              <div className="oa-section-head">
                <span>{t("officialAccounts.accountsCount", { count: visibleAccounts.length })}</span>
              </div>

              {officialAccounts.accountsLoading && officialAccounts.accounts.length === 0 ? (
                <div className="oa-list-skeleton" role="status" aria-label={t("officialAccounts.loadingList")}>
                  <div className="oa-shimmer-row" />
                  <div className="oa-shimmer-row" />
                  <div className="oa-shimmer-row" />
                </div>
              ) : visibleAccounts.length === 0 ? (
                <p className="no-results oa-no-results">
                  {officialAccounts.searchQuery || officialAccounts.filter !== "all"
                    ? t("officialAccounts.noMatchingAccounts")
                    : t("officialAccounts.noFollowedAccounts")}
                </p>
              ) : (
                <div className="oa-list">
                  {visibleAccounts.map((item) => {
                    const selected = selectedId === item.id;
                    const preview = item.signature?.trim() || item.alias?.trim() || officialAccountKindLabel(item.kind);
                    return (
                      <button
                        key={item.id}
                        type="button"
                        className={`oa-row${selected ? " selected" : ""}`}
                        aria-current={selected ? "page" : undefined}
                        onClick={() => router.push({ name: "official-account", ...here, officialAccount: item.id })}
                      >
                        <span className="oa-row-avatar" aria-hidden="true">
                          <HubAvatar connection={connection} account={here.account} username={item.id} name={item.displayName} />
                        </span>
                        <span className="oa-row-copy">
                          <span className="oa-row-top">
                            <strong className="oa-row-name">{emojiText(item.displayName)}</strong>
                            {item.verified && (
                              <span className="oa-verified-icon" title={t("officialAccounts.verified")} aria-hidden="true">
                                <BadgeCheck size={13} />
                              </span>
                            )}
                            {item.starred && (
                              <span className="oa-starred-icon" title={t("officialAccounts.starred")} aria-hidden="true">
                                <Star size={12} />
                              </span>
                            )}
                          </span>
                          <span className="oa-row-preview">{emojiText(preview)}</span>
                        </span>
                      </button>
                    );
                  })}
                </div>
              )}
            </section>
          </>
        )}
      </div>

      <div className="side-footer">
        {localHubBanner ? (
          <button
            type="button"
            className="side-footer-action"
            onClick={() => {
              setFocusTroubleshoot(true);
              router.push({ name: "settings", ...here });
            }}
          >
            <i className="status-dot off" />
            {localHubStatus?.state === "starting"
              ? t("main.localHubFooterStarting")
              : localHubStatus?.state === "official_conflict"
                ? t("main.localHubFooterOfficial")
                : t("main.localHubFooterStopped")}
          </button>
        ) : (
          <span>
            <i className={`status-dot ${!state.connected ? "off" : ""}`} />
            {state.connected ? t("main.agentWechatHubConnected") : state.reconnecting ? t("main.reconnectingLiveUpdates") : t("main.connectingAgentWechatHub")}
          </span>
        )}
        {simulator && <span className="sim-label">{t("main.simulator")}</span>}
      </div>
    </aside>
  );
}
