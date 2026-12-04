import type { NativeThread } from "@agent-wechat/shared";
import type { RequestSelection, useContactRequests } from "./contact-requests.tsx";
import { ConversationRow } from "./conversation-row.tsx";
import { ConversationFilterBar } from "./conversation-filter-bar.tsx";
import type { ConversationCategory } from "./conversation-filters.ts";
import { t } from "./i18n.ts";
import type { LocalHubStatus } from "./desktop.ts";
import type { Connection } from "./connection.ts";
import type { Account, SessionState } from "./session.ts";
import { Button, Icon, Logo } from "./ui.tsx";
import { HubAvatar } from "./avatars.tsx";
import { router } from "./router.ts";
import type { Route } from "./routes.ts";
import type { CallControllerState } from "./calls/call-controller.ts";

/** The narrow navigation rail: chats, contacts, settings and the account button. */
export function ChatsRail({
  connection,
  state,
  account,
  here,
  section,
  listRoute,
  requests,
  accountMenu,
  setAccountMenu,
}: {
  connection: Connection;
  state: SessionState;
  account: Account | undefined;
  here: { server: string; account: string };
  section: "chats" | "contacts";
  listRoute: Route;
  requests: ReturnType<typeof useContactRequests>;
  accountMenu: boolean;
  setAccountMenu: (open: boolean) => void;
}) {
  return (
    <nav className="rail" aria-label={t("main.mainNavigation")}>
      <div className="brand" title="AgentWechat">
        <Logo />
      </div>
      <button
        className={`nav-btn ${section === "chats" ? "active" : ""}`}
        aria-label={t("main.chats")}
        onClick={() => router.push(listRoute)}
      >
        <Icon name="chat" />
      </button>
      <button
        className={`nav-btn ${section === "contacts" ? "active" : ""}`}
        aria-label={t("main.contacts")}
        onClick={() => router.push({ name: "contacts", ...here })}
      >
        <Icon name="people" />
        {requests.count>0 && <span className="contact-request-badge" aria-label={t("contactsUi.needsReview",{count:requests.count})}>{requests.count}</span>}
      </button>
      <div className="rail-spacer" />
      <button
        className="nav-btn"
        aria-label={t("main.settings")}
        onClick={() => router.push({ name: "settings", ...here })}
      >
        <Icon name="settings" />
      </button>
      <div className="rail-rule" />
      <button
        className="nav-btn account-btn"
        aria-label={t("main.switchAccount")}
        onClick={() => setAccountMenu(!accountMenu)}
      >
        <HubAvatar
          connection={connection}
          account={state.account!}
          username={account?.ownUsername}
          name={account?.alias || state.account || "?"}
        />
      </button>
    </nav>
  );
}

