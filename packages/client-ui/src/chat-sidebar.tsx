import { useCallback, useRef, useState } from "react";
import type { MessageReminder, NativeThread } from "@agent-wechat/shared";
import type { RequestSelection, useContactRequests } from "./contact-requests.tsx";
import { ContactsSidebarList } from "./contacts-sidebar-list.tsx";
import { ConversationRow } from "./conversation-row.tsx";
import { ConversationFilterBar } from "./conversation-filter-bar.tsx";
import type { ConversationCategory } from "./conversation-filters.ts";
import { t } from "./i18n.ts";
import type { LocalHubStatus } from "./desktop.ts";
import type { Connection } from "./connection.ts";
import { RemindersHeaderButton } from "./message-reminders.tsx";
import { buildChatSidebarItems } from "./minimized-groups.ts";
import { MinimizedGroupsEmpty, MinimizedGroupsHeader, MinimizedGroupsRow } from "./minimized-groups.tsx";
import { PullToRefreshIndicator, usePullToRefresh } from "./pull-to-refresh.tsx";
import { readableError, type Account, type SessionState } from "./session.ts";
import { Button, Icon } from "./ui.tsx";
import { HubAvatar } from "./avatars.tsx";
import { router } from "./router.ts";
import type { Route, ViewRoute } from "./routes.ts";
import type { CallControllerState } from "./calls/call-controller.ts";
import { formatNoticeBadgeCount } from "./moments/moment-notices-store.ts";

function threadLiveCall(threadId: string, callState: CallControllerState | null): "active" | "invitation" | undefined {
  if (callState?.currentCall?.ownedByThisClient && (callState.currentCall.groupId === threadId || callState.activePeerId === threadId)) return "active";
  if (callState?.conferenceInvitations.some((inv) => inv.groupId === threadId)) return "invitation";
  return undefined;
}

/** The narrow navigation rail: chats, contacts, favorites, moments, settings and the account button. */
export function ChatsRail({
  connection,
  state,
  account,
  here,
  section,
  listRoute,
  onOpenChats,
  onOpenMoments,
  requests,
  momentUnreadCount = 0,
  momentUnreadHasMore = false,
  momentFeedHasUnread = false,
  accountMenu,
  setAccountMenu,
}: {
  connection: Connection;
  state: SessionState;
  account: Account | undefined;
  here: { server: string; account: string };
  section: "chats" | "contacts" | "favorites" | "official-accounts" | "moments" | "me";
  listRoute: Route;
  onOpenChats?: () => void;
  onOpenMoments?: () => void;
  requests: ReturnType<typeof useContactRequests>;
  momentUnreadCount?: number;
  momentUnreadHasMore?: boolean;
  momentFeedHasUnread?: boolean;
  accountMenu: boolean;
  setAccountMenu: (open: boolean) => void;
}) {
  return (
    <nav className="rail" aria-label={t("main.mainNavigation")}>
      <button
        type="button"
        className={`nav-btn account-btn ${section === "me" ? "active" : ""}`}
        aria-label={t("me.railLabel")}
        title={t("me.railLabel")}
        onClick={() => router.push({ name: "me", ...here })}
      >
        <HubAvatar connection={connection} account={state.account!} username={account?.ownUsername} name={account?.alias || state.account || "?"} />
      </button>
      <div className="rail-rule" />
      <button
        className={`nav-btn ${section === "chats" ? "active" : ""}`}
        aria-label={t("main.chats")}
        onClick={() => (onOpenChats ? onOpenChats() : router.push(listRoute))}
      >
        <Icon name="chat" />
      </button>
      <button
        className={`nav-btn ${section === "contacts" ? "active" : ""}`}
        aria-label={t("main.contacts")}
        onClick={() => router.push({ name: "contacts", ...here })}
      >
        <Icon name="people" />
        {requests.count > 0 && (
          <span className="contact-request-badge" aria-label={t("contactsUi.needsReview", { count: requests.count })}>
            {requests.count}
          </span>
        )}
      </button>
      <button
        type="button"
        className={`nav-btn ${section === "favorites" ? "active" : ""}`}
        aria-label={t("main.favorites")}
        onClick={() => router.push({ name: "favorites", ...here })}
      >
        <Icon name="bookmark" />
      </button>
      <button
        type="button"
        className={`nav-btn ${section === "official-accounts" ? "active" : ""}`}
        aria-label={t("officialAccounts.title")}
        title={t("main.officialAccounts")}
        onClick={() => router.push({ name: "official-accounts", ...here })}
      >
        <Icon name="official-accounts" />
      </button>
      <button
        type="button"
        className={`nav-btn ${section === "moments" ? "active" : ""}`}
        aria-label={
          momentUnreadCount > 0
            ? momentUnreadHasMore
              ? t("moments.navUnreadLabelMore", { count: momentUnreadCount })
              : t("moments.navUnreadLabel", { count: momentUnreadCount })
            : momentFeedHasUnread
              ? t("moments.navNewPostsLabel")
              : t("moments.title")
        }
        onClick={() => (onOpenMoments ? onOpenMoments() : router.push({ name: "moments", ...here }))}
      >
        <Icon name="moments" />
        {momentUnreadCount > 0 ? (
          <span className="contact-request-badge" aria-hidden="true">
            {formatNoticeBadgeCount(momentUnreadCount, momentUnreadHasMore)}
          </span>
        ) : momentFeedHasUnread ? (
          <span className="moments-rail-dot" aria-hidden="true" />
        ) : null}
      </button>
      <div className="rail-spacer" />
      <button className="nav-btn" aria-label={t("main.settings")} onClick={() => router.push({ name: "settings", ...here })}>
        <Icon name="settings" />
      </button>
      <div className="rail-rule" />
      <button
        type="button"
        className={`nav-btn switch-account-btn ${accountMenu ? "active" : ""}`}
        aria-label={t("main.switchAccount")}
        title={t("main.switchAccount")}
        onClick={() => setAccountMenu(!accountMenu)}
      >
        <Icon name="switch-account" />
      </button>
    </nav>
  );
}