/** The list beside the rail: the conversations or contacts, search, filters and the hub status. */
export function ChatsSidebar({
  connection,
  state,
  account,
  simulator,
  here,
  section,
  categories,
  setCategories,
  unreadCounts,
  shownNotice,
  dismissNotice,
  routeThread,
  requests,
  threads,
  firstPinned,
  callState,
  name,
  select,
  query,
  setOmniScope,
  setRequestSelection,
  localHubBanner,
  localHubStatus,
  setFocusTroubleshoot,
}: {
  connection: Connection;
  state: SessionState;
  account: Account | undefined;
  simulator: boolean;
  here: { server: string; account: string };
  section: "chats" | "contacts";
  categories: ConversationCategory[];
  setCategories: (categories: ConversationCategory[]) => void;
  unreadCounts: Record<ConversationCategory | "total", number>;
  shownNotice: string;
  dismissNotice: () => void;
  routeThread: string | null;
  requests: ReturnType<typeof useContactRequests>;
  threads: NativeThread[];
  firstPinned: string | undefined;
  callState: CallControllerState | null;
  name: (id: string) => string;
  select: (id: string) => void;
  query: string;
  setOmniScope: (scope: string) => void;
  setRequestSelection: (selection: RequestSelection) => void;
  localHubBanner: string | null;
  localHubStatus: LocalHubStatus | null;
  setFocusTroubleshoot: (focus: boolean) => void;
}) {
  return (
    <aside className="sidebar">
      <div className="side-head">
        <div className="eyebrow">{account?.alias || "AgentWechat"}</div>
        <div className="title-row">
          <h1>
            {section === "chats"
              ? t("main.messages")
              : t("main.contacts")}
          </h1>
          <Button
            icon="plus"
            label={section === "contacts" ? t("main.findPerson") : t("main.newConversation")}
            onClick={() => section === "contacts" ? setOmniScope("otherPeople") : router.push({ name: "new-chat", ...here })}
          />
        </div>
        <button
          title={
            section === "contacts"
              ? t("main.searchContacts")
              : t("main.searchConversations")
          }
          className="search search-trigger"
          onFocus={() => setOmniScope(section === "contacts" ? "contacts" : "all")}
          onClick={() => setOmniScope(section === "contacts" ? "contacts" : "all")}
          aria-label={t("contactsUi.searchEverything")}
        >
          <Icon name="search" />
          <span>{t("contactsUi.searchEverything")}</span>
        </button>
        {section === "chats" && (
          <ConversationFilterBar
            selected={categories}
            counts={unreadCounts}
            onChange={setCategories}
          />
        )}
      </div>
      {shownNotice && !routeThread && (
        <div className="banner route-notice" role="status">
          {shownNotice}
          <button onClick={dismissNotice}>{t("main.dismiss")}</button>
        </div>
      )}
      {section==="contacts" && <button className="friend-request-link" onClick={()=>router.push({name:"friend-requests",...here})}><span>{t("contactsUi.requests")}</span>{requests.count>0&&<span className="contact-request-badge">{requests.count}</span>}</button>}
      <div className="chat-list">
        {section === "chats"
          ? threads.map((t, index) => {
              const liveCall =
                callState?.currentCall?.ownedByThisClient &&
                (callState.currentCall.groupId === t.id ||
                  callState.activePeerId === t.id)
                  ? "active"
                  : callState?.conferenceInvitations.some(
                        (inv) => inv.groupId === t.id,
                      )
                    ? "invitation"
                    : undefined;
              return (
                <ConversationRow
                  key={t.id}
                  connection={connection}
                  account={state.account!}
                  thread={t}
                  name={name(t.id)}
                  selected={state.selected === t.id}
                  select={() => select(t.id)}
                  heading={t.id === firstPinned}
                  divider={index > 0 && threads[index - 1].pinned === true && t.pinned !== true}
                  liveCall={liveCall}
                />
              );
            })
          : state.contacts
              .filter((c) =>
                c.relation === "friend" && (c.displayName || c.id)
                  .toLowerCase()
                  .includes(query.toLowerCase()),
              )
              .map((c) => (
                <div key={c.id} className="contact-list-row">
                  <button className="chat-row contact-list-main" onClick={() => select(c.id)}>
                    <HubAvatar connection={connection} account={state.account!} username={c.id} name={c.displayName || c.id} />
                    <div className="chat-copy"><strong>{c.displayName || c.id}</strong><p className="preview">{c.username}</p></div>
                  </button>
                  <button className="contact-list-details icon-btn"
                    aria-label={t("contactsUi.detailsFor", { name: c.displayName || c.id })}
                    onClick={() => setRequestSelection({ contact: { id: c.id, displayName: c.displayName || c.id } })}>
                    <Icon name="panel" />
                  </button>
                </div>
              ))}
        {!state.loading &&
          (section === "chats" ? threads.length : state.contacts.length) ===
            0 && (
            <p className="no-results">
              {query
                ? t("main.noMatches")
                : t("main.noConversationsYet")}
            </p>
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
            {state.connected
              ? t("main.agentWechatHubConnected")
              : state.reconnecting
              ? t("main.reconnectingLiveUpdates")
              : t("main.connectingAgentWechatHub")}
          </span>
        )}
        {simulator && (
          <span className="sim-label">{t("main.simulator")}</span>
        )}
      </div>
    </aside>
  );
}