/** The list beside the rail: the conversations, minimized groups or contacts, search, filters and hub status. */
export function ChatsSidebar({
  connection,
  state,
  account,
  simulator,
  here,
  section,
  minimized,
  openMinimized,
  closeMinimized,
  activeView,
  labelsCount,
  categories,
  setCategories,
  unreadCounts,
  shownNotice,
  dismissNotice,
  routeThread,
  requests,
  threads,
  foldedThreads,
  callState,
  name,
  select,
  selectMinimized,
  query,
  setOmniScope,
  setRequestSelection,
  localHubBanner,
  localHubStatus,
  setFocusTroubleshoot,
  remindersOpen = false,
  setRemindersOpen,
  onSelectReminder,
}: {
  connection: Connection;
  state: SessionState;
  account: Account | undefined;
  simulator: boolean;
  here: { server: string; account: string };
  section: "chats" | "contacts";
  minimized: boolean;
  openMinimized: () => void;
  closeMinimized: () => void;
  activeView: ViewRoute["name"];
  labelsCount: number;
  categories: ConversationCategory[];
  setCategories: (categories: ConversationCategory[]) => void;
  unreadCounts: Record<ConversationCategory | "total", number>;
  shownNotice: string;
  dismissNotice: () => void;
  routeThread: string | null;
  requests: ReturnType<typeof useContactRequests>;
  threads: NativeThread[];
  foldedThreads: NativeThread[];
  callState: CallControllerState | null;
  name: (id: string) => string;
  select: (id: string) => void;
  selectMinimized: (id: string) => void;
  query: string;
  setOmniScope: (scope: string) => void;
  setRequestSelection: (selection: RequestSelection) => void;
  localHubBanner: string | null;
  localHubStatus: LocalHubStatus | null;
  setFocusTroubleshoot: (focus: boolean) => void;
  remindersOpen?: boolean;
  setRemindersOpen?: (open: boolean) => void;
  onSelectReminder?: (reminder: MessageReminder) => void;
}) {
  const [chatListNode, setChatListNode] = useState<HTMLDivElement | null>(null);
  const [refreshingChats, setRefreshingChats] = useState(false);
  const [chatRefreshError, setChatRefreshError] = useState<string | null>(null);
  const refreshingChatsRef = useRef(false);

  const handleRefreshChats = useCallback(async () => {
    if (!state.account || refreshingChatsRef.current) return;
    refreshingChatsRef.current = true;
    setRefreshingChats(true);
    setChatRefreshError(null);
    try {
      await connection.session.refreshConversations(state.account);
    } catch (error) {
      setChatRefreshError(readableError(error));
    } finally {
      refreshingChatsRef.current = false;
      setRefreshingChats(false);
    }
  }, [connection.session, state.account]);

  const chatPull = usePullToRefresh({
    container: chatListNode,
    refreshing: refreshingChats,
    disabled: section !== "chats" || !state.account,
    onRefresh: handleRefreshChats,
  });

  const sidebarItems = section === "chats" && !minimized ? buildChatSidebarItems(threads) : [];
  const firstPinned = sidebarItems.find((item) => item.kind === "thread" && item.thread.pinned === true);
  const firstPinnedId = firstPinned?.kind === "thread" ? firstPinned.thread.id : undefined;

  return (
    <aside className="sidebar">
      {section === "chats" && minimized ? (
        <MinimizedGroupsHeader count={foldedThreads.length} onBack={closeMinimized} />
      ) : (
        <div className="side-head">
          <div className="eyebrow">{account?.alias || "AgentWechat"}</div>
          <div className="title-row">
            <h1>{section === "chats" ? t("main.messages") : t("main.contacts")}</h1>
            <div className="title-row-actions">
              {section === "chats" && setRemindersOpen && onSelectReminder && (
                <RemindersHeaderButton
                  connection={connection}
                  accountId={state.account}
                  open={remindersOpen}
                  onOpenChange={setRemindersOpen}
                  resolveName={name}
                  onSelectReminder={onSelectReminder}
                />
              )}
              <Button
                icon="plus"
                label={section === "contacts" ? t("main.findPerson") : t("main.newConversation")}
                onClick={() => (section === "contacts" ? setOmniScope("otherPeople") : router.push({ name: "new-chat", ...here }))}
              />
            </div>
          </div>
          <button
            title={section === "contacts" ? t("main.searchContacts") : t("main.searchConversations")}
            className="search search-trigger"
            onFocus={() => setOmniScope(section === "contacts" ? "contacts" : "all")}
            onClick={() => setOmniScope(section === "contacts" ? "contacts" : "all")}
            aria-label={t("contactsUi.searchEverything")}
          >
            <Icon name="search" />
            <span>{t("contactsUi.searchEverything")}</span>
          </button>
          {section === "chats" && <ConversationFilterBar selected={categories} counts={unreadCounts} onChange={setCategories} />}
        </div>
      )}
      {shownNotice && !routeThread && (
        <div className="banner route-notice" role="status">
          {shownNotice}
          <button onClick={dismissNotice}>{t("main.dismiss")}</button>
        </div>
      )}
      {section === "contacts" && state.account ? (
        <ContactsSidebarList
          connection={connection}
          account={state.account}
          here={here}
          activeView={activeView}
          contacts={state.contacts}
          loading={state.loading}
          query={query}
          requestsCount={requests.count}
          labelsCount={labelsCount}
          select={select}
          setRequestSelection={setRequestSelection}
        />
      ) : (
        <div ref={setChatListNode} className="chat-list pull-to-refresh-container">
          <PullToRefreshIndicator
            pullDistance={chatPull.pullDistance}
            phase={chatPull.phase}
            refreshing={chatPull.refreshing}
            error={chatRefreshError}
            onRetry={() => void handleRefreshChats()}
            compact
          />
          {minimized
            ? foldedThreads.length > 0
              ? foldedThreads.map((thread) => (
                  <ConversationRow
                    key={thread.id}
                    connection={connection}
                    account={here.account}
                    thread={thread}
                    name={name(thread.id)}
                    selected={state.selected === thread.id}
                    select={() => selectMinimized(thread.id)}
                    liveCall={threadLiveCall(thread.id, callState)}
                  />
                ))
              : !state.loading && <MinimizedGroupsEmpty onBack={closeMinimized} />
            : sidebarItems.map((item, index) => {
                const prev = index > 0 ? sidebarItems[index - 1] : undefined;
                const prevPinned = prev?.kind === "thread" && prev.thread.pinned === true;
                if (item.kind === "minimized") {
                  return (
                    <MinimizedGroupsRow key="__minimized_groups__" entry={item} latestName={name(item.latest.id)} divider={prevPinned} onOpen={openMinimized} />
                  );
                }
                const thread = item.thread;
                return (
                  <ConversationRow
                    key={thread.id}
                    connection={connection}
                    account={state.account!}
                    thread={thread}
                    name={name(thread.id)}
                    selected={state.selected === thread.id}
                    select={() => select(thread.id)}
                    heading={thread.id === firstPinnedId}
                    divider={prevPinned && thread.pinned !== true}
                    liveCall={threadLiveCall(thread.id, callState)}
                  />
                );
              })}
          {!state.loading && !minimized && sidebarItems.length === 0 && (
            <p className="no-results">{query ? t("main.noMatches") : t("main.noConversationsYet")}</p>
          )}
        </div>
      )}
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
