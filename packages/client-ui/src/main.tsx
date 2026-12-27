import { contactSelectionKey, useContactRequests, type ContactCardTarget, type RequestSelection } from "./contact-requests.tsx";
import { ContactDetailDialog } from "./contact-detail-dialog.tsx";
import { useContactLabels } from "./contact-labels-queries.ts";
import { OmniSearchHost, nextOmniContactSendEvent, type OmniContactSendEvent } from "./omni-search.tsx";
import type { OmniScope } from "./omni-search/omni-search-types.ts";
import "./contact-requests.css";
import "./contact-details.css";
import "./contact-labels.css";
import { ChatsRail, ChatsSidebar } from "./chat-sidebar.tsx";
import { conversationCategory, conversationUnreadCounts, savedConversationCategories } from "./conversation-filters.ts";
import { useConversationVisible, useSeenConversation } from "./conversation-visibility.ts";
import { minimizedThreads } from "./minimized-groups.ts";
import { useMinimizedSidebar } from "./use-minimized-sidebar.ts";
import { useTypingIndicator } from "./use-typing-indicator.ts";
import { useThreadPinPreview } from "./thread-pinning.tsx";
import { t, useLanguage } from "./i18n.ts";
import { DesktopUpdates } from "./desktop-updates.tsx";
import { SupportPrompt, useSupportIssueUrl, useSupportPrompt } from "./support-prompt.tsx";
import { desktop, desktopConnect, desktopHubStatus, desktopInvoke, installDesktopLinks, type DesktopSession, type LocalHubStatus } from "./desktop.ts";
import { useDesktopActions, type DesktopNotificationState } from "./desktop-actions.ts";
import { DesktopWelcome } from "./desktop-ui.tsx";
import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore, type CSSProperties } from "react";
import { NativeApiError, type QuoteSendReference } from "@agent-wechat/shared";
import { bootstrap, type Connection } from "./connection.ts";
import { readableError, type Account } from "./session.ts";
import { ErrorNotice, Icon, Welcome } from "./ui.tsx";
import { useContactCardDrafts, useStickerDrafts } from "./composer-drafts.ts";
import { canQuoteMediaCapability, canQuotePartialTextCapability, canQuoteTextCapability } from "./composer-reply.ts";
import { useComposerSend } from "./composer-send.ts";
import { ShareContactCardDialog } from "./contact-cards.tsx";
import type { ShareCardAttempt, ShareCardTarget } from "./contact-card-helpers.ts";
import { conversationName, orderThreads, threadBadgeCount } from "./thread-preview.ts";
import { AccountChooser, type ChooserSettingsTarget } from "./account-chooser.tsx";
import { SettingsDialog, type SettingsSection } from "./settings-dialog.tsx";
import { AccountMenu } from "./account-menu.tsx";
import { NewChat } from "./new-chat.tsx";
import { router, useHash, useRoute } from "./router.ts";
import { formatRoute, isChatsRoute, isViewRoute, parseRoute, type ChatsRoute, type Route, type ViewRoute } from "./routes.ts";
import { conversationAvailable } from "./route-targets.ts";
import { canReply } from "./reply.ts";
import { buildQuoteSendReference, resolveRestoredPartialSelection, type ReplyDraft } from "./selection-quote.ts";
import { DownloadMessagesDialog } from "./download-messages.tsx";
import { ForwardMessagesDialog } from "./forward-messages.tsx";
import { BatchRecallDialog } from "./batch-recall.tsx";
import { ReminderProvider, SetReminderDialog, useReminderWorkflow } from "./message-reminders.tsx";
import { useMessageSelection } from "./message-selection.ts";
import { FavoritesSidebar } from "./favorites/favorites-sidebar.tsx";
import { parseFavoriteRouteId } from "./favorites/favorites-helpers.ts";
import { useFavorites } from "./favorites/use-favorites.ts";
import { OfficialAccountsSidebar } from "./official-accounts/official-accounts-sidebar.tsx";
import { useOfficialAccounts } from "./official-accounts/use-official-accounts.ts";
import { MomentComposerProvider } from "./moments/moment-composer-context.tsx";
import { useMomentFeedStatus } from "./moments/use-moment-feed-status.ts";
import { useMomentNotices } from "./moments/use-moment-notices.ts";
import { ShellWorkspace } from "./shell-workspace.tsx";
import "./style.css";
import "./primitives/spinner.css";
import "./onboarding.css";
import "./client.css";
import "./message-reading.css";
import "./message-reminders.css";
import "./batch-recall.css";
import "./chat-font-size.css";
import "./thread-folding.css";
import "./calls/calls.css";
import "./chat-font-size.ts";
import { CallStage } from "./calls/call-stage.tsx";
import { CallWorkspaceChrome } from "./calls/call-workspace.tsx";
import { clampSplitChatWidth, readSavedSplitWidth } from "./calls/call-layout.ts";
import { CallSplitResizer } from "./calls/call-split-resizer.tsx";
import type { CallControllerState } from "./calls/call-controller.ts";
const NOOP_SUBSCRIBE = () => () => {};
const NULL_CALL_SNAPSHOT = (): CallControllerState | null => null;
import { canMentionAll, validMentionTokens, type MentionToken } from "./mentions.ts";
import { ConnectionForm, Login } from "./login.tsx";
const EMPTY_MENTIONS: MentionToken[] = [];

function useTheme() {
  const [theme, setTheme] = useState(() => {
    try {
      return localStorage.getItem("agentwechat-theme") ?? "system";
    } catch {
      return "system";
    }
  });
  useEffect(() => {
    const media = matchMedia("(prefers-color-scheme: dark)");
    const apply = () => {
      const dark = theme === "dark" || (theme === "system" && media.matches);
      document.body.classList.toggle("dark", dark);
      document.documentElement.dataset.theme = dark ? "dark" : "light";
      document.documentElement.style.colorScheme = dark ? "dark" : "light";
    };
    apply();
    media.addEventListener("change", apply);
    try {
      localStorage.setItem("agentwechat-theme", theme);
    } catch {
      /* Optional preferences. */
    }
    return () => media.removeEventListener("change", apply);
  }, [theme]);
  return [theme, setTheme] as const;
}
/** Where a hub opens when the address names nothing usable: the account in use last, else the account list. */
function homeRoute(connection: Connection, accounts: Account[]): Exclude<Route, { name: "servers" }> {
  const server = connection.serverId;
  const last = connection.cache.lastAccount();
  const returning = accounts.find((account) => account.id === last && account.authenticated === true);
  if (!returning) return { name: "accounts", server };
  const section = connection.cache.view(returning.id).section;
  const name =
    section === "me"
      ? "me"
      : section === "contacts"
        ? "contacts"
        : section === "favorites"
          ? "favorites"
          : section === "official-accounts"
            ? "official-accounts"
            : section === "moments"
              ? "moments"
              : "chats";
  return { name, server, account: returning.id };
}
function App() {
  useEffect(() => (desktop ? installDesktopLinks() : undefined), []);
  const [connection, setConnection] = useState<Connection | null>(null);
  const [starting, setStarting] = useState(true);
  // Choosing a hub is a view of the address, so Back returns from it.
  const changingHub = useRoute()?.name === "servers";
  const [error, setError] = useState("");
  const [welcomeSettings, setWelcomeSettings] = useState(false);
  const [theme, setTheme] = useTheme();
  useEffect(() => {
    let cancelled = false;
    void (desktop ? desktopInvoke<DesktopSession | null>("desktop_bootstrap").then((session) => (session ? desktopConnect(session) : null)) : bootstrap())
      .then((value) => {
        if (cancelled) {
          value?.close();
          return;
        }
        setConnection(value);
        // A reload keeps the address. Once a hub is open again, neither the hub picker nor
        // a page of the hub this window left is a place to resume: go to this hub's home.
        const current = value ? parseRoute(router.hash()) : null;
        if (value && current && (current.name === "servers" || ("server" in current && current.server !== value.serverId)))
          router.replace(homeRoute(value, value.session.snapshot().accounts));
      })
      .catch((e) => {
        if (!cancelled) setError(desktop && typeof e === "string" ? e : readableError(e));
      })
      .finally(() => {
        if (!cancelled) setStarting(false);
      });
    return () => {
      cancelled = true;
    };
  }, []);
  useEffect(
    () => () => {
      connection?.close();
    },
    [connection],
  );
  useEffect(() => {
    document.body.classList.toggle("onboarding-active", !connection || changingHub);
  }, [connection, changingHub]);
  const [connectionEpoch, setConnectionEpoch] = useState(0);
  function connected(value: Connection) {
    setConnection(value);
    setConnectionEpoch((epoch) => epoch + 1);
    const current = parseRoute(router.hash());
    // Switching hubs on purpose leaves the old hub's address; a link for another hub keeps it.
    if (current?.name === "servers" || (connection && current && "server" in current && current.server !== value.serverId))
      router.replace(homeRoute(value, value.session.snapshot().accounts));
  }
  if (starting)
    return (
      <Welcome simulator={false}>
        <h1>{t("main.openingAgentwechat")}</h1>
      </Welcome>
    );
  if (!connection || changingHub)
    return desktop ? (
      <DesktopWelcome
        error={error}
        initialMode={welcomeSettings ? "settings" : "choose"}
        onConnect={(value) => {
          setWelcomeSettings(false);
          connected(value);
        }}
      />
    ) : (
      <ConnectionForm
        error={error}
        onConnect={connected}
        initialEndpoint={connection?.endpoint}
        onBack={connection ? () => router.back(homeRoute(connection, connection.session.snapshot().accounts)) : undefined}
      />
    );
  return (
    <Client
      key={`${connection.endpoint}#${connectionEpoch}`}
      connection={connection}
      theme={theme}
      setTheme={setTheme}
      onConnect={connected}
      disconnect={(openSettings = false) => {
        setWelcomeSettings(openSettings);
        router.push({ name: "servers" });
        if (desktop) setConnection(null);
      }}
    />
  );
}
function Client({
  connection,
  theme,
  setTheme,
  disconnect,
  onConnect,
}: {
  connection: Connection;
  theme: string;
  setTheme: (t: string) => void;
  disconnect: (openSettings?: boolean) => void;
  onConnect: (connection: Connection) => void;
}) {
  const { session, simulator, serverId } = connection;
  const [localHubStatus, setLocalHubStatus] = useState<LocalHubStatus | null>(null);
  useEffect(() => {
    if (!desktop) return;
    return desktopHubStatus(setLocalHubStatus);
  }, [connection]);
  const isLocalActive = desktop && connection.desktopId === "local";
  const localHubBanner = !isLocalActive
    ? null
    : localHubStatus?.state === "crashed"
      ? t("main.localHubCrashedBanner")
      : localHubStatus?.state === "failed"
        ? t("main.localHubFailedBanner")
        : localHubStatus?.state === "stopped"
          ? t("main.localHubStoppedBanner")
          : localHubStatus?.state === "official_conflict"
            ? t("main.localHubOfficialBanner")
            : localHubStatus?.state === "starting"
              ? t("main.localHubStartingBanner")
              : null;
  const state = useSyncExternalStore(session.subscribe, session.snapshot);
  // The address says what the user wants to see; account state decides what can
  // be shown. A link for another hub, or no usable link, opens this hub's home.
  const requested = useRoute();
  const address = useHash();
  const own = requested && requested.name !== "servers" && requested.server === serverId ? requested : null;
  const intent = own ?? homeRoute(connection, state.accounts);
  const hash = formatRoute(intent);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState<{ text: string; hash: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const [signingIn, setSigningIn] = useState<string | null>(null);
  const [signingOutAccount, setSigningOutAccount] = useState<string | null>(null);
  const adding = useRef(false);
  const [chooserSettings, setChooserSettings] = useState<ChooserSettingsTarget | null>(null);
  const supportIssueUrl = useSupportIssueUrl(connection.hubVersion);
  const known = useRef(new Set<string>());
  for (const item of state.accounts) known.current.add(item.id);
  const accountsRoute: Route = { name: "accounts", server: serverId };
  // Leaves an address that can't be shown for one that can, and says why.
  function fallBack(text: string | null, to: Route = accountsRoute) {
    if (text) setNotice({ text, hash: formatRoute(to) });
    router.replace(to);
  }
  const account = intent.name !== "accounts" ? state.accounts.find((item) => item.id === intent.account) : undefined;
  const screen: "accounts" | "login" | "chats" | "opening" =
    intent.name === "accounts"
      ? "accounts"
      : !account
        ? "opening"
        : !account.authenticated && signingOutAccount === account.id
          ? "accounts"
          : !account.authenticated || signingIn === account.id
            ? "login"
            : "chats";
  useEffect(() => {
    if (!signingOutAccount || !account || account.id !== signingOutAccount || account.authenticated) return;
    setSigningOutAccount(null);
    setChooserSettings({ section: "accounts", accountId: account.id });
    router.replace({ name: "accounts", server: serverId });
  }, [signingOutAccount, account, serverId]);
  useEffect(() => {
    if (own) return;
    const home = homeRoute(connection, state.accounts);
    fallBack(requested && requested.name !== "servers" ? t("main.linkForDifferentHub") : null, home);
  }, [own, address]);
  const desktopNotification = useDesktopActions(connection, intent);
  // The list can be older than the link: check the hub before calling an account unknown.
  const unknownAccount = intent.name !== "accounts" && !account ? intent.account : null;
  useEffect(() => {
    if (!unknownAccount) return;
    let cancelled = false;
    void session
      .accounts()
      .then((items) => {
        if (cancelled || items.some((item) => item.id === unknownAccount)) return;
        // An account removed while open is not news.
        fallBack(known.current.has(unknownAccount) ? null : t("main.accountNotOnHub"));
      })
      .catch((e) => {
        if (cancelled) return;
        setError(readableError(e));
        fallBack(null);
      });
    return () => {
      cancelled = true;
    };
  }, [unknownAccount]);
  // Keep showing sign-in for an account until it finishes, even once the hub says it is signed in.
  useEffect(() => {
    setSigningIn(screen === "login" && account ? account.id : null);
  }, [screen, account?.id]);
  // The sign-in address of an account that is signed in leads to its chats.
  useEffect(() => {
    if (intent.name === "login" && screen === "chats") router.replace({ name: "chats", server: serverId, account: intent.account });
  }, [hash, screen]);
  const wanted = screen === "chats" && account ? account.id : null;
  const activation = useRef<{ connection: Connection; account: string } | null>(null);
  useEffect(() => {
    if (!wanted) {
      activation.current = null;
      return;
    }
    if (state.account === wanted) {
      if (connection.cache.lastAccount() !== wanted) connection.cache.rememberAccount(wanted);
      return;
    }
    if (activation.current?.connection === connection && activation.current.account === wanted) return;
    activation.current = { connection, account: wanted };
    void session.activate(wanted, "thread" in intent ? intent.thread : undefined).catch((e) => {
      setError(readableError(e));
      fallBack(null);
    });
  }, [connection, wanted, state.account]);
  const showing = screen === "chats" && !!state.account;
  useEffect(() => {
    document.body.classList.toggle("onboarding-active", !showing);
  }, [showing]);
  useEffect(() => {
    if (screen !== "accounts") setChooserSettings(null);
  }, [screen]);
  function open(item: Account) {
    setChooserSettings(null);
    setError("");
    router.push({ name: item.authenticated ? "chats" : "login", server: serverId, account: item.id });
  }
  async function add() {
    if (adding.current) return;
    adding.current = true;
    setBusy(true);
    setError("");
    try {
      const id = simulator ? `account-${crypto.randomUUID().slice(0, 8)}` : undefined;
      let number = 1;
      while (state.accounts.some((item) => item.alias === `account-${number}` || item.id === `account-${number}`)) number++;
      const result = await session.client.createAccount({
        id,
        alias: `account-${number}`,
      });
      await session.accounts();
      known.current.add((result as Account).id);
      router.push({ name: "login", server: serverId, account: (result as Account).id });
    } catch (e) {
      setError(readableError(e));
      router.push(accountsRoute);
    } finally {
      adding.current = false;
      setBusy(false);
    }
  }
  function switchAccount(replace = false) {
    connection.cache.rememberAccount(null);
    if (replace) router.replace(accountsRoute);
    else router.push(accountsRoute);
    void session.accounts();
  }
  if (screen === "opening" || (screen === "chats" && !state.account))
    return (
      <Welcome simulator={simulator}>
        <h1>{t("main.openingAgentwechat")}</h1>
      </Welcome>
    );
  if (screen === "login" && account)
    return (
      <Welcome simulator={simulator}>
        {state.signInRequired === account.id && <ErrorNotice>{t("main.wechatSignedOutSignAgain")}</ErrorNotice>}
        <Login
          key={account.id}
          connection={connection}
          account={account.id}
          // Only the sign-in page itself starts a sign-in: the person opened it
          // from the account list or by adding the account. A sign-out while
          // viewing chats keeps the chats address and waits for a choice.
          start={intent.name === "login"}
          cancel={() => {
            setSigningIn(null);
            router.up(accountsRoute);
            void session.accounts();
          }}
          signedIn={async () => {
            const accounts = await session.accounts();
            if (!accounts.some((item) => item.id === account.id && item.authenticated === true)) throw new NativeApiError(409, "auth_required");
            setSigningIn(null);
          }}
        />
      </Welcome>
    );
  if (screen === "accounts") {
    const shown = notice?.hash === hash ? notice.text : "";
    return (
      <Welcome
        simulator={simulator}
        topActions={
          <button type="button" className="onboarding-settings-btn" aria-label={t("main.settings")} onClick={() => setChooserSettings({ section: "general" })}>
            <Icon name="settings" />
            <span>{t("settings.openSettings")}</span>
          </button>
        }
      >
        <AccountChooser
          connection={connection}
          state={state}
          simulator={simulator}
          busy={busy}
          error={error}
          shown={shown}
          localHubBanner={localHubBanner}
          open={open}
          add={add}
          disconnect={disconnect}
          openSettings={setChooserSettings}
        />
        {chooserSettings && (
          <SettingsDialog
            connection={connection}
            session={session}
            state={state}
            account={undefined}
            simulator={simulator}
            theme={theme}
            setTheme={setTheme}
            onClose={() => setChooserSettings(null)}
            onOpenAccount={open}
            onAddAccount={() => {
              setChooserSettings(null);
              void add();
            }}
            addingAccount={busy}
            onConnect={(next) => {
              setChooserSettings(null);
              onConnect(next);
            }}
            disconnect={(openSettings = false) => {
              setChooserSettings(null);
              disconnect(openSettings);
            }}
            isLocalActive={isLocalActive}
            localHubStatus={localHubStatus}
            focusTroubleshoot={chooserSettings.focusTroubleshoot}
            initialSection={chooserSettings.section}
            initialAccountId={chooserSettings.accountId}
            supportIssueUrl={supportIssueUrl}
          />
        )}
      </Welcome>
    );
  }
  return (
    <Chats
      key={state.account}
      connection={connection}
      route={isChatsRoute(intent) ? intent : { name: "chats", server: serverId, account: account!.id }}
      notice={notice?.hash === hash ? notice.text : ""}
      dismissNotice={() => setNotice(null)}
      fallBack={fallBack}
      theme={theme}
      setTheme={setTheme}
      switchAccount={switchAccount}
      openAccount={open}
      onActiveAccountLeft={(leftAccount, reason) => {
        setSigningOutAccount(null);
        if (reason === "signedOut") {
          setChooserSettings({ section: "accounts", accountId: leftAccount.id });
        } else {
          setChooserSettings(null);
        }
        switchAccount(true);
      }}
      onActiveAccountSignOutPending={(targetAccount, pending) => {
        setSigningOutAccount(pending ? targetAccount.id : null);
      }}
      addAccount={() => void add()}
      addingAccount={busy}
      onConnect={onConnect}
      disconnect={disconnect}
      isLocalActive={isLocalActive}
      localHubStatus={localHubStatus}
      localHubBanner={localHubBanner}
      supportIssueUrl={supportIssueUrl}
      desktopNotification={desktopNotification}
    />
  );
}
function Chats({
  connection,
  route,
  notice: shownNotice,
  dismissNotice,
  fallBack,
  theme,
  setTheme,
  switchAccount,
  openAccount,
  onActiveAccountLeft,
  onActiveAccountSignOutPending,
  addAccount,
  addingAccount,
  onConnect,
  disconnect,
  isLocalActive,
  localHubStatus,
  localHubBanner,
  supportIssueUrl,
  desktopNotification,
}: {
  connection: Connection;
  route: ChatsRoute;
  /** Why the address was changed, shown while it is still the address. */
  notice: string;
  dismissNotice: () => void;
  fallBack: (text: string | null, to: Route) => void;
  theme: string;
  setTheme: (t: string) => void;
  switchAccount: (replace?: boolean) => void;
  openAccount: (account: Account) => void;
  onActiveAccountLeft: (account: Account, reason: "signedOut" | "removed") => void;
  onActiveAccountSignOutPending: (account: Account, pending: boolean) => void;
  addAccount: () => void;
  addingAccount: boolean;
  onConnect: (connection: Connection) => void;
  disconnect: (openSettings?: boolean) => void;
  isLocalActive: boolean;
  localHubStatus: LocalHubStatus | null;
  localHubBanner: string | null;
  supportIssueUrl: string;
  desktopNotification: DesktopNotificationState;
}) {
  const { session, simulator } = connection,
    state = useSyncExternalStore(session.subscribe, session.snapshot);
  const [focusTroubleshoot, setFocusTroubleshoot] = useState(false);
  const [settingsInitialSection, setSettingsInitialSection] = useState<SettingsSection | undefined>(undefined);
  const [query] = useState("");
  const [omniScope, setOmniScope] = useState<OmniScope | null>(null);
  const [requestSelection, setRequestSelection] = useState<RequestSelection | null>(null);
  const [contactSendEvent, setContactSendEvent] = useState<OmniContactSendEvent | undefined>(undefined);
  const requests = useContactRequests(connection, state.account!);
  const callController = state.account ? connection.calls(state.account) : null;
  const callState = useSyncExternalStore(
    callController ? callController.subscribe : NOOP_SUBSCRIBE,
    callController ? callController.snapshot : NULL_CALL_SNAPSHOT,
  );
  const [groupCallPicker, setGroupCallPicker] = useState<{
    groupId: string;
    groupName: string;
    callType: "voice" | "video";
  } | null>(null);
  const [callInviteOpen, setCallInviteOpen] = useState(false);
  const [callSplitChat, setCallSplitChat] = useState(false);
  const [callSplitWidth, setCallSplitWidth] = useState(() => readSavedSplitWidth());
  const [resizingCallSplit, setResizingCallSplit] = useState(false);
  const callSplitDragRef = useRef<{
    id: number;
    startX: number;
    startWidth: number;
    latestWidth: number;
  } | null>(null);
  const closeCallSplitChat = useCallback(() => setCallSplitChat(false), []);
  const closeCallInvite = useCallback(() => setCallInviteOpen(false), []);
  useEffect(() => {
    callController?.start();
    return () => {
      callController?.pause();
    };
  }, [callController]);
  useEffect(() => {
    const handler = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        setOmniScope("all");
      }
    };
    window.addEventListener("keydown", handler);
    return () => window.removeEventListener("keydown", handler);
  }, []);
  useEffect(() => {
    setOmniScope(null);
    setRequestSelection(null);
    setContactSendEvent(undefined);
    setGroupCallPicker(null);
    setCallInviteOpen(false);
    setCallSplitChat(false);
  }, [state.account, connection]);
  const ownedCall = callState?.currentCall?.ownedByThisClient ? callState.currentCall : null;
  const callStageOpen = !!ownedCall && (callState?.presentationMode === "theater" || callState?.presentationMode === "fullscreen");
  const callTargetThreadId = ownedCall?.groupId ?? callState?.activePeerId ?? null;
  useEffect(() => {
    if (!callStageOpen) setCallSplitChat(false);
  }, [callStageOpen, ownedCall?.callId]);
  useEffect(() => {
    if (!callSplitChat) return;
    const onResize = () => {
      setCallSplitWidth((prev) => clampSplitChatWidth(prev, window.innerWidth));
    };
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, [callSplitChat]);
  const [categories, setCategories] = useState(() => savedConversationCategories(state.account ? connection.cache.view(state.account) : {}));
  const [accountMenu, setAccountMenu] = useState(false);
  // What is on screen follows the address. A dialog (settings, new chat) shows
  // over the view that was open before it.
  const here = { server: connection.serverId, account: state.account! };
  const listRoute: Route = { name: "chats", ...here };
  const chatRoute = (thread: string): Route => ({ name: "chat", ...here, thread });
  const lastView = useRef<ViewRoute>({ name: "chats", ...here });
  if (isViewRoute(route)) lastView.current = route;
  const view = isViewRoute(route) ? route : lastView.current;
  const section: "chats" | "contacts" | "favorites" | "official-accounts" | "moments" | "me" =
    view.name === "me"
      ? "me"
      : view.name === "moments" || view.name === "moment-album" || view.name === "moment-notices" || view.name === "moment-detail"
        ? "moments"
        : view.name === "contacts" || view.name === "friend-requests" || view.name === "contact-labels"
          ? "contacts"
          : view.name === "favorites" || view.name === "favorite" || view.name === "favorite-new"
            ? "favorites"
            : view.name === "official-accounts" || view.name === "official-account"
              ? "official-accounts"
              : "chats";
  const callSplitActive =
    callStageOpen &&
    callSplitChat &&
    view.name !== "friend-requests" &&
    view.name !== "contact-labels" &&
    section !== "favorites" &&
    section !== "official-accounts" &&
    section !== "moments" &&
    section !== "me";
  const contactLabels = useContactLabels(connection, state.account, section === "contacts");
  const minimized = useMinimizedSidebar({ view, section: section === "contacts" ? "contacts" : "chats", account: state.account, connection, here, listRoute });
  const selectedFavoriteId = view.name === "favorite" ? parseFavoriteRouteId(view.favorite) : null;
  const favorites = useFavorites({
    connection,
    account: state.account,
    active: section === "favorites",
    selectedId: selectedFavoriteId,
  });
  const selectedOfficialAccountId = view.name === "official-account" ? view.officialAccount : null;
  const [mobileOfficialFeedOpen, setMobileOfficialFeedOpen] = useState(false);
  useEffect(() => {
    if (section !== "official-accounts" || view.name === "official-account") {
      setMobileOfficialFeedOpen(false);
    }
  }, [section, view.name]);
  const activeAccount = state.accounts.find((a) => a.id === state.account);
  const hubConnected = activeAccount?.authenticated !== false && state.connected && !state.reconnecting && !state.signInRequired;
  const officialAccounts = useOfficialAccounts({
    connection,
    account: state.account,
    active: section === "official-accounts",
    selectedId: selectedOfficialAccountId,
    connected: hubConnected,
  });
  const momentNotices = useMomentNotices(connection, state.account);
  const momentFeedStatus = useMomentFeedStatus(connection, state.account);
  const [momentsFeedReloadToken, setMomentsFeedReloadToken] = useState(0);
  const openMoments = () => {
    if (view.name === "moments") {
      setMomentsFeedReloadToken((count) => count + 1);
    }
    if (route.name !== "moments") {
      router.push({ name: "moments", ...here });
    }
  };
  const routeThread = "thread" in view ? view.thread : null;
  const mobile =
    routeThread !== null ||
    view.name === "friend-requests" ||
    view.name === "contact-labels" ||
    view.name === "favorite" ||
    view.name === "favorite-new" ||
    view.name === "official-account" ||
    (view.name === "official-accounts" && mobileOfficialFeedOpen) ||
    section === "moments" ||
    section === "me";
  const conversationVisible = useConversationVisible({
    inChatsSection: section === "chats",
    mobileConversationOpen: mobile,
    callStageOpen,
    callSplitActive,
  });
  const canPeekChat = conversationVisible && Boolean(state.selected) && state.messages.length > 0;
  const details = view.name === "info";
  const settings = route.name === "settings";
  useEffect(() => {
    if (!settings) {
      setFocusTroubleshoot(false);
      setSettingsInitialSection(undefined);
    }
  }, [settings]);
  const newChat = route.name === "new-chat";
  const synced = route.account === state.account;
  // Until the chat or account the address names opens, the previous chat is still selected, but the user is leaving it.
  const addressMatches = synced && (routeThread === null || routeThread === state.selected);
  const conversationOnScreen = conversationVisible && addressMatches && !settings && !newChat && !accountMenu;
  useSeenConversation(session, conversationOnScreen);
  // Back, Forward and links change the conversation; clicking one opens it
  // directly. Wait for the account to finish opening so a link does not race
  // the conversation it picks itself.
  useEffect(() => {
    if (!routeThread || !synced || state.selected === routeThread || state.loading || state.opening) return;
    const account = state.account!;
    let cancelled = false;
    void conversationAvailable(session.client, account, routeThread, state.threads).then((available) => {
      if (cancelled) return;
      if (available) void session.select(routeThread);
      else fallBack(t("main.chatNotAvailable"), listRoute);
    });
    return () => {
      cancelled = true;
    };
  }, [routeThread, synced, state.account, state.selected, state.loading, state.opening]);
  useEffect(() => {
    if (!desktop || !connection.desktopId) return;
    void desktopInvoke("notifications_context", {
      focus: {
        connectionId: connection.desktopId,
        accountId: state.account,
        threadId: conversationOnScreen ? state.selected : null,
      },
    });
    return () => {
      void desktopInvoke("notifications_context", { focus: null });
    };
  }, [connection, state.account, state.selected, conversationOnScreen]);
  useEffect(() => {
    if (state.account) connection.cache.saveView(state.account, { section, categories });
  }, [connection, state.account, section, categories]);
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const draftsNow = useRef(drafts);
  draftsNow.current = drafts;
  const [mentionDrafts, setMentionDrafts] = useState<Record<string, MentionToken[]>>({});
  const [mentionProblems, setMentionProblems] = useState<Record<string, boolean>>({});
  const [mentionOpen, setMentionOpen] = useState(0);
  const [replyDrafts, setReplyDrafts] = useState<Record<string, ReplyDraft>>({});
  const [draftReady, setDraftReady] = useState("");
  const [quoteRestoring, setQuoteRestoring] = useState(false);
  const pendingQuote = useRef<QuoteSendReference | undefined>(undefined);

  const messageInput = useRef<HTMLTextAreaElement>(null);
  const composerInput = useRef<HTMLDivElement>(null);
  const mentionInput = useRef<HTMLDivElement>(null);
  function focusMessage() {
    (mentionInput.current ?? messageInput.current)?.focus({ preventScroll: true });
  }
  const composing = useRef(false);
  const [simBody, setSimBody] = useState("Hello from the simulated phone."),
    [simStatus, setSimStatus] = useState("");
  const [find, setFind] = useState(false),
    [inChat, setInChat] = useState("");
  useEffect(() => {
    setInChat("");
    setFind(false);
  }, [state.account, state.selected]);
  const account = state.accounts.find((a) => a.id === state.account);
  const name = (id: string) => {
    const thread = state.threads.find((item) => item.id === id);
    return conversationName(id, state.contacts.find((item) => item.id === id)?.displayName || thread?.displayName, thread?.avatarMembers, account?.ownUsername);
  };
  const selectedName = state.selected ? name(state.selected) : "";
  const draftKey = `${state.account}:${state.selected}`,
    draft = drafts[draftKey] ?? "";
  const draftKeyNow = useRef(draftKey);
  draftKeyNow.current = draftKey;
  useSyncExternalStore(connection.attachmentDrafts.subscribe, connection.attachmentDrafts.snapshot);
  const attachments = connection.attachmentDrafts.get(state.account ?? "", state.selected ?? "");
  const { stickerDrafts, stickerDraftsNow, putSticker, sendStagedSticker } = useStickerDrafts(session);
  const stickerDraft = stickerDrafts[draftKey];
  const { contactCardDrafts, contactCardDraftsNow, putContactCard, sendStagedContactCard } = useContactCardDrafts(session, state.account, connection);
  const contactCardDraft = contactCardDrafts[draftKey];
  const [shareCardTarget, setShareCardTarget] = useState<ShareCardTarget | null>(null);
  const shareCardAttempts = useRef(new Map<string, ShareCardAttempt>());
  useEffect(() => {
    setShareCardTarget(null);
    shareCardAttempts.current.clear();
  }, [state.account, connection]);
  const [attachmentSendError, setAttachmentSendError] = useState<{ target: string; message: string } | null>(null);
  const draftMentions = mentionDrafts[draftKey] ?? EMPTY_MENTIONS;
  const allowAllMention = canMentionAll(state.selectedGroup, state.selected);
  const allMentionBlocked = draftMentions.some((token) => token.userId === null) && !allowAllMention;
  const inlineCapable = state.capabilities.inlineTextMentions === true && !!state.selected?.endsWith("@chatroom");
  const inlineEditor = inlineCapable || draftMentions.length > 0;
  const typingIndicator = useTypingIndicator({
    client: session.client,
    account: state.account,
    threadId: state.selected,
    ownUsername: account?.ownUsername,
    enabled:
      account?.authenticated !== false &&
      state.selectedGroup?.isInGroup !== false &&
      state.connected &&
      !state.reconnecting &&
      state.capabilities.typingIndicator === true,
  });
  function changeDraft(text: string, tokens: MentionToken[] = []) {
    draftsNow.current = { ...draftsNow.current, [draftKey]: text };
    setDrafts((values) => ({ ...values, [draftKey]: text }));
    setMentionDrafts((values) => ({ ...values, [draftKey]: tokens }));
    typingIndicator.onDraftInput(text);
  }
  useEffect(() => {
    if (!state.account || !state.selected) return;
    const account = state.account,
      thread = state.selected;
    const saved = connection.cache.readState<{
      text: string;
      quote?: QuoteSendReference;
      mentionTokens?: MentionToken[];
    }>(account, thread, "drafts");
    let cancelled = false;
    setDraftReady("");
    const validMentions = saved?.mentionTokens === undefined || (typeof saved.text === "string" && validMentionTokens(saved.text, saved.mentionTokens));
    setMentionDrafts((values) => ({ ...values, [draftKey]: validMentions ? (saved ? (saved.mentionTokens ?? []) : (values[draftKey] ?? [])) : [] }));
    setMentionProblems((values) => ({ ...values, [draftKey]: !validMentions }));
    setReplyDrafts((values) => {
      const next = { ...values };
      delete next[draftKey];
      return next;
    });
    const restorableQuote = saved?.quote?.messageId && saved.quote.serverId ? saved.quote : undefined;
    pendingQuote.current = restorableQuote;
    setQuoteRestoring(!!restorableQuote);
    setDrafts((values) => ({
      ...values,
      [draftKey]: typeof saved?.text === "string" ? saved.text : (values[draftKey] ?? ""),
    }));
    setDraftReady(draftKey);
    if (restorableQuote) {
      const quote = restorableQuote;
      let resolved = false;
      const existing = state.messages.find((message) => message.id === quote.messageId);
      void (existing ? Promise.resolve(existing) : session.client.message(account, quote.messageId!))
        .then((message) => {
          if (
            !cancelled &&
            pendingQuote.current === quote &&
            message.accountId === account &&
            message.threadId === thread &&
            message.serverId === quote.serverId &&
            canReply(message)
          ) {
            const partial = resolveRestoredPartialSelection(message, quote.partial);
            if (quote.partial && !partial) return;
            resolved = true;
            setReplyDrafts((values) => ({ ...values, [draftKey]: { message, ...(partial ? { partial } : {}) } }));
          }
        })
        .catch(() => {})
        .finally(() => {
          if (!cancelled && pendingQuote.current === quote) {
            if (resolved) pendingQuote.current = undefined;
            setQuoteRestoring(false);
          }
        });
    }
    return () => {
      cancelled = true;
    };
  }, [state.account, state.selected, connection]);
  const savedReply = replyDrafts[draftKey];
  const liveReplyMessage = savedReply && (state.messages.find((message) => message.id === savedReply.message.id) ?? savedReply.message);
  const reply: ReplyDraft | undefined =
    savedReply && liveReplyMessage ? { message: liveReplyMessage, ...(savedReply.partial ? { partial: savedReply.partial } : {}) } : undefined;
  const canQuoteText = canQuoteTextCapability(state.capabilities);
  const canQuoteMedia = canQuoteMediaCapability(state.capabilities);
  const canQuotePartialText = canQuotePartialTextCapability(state.capabilities);
  const replyInvalid =
    !!reply &&
    (!canReply(reply.message) ||
      reply.message.serverId !== savedReply?.message.serverId ||
      (!canQuoteText && !canQuoteMedia) ||
      (!!reply.partial && !canQuotePartialText));
  useEffect(() => {
    if (draftReady !== draftKey || !state.account || !state.selected) return;
    if (mentionProblems[draftKey]) return;
    const quote = savedReply ? buildQuoteSendReference(savedReply) : pendingQuote.current;
    connection.cache.saveDraft(
      state.account,
      state.selected,
      draft || quote ? { text: draft, ...(quote && { quote }), ...(draftMentions.length > 0 && { mentionTokens: draftMentions }) } : null,
    );
  }, [connection, draftReady, draftKey, draft, savedReply, quoteRestoring, state.account, state.selected, draftMentions, mentionProblems]);
  const leftGroup = state.selectedGroup?.isInGroup === false;
  const active = account?.authenticated !== false && !leftGroup;
  const forwardEnabled = active && state.capabilities.messageForward === true;
  const downloadEnabled = state.capabilities.messageDownload === true;
  const recallEnabled = active;
  const msgSelection = useMessageSelection({
    connection,
    account: state.account,
    selectedThreadId: state.selected,
    messages: state.messages,
    forwardEnabled,
    downloadEnabled,
    recallEnabled,
  });
  const reminders = useReminderWorkflow({
    connection,
    session,
    accountId: state.account,
    selectedThreadId: state.selected,
    connected: hubConnected,
    route,
    here,
    select: (id) => select(id, "push", false),
    pendingDesktopJump: desktopNotification.pendingReminderJump,
    onConsumePendingDesktopJump: desktopNotification.consumePendingReminderJump,
    onMessageNotFound: (threadId) => fallBack(t("messageReminders.messageNotFound"), chatRoute(threadId)),
    onMessageTooFarBack: (threadId) => fallBack(t("messageReminders.messageTooFarBack"), chatRoute(threadId)),
  });
  const supportHardInterrupt =
    !state.connected ||
    state.reconnecting ||
    !!state.error ||
    !!state.signInRequired ||
    !!callState?.currentCall ||
    !!callState?.currentOffer ||
    !!callState?.currentPendingOffer;
  const supportSuppressed =
    supportHardInterrupt ||
    !!draft.trim() ||
    attachments.files.length > 0 ||
    !!stickerDraft ||
    !!contactCardDraft ||
    shareCardTarget !== null ||
    settings ||
    newChat ||
    omniScope !== null ||
    requestSelection !== null ||
    accountMenu ||
    groupCallPicker !== null ||
    reminders.popoverOpen ||
    reminders.dialogMessage !== null ||
    msgSelection.batchRecallDialog !== null ||
    view.name === "media" ||
    view.name === "favorite-new";
  const supportPrompt = useSupportPrompt({
    simulator,
    suppressed: supportSuppressed,
    hardInterrupt: supportHardInterrupt,
  });
  const send = useComposerSend({
    connection,
    session,
    state,
    active,
    draftKey,
    draftKeyNow,
    draft,
    draftsNow,
    draftMentions,
    attachments,
    stickerDraft,
    stickerDraftsNow,
    contactCardDraft,
    contactCardDraftsNow,
    reply,
    replyInvalid,
    canQuoteText,
    canQuoteMedia,
    pendingQuote,
    setQuoteRestoring,
    setReplyDrafts,
    setDrafts,
    setMentionDrafts,
    changeDraft,
    clearReply,
    focusMessage,
    name,
    mentionProblems,
    allMentionBlocked,
    setAttachmentSendError,
    onTypingMessageSent: (sentText) => typingIndicator.onMessageSent({ sentText }),
    onSupportMessageSent: () => supportPrompt.onMessageSent(),
    sendStagedSticker,
    sendStagedContactCard,
  });
  function acknowledgeComposer() {
    if (state.account && state.selected) void session.readOnInteraction(state.account, state.selected);
  }
  function clearReply() {
    pendingQuote.current = undefined;
    setQuoteRestoring(false);
    setReplyDrafts((replies) => {
      const updated = { ...replies };
      delete updated[draftKey];
      return updated;
    });
    focusMessage();
  }
  function select(id: string, mode: "push" | "replace" = "push", keepInfo = true, fromMinimized = false) {
    // Commit the selected composer within the click gesture, including on mobile.
    // History continues loading without delaying focus or stealing it later.
    flushSync(() => {
      minimized.setFromSelect(fromMinimized);
      setInChat("");
      void session.select(id);
      // The details panel stays open while switching conversations, as it did before routes.
      router[mode](keepInfo && view.name === "info" ? { name: "info", ...here, thread: id } : chatRoute(id));
    });
    focusMessage();
  }
  function openContactCard(contact: ContactCardTarget) {
    const saved = state.contacts.find((row) => row.id === contact.id);
    if (saved?.relation !== "friend") {
      const request = requests.items.find((item) => item.peerId === contact.id && !item.isContact && item.actionable);
      if (request) {
        setRequestSelection({ request });
        return;
      }
    }
    setRequestSelection({ contact });
  }
  function openMessageSenderCard(senderId: string, groupId?: string) {
    const saved = state.contacts.find((row) => row.id === senderId);
    openContactCard({
      id: senderId,
      displayName: saved?.nickname || saved?.displayName || name(senderId),
      nickname: saved?.nickname,
      alias: saved?.alias,
      ...(groupId ? { groupId } : {}),
    });
  }
  const selectedThread = state.selected ? state.threads.find((thread) => thread.id === state.selected) : undefined;
  const unreadCounts = useMemo(() => conversationUnreadCounts(state.threads), [state.threads]);
  const search = query.toLowerCase();
  const orderedThreads = orderThreads(useThreadPinPreview(connection, state.account!, state.threads));
  const foldedThreads = useMemo(() => minimizedThreads(orderedThreads), [orderedThreads]);
  const threads = orderedThreads.filter((thread) => {
    if (categories.length) {
      const category = conversationCategory(thread);
      if (!category || !categories.includes(category)) return false;
    }
    return name(thread.id).toLowerCase().includes(search) || (thread.id.endsWith("@chatroom") && thread.id.toLowerCase().includes(search));
  });
  const callPeerName = callTargetThreadId ? name(callTargetThreadId) : t("calls.activeCallFallback");
  const callChatUnread = state.threads.some((item) => item.id === callTargetThreadId && threadBadgeCount(item) > 0);
  const effectiveCallSplitWidth = clampSplitChatWidth(callSplitWidth, typeof window !== "undefined" ? window.innerWidth : 1280);
  const toggleCallSplitChat = () => {
    if (!callSplitActive && callTargetThreadId) {
      if (
        state.selected !== callTargetThreadId ||
        view.name === "friend-requests" ||
        view.name === "contact-labels" ||
        section === "favorites" ||
        section === "official-accounts" ||
        section === "moments" ||
        section === "me"
      ) {
        select(callTargetThreadId);
      }
      setCallSplitChat(true);
    } else {
      setCallSplitChat(false);
    }
  };
  return (
    <div
      className={`shell ${mobile ? "mobile-chat" : ""} ${callStageOpen ? "call-stage-open" : ""} ${callSplitActive ? "call-split-open" : ""}`}
      style={callSplitActive ? ({ "--call-split-width": `${effectiveCallSplitWidth}px` } as CSSProperties) : undefined}
    >
      <ChatsRail
        connection={connection}
        state={state}
        account={account}
        here={here}
        section={section}
        listRoute={listRoute}
        onOpenChats={minimized.openChats}
        onOpenMoments={openMoments}
        requests={requests}
        momentUnreadCount={momentNotices.unreadCount}
        momentUnreadHasMore={momentNotices.unreadHasMore}
        momentFeedHasUnread={momentFeedStatus.hasUnread}
        accountMenu={accountMenu}
        setAccountMenu={setAccountMenu}
      />
      {section === "favorites" ? (
        <FavoritesSidebar
          connection={connection}
          state={state}
          account={account}
          simulator={simulator}
          here={here}
          selectedId={selectedFavoriteId}
          favorites={favorites}
          setOmniScope={setOmniScope}
          localHubBanner={localHubBanner}
          localHubStatus={localHubStatus}
          setFocusTroubleshoot={setFocusTroubleshoot}
        />
      ) : section === "official-accounts" ? (
        <OfficialAccountsSidebar
          connection={connection}
          state={state}
          account={account}
          simulator={simulator}
          here={here}
          selectedId={selectedOfficialAccountId}
          officialAccounts={officialAccounts}
          setOmniScope={setOmniScope}
          onOpenFeed={() => {
            setMobileOfficialFeedOpen(true);
            if (route.name !== "official-accounts") {
              router.push({ name: "official-accounts", ...here });
            }
          }}
          localHubBanner={localHubBanner}
          localHubStatus={localHubStatus}
          setFocusTroubleshoot={setFocusTroubleshoot}
        />
      ) : section !== "moments" && section !== "me" ? (
        <ChatsSidebar
          connection={connection}
          state={state}
          account={account}
          simulator={simulator}
          here={here}
          section={section}
          minimized={minimized.showMinimized}
          openMinimized={minimized.open}
          closeMinimized={minimized.close}
          activeView={view.name}
          labelsCount={contactLabels.items.length}
          categories={categories}
          setCategories={setCategories}
          unreadCounts={unreadCounts}
          shownNotice={shownNotice}
          dismissNotice={dismissNotice}
          routeThread={routeThread}
          requests={requests}
          threads={threads}
          foldedThreads={foldedThreads}
          callState={callState}
          name={name}
          select={select}
          selectMinimized={(id) => select(id, "push", true, true)}
          query={query}
          setOmniScope={setOmniScope}
          setRequestSelection={setRequestSelection}
          localHubBanner={localHubBanner}
          localHubStatus={localHubStatus}
          setFocusTroubleshoot={setFocusTroubleshoot}
          remindersOpen={reminders.popoverOpen}
          setRemindersOpen={reminders.setPopoverOpen}
          onSelectReminder={reminders.jumpToReminder}
        />
      ) : null}
      {callController && state.account && ownedCall && callStageOpen && (
        <CallStage
          connection={connection}
          account={state.account}
          controller={callController}
          call={ownedCall}
          peerName={callPeerName}
          peerId={callTargetThreadId}
          resolveName={name}
          splitChatOpen={callSplitActive}
          canOpenChat={Boolean(callTargetThreadId)}
          chatUnread={callChatUnread}
          onToggleSplitChat={toggleCallSplitChat}
          onCloseSplitChat={closeCallSplitChat}
          onOpenInvite={() => setCallInviteOpen(true)}
        />
      )}
      {callSplitActive && (
        <CallSplitResizer
          effectiveCallSplitWidth={effectiveCallSplitWidth}
          setCallSplitWidth={setCallSplitWidth}
          resizingCallSplit={resizingCallSplit}
          setResizingCallSplit={setResizingCallSplit}
          callSplitDragRef={callSplitDragRef}
        />
      )}
      <ReminderProvider value={reminders.actions}>
        <MomentComposerProvider connection={connection} accountId={state.account} account={account} contacts={state.contacts} here={here}>
          <ShellWorkspace
            connection={connection}
            session={session}
            state={state}
            account={account}
            simulator={simulator}
            here={here}
            listRoute={listRoute}
            chatRoute={chatRoute}
            route={route}
            view={view}
            details={details}
            routeThread={routeThread}
            selectedThread={selectedThread}
            selectedName={selectedName}
            name={name}
            select={select}
            active={active}
            leftGroup={leftGroup}
            localHubBanner={localHubBanner}
            setFocusTroubleshoot={setFocusTroubleshoot}
            shownNotice={shownNotice}
            dismissNotice={dismissNotice}
            fallBack={fallBack}
            switchAccount={switchAccount}
            requests={requests}
            setRequestSelection={setRequestSelection}
            favorites={favorites}
            officialAccounts={officialAccounts}
            mobileOfficialFeedOpen={mobileOfficialFeedOpen}
            onCloseMobileOfficialFeed={() => setMobileOfficialFeedOpen(false)}
            momentNotices={momentNotices}
            momentFeedStatus={momentFeedStatus}
            momentsFeedReloadToken={momentsFeedReloadToken}
            contactLabels={contactLabels}
            callController={callController}
            callSplitActive={callSplitActive}
            closeCallSplitChat={closeCallSplitChat}
            setGroupCallPicker={setGroupCallPicker}
            find={find}
            setFind={setFind}
            inChat={inChat}
            setInChat={setInChat}
            simBody={simBody}
            setSimBody={setSimBody}
            simStatus={simStatus}
            setSimStatus={setSimStatus}
            forwardEnabled={forwardEnabled}
            downloadEnabled={downloadEnabled}
            recallEnabled={recallEnabled}
            msgSelection={msgSelection}
            composerInput={composerInput}
            messageInput={messageInput}
            mentionInput={mentionInput}
            composing={composing}
            focusMessage={focusMessage}
            draftKey={draftKey}
            draft={draft}
            changeDraft={changeDraft}
            send={send}
            acknowledgeComposer={acknowledgeComposer}
            stickerDraft={stickerDraft}
            putSticker={putSticker}
            contactCardDraft={contactCardDraft}
            putContactCard={putContactCard}
            reply={reply}
            replyInvalid={replyInvalid}
            setReplyDrafts={setReplyDrafts}
            pendingQuote={pendingQuote}
            quoteRestoring={quoteRestoring}
            setQuoteRestoring={setQuoteRestoring}
            clearReply={clearReply}
            attachments={attachments}
            attachmentSendError={attachmentSendError}
            inlineEditor={inlineEditor}
            inlineCapable={inlineCapable}
            draftMentions={draftMentions}
            allowAllMention={allowAllMention}
            allMentionBlocked={allMentionBlocked}
            mentionOpen={mentionOpen}
            setMentionOpen={setMentionOpen}
            mentionProblems={mentionProblems}
            setMentionProblems={setMentionProblems}
            openContactCard={openContactCard}
            openMessageSenderCard={openMessageSenderCard}
            desktopMessageAttempt={desktopNotification.attempt}
            desktopReminderMessageHash={desktopNotification.reminderMessageHash}
          />
        </MomentComposerProvider>
      </ReminderProvider>
      {callController && state.account && (
        <CallWorkspaceChrome
          connection={connection}
          account={state.account}
          controller={callController}
          resolveName={name}
          groupPicker={groupCallPicker}
          onCloseGroupPicker={() => setGroupCallPicker(null)}
          inviteOpen={callInviteOpen}
          onCloseInvite={closeCallInvite}
        />
      )}
      {state.account && (
        <OmniSearchHost
          key={state.account}
          connection={connection}
          account={state.account}
          here={here}
          scope={omniScope}
          connected={hubConnected}
          suspended={requestSelection !== null}
          contactSendEvent={contactSendEvent}
          requests={requests.items}
          contacts={state.contacts}
          officialAccounts={officialAccounts.accounts}
          officialAccountsVersion={officialAccounts.membershipVersion}
          onFollowOfficialAccount={officialAccounts.followAccount}
          close={() => setOmniScope(null)}
          review={setRequestSelection}
          open={(thread, message) => {
            if (message) router.push({ name: "message", ...here, thread, message });
            else select(thread);
          }}
        />
      )}
      {requestSelection && (
        <ContactDetailDialog
          key={contactSelectionKey(requestSelection)}
          connection={connection}
          account={state.account!}
          review={setRequestSelection}
          selection={
            "request" in requestSelection
              ? {
                  request: requests.items.find((item) => item.id === requestSelection.request.id) ?? requestSelection.request,
                }
              : requestSelection
          }
          close={() => setRequestSelection(null)}
          onSendOperation={(operation) => {
            if ("discovery" in requestSelection && state.account) {
              const targetAccount = state.account;
              const recipientRef = requestSelection.discovery.recipientRef ?? undefined;
              setContactSendEvent((current) => nextOmniContactSendEvent(current, targetAccount, operation, recipientRef));
            }
          }}
          changed={() => {
            requests.refresh();
            if (section === "contacts") void contactLabels.reload();
            void session.refresh().catch(() => {});
          }}
          open={(id) => select(id, "push", false)}
          remove={(contact) => setRequestSelection({ removeContact: contact })}
          onShareCard={(target) => {
            setRequestSelection(null);
            setShareCardTarget(target);
          }}
        />
      )}
      {shareCardTarget && state.account && (
        <ShareContactCardDialog
          connection={connection}
          account={state.account}
          target={shareCardTarget}
          attempts={shareCardAttempts.current}
          resolveName={name}
          close={() => setShareCardTarget(null)}
          sent={(threadId) => {
            void session.refresh().catch(() => {});
            select(threadId);
          }}
        />
      )}
      {msgSelection.forwardDialog && state.account && (
        <ForwardMessagesDialog
          connection={connection}
          account={state.account}
          sourceThreadId={msgSelection.forwardDialog.sourceThreadId}
          messages={msgSelection.forwardDialog.messages}
          initialMode={msgSelection.forwardDialog.initialMode}
          attempts={msgSelection.forwardAttempts.current}
          resolveName={name}
          close={() => msgSelection.setForwardDialog(null)}
          forwarded={(destination) => {
            msgSelection.clearSelection();
            void session.refresh().catch(() => {});
            select(destination);
          }}
        />
      )}
      {msgSelection.downloadDialog && state.account && (
        <DownloadMessagesDialog
          connection={connection}
          account={state.account}
          sourceThreadId={msgSelection.downloadDialog.sourceThreadId}
          messages={msgSelection.downloadDialog.messages}
          close={() => msgSelection.setDownloadDialog(null)}
          completed={() => msgSelection.clearSelection()}
        />
      )}
      {msgSelection.batchRecallDialog && state.account && (
        <BatchRecallDialog
          connection={connection}
          accountId={state.account}
          sourceThreadId={msgSelection.batchRecallDialog.sourceThreadId}
          messages={msgSelection.batchRecallDialog.messages}
          attempts={msgSelection.batchRecallAttempts.current}
          onClose={() => msgSelection.setBatchRecallDialog(null)}
          onCompleted={() => msgSelection.clearSelection()}
        />
      )}
      {reminders.dialogMessage && state.account && (
        <SetReminderDialog
          connection={connection}
          accountId={state.account}
          message={reminders.dialogMessage}
          senderName={
            reminders.dialogMessage.direction === "outgoing"
              ? t("main.you")
              : reminders.dialogMessage.senderId
                ? name(reminders.dialogMessage.senderId)
                : name(reminders.dialogMessage.threadId)
          }
          onClose={() => reminders.setDialogMessage(null)}
          onSaved={() => reminders.setPopoverOpen(true)}
          onOpenReminders={() => reminders.setPopoverOpen(true)}
        />
      )}

      {accountMenu && (
        <AccountMenu
          connection={connection}
          state={state}
          here={here}
          setAccountMenu={setAccountMenu}
          openAccount={openAccount}
          manageAccounts={() => {
            setSettingsInitialSection("accounts");
            router.push({ name: "settings", ...here });
          }}
          addAccount={addAccount}
          addingAccount={addingAccount}
        />
      )}
      {newChat && state.account && (
        <NewChat key={state.account} connection={connection} account={state.account} close={() => router.up(view)} open={(id) => select(id, "replace")} />
      )}
      {settings && (
        <SettingsDialog
          connection={connection}
          session={session}
          state={state}
          account={account}
          simulator={simulator}
          theme={theme}
          setTheme={setTheme}
          onClose={() => router.up(view)}
          onOpenAccount={openAccount}
          onAddAccount={addAccount}
          addingAccount={addingAccount}
          onActiveAccountLeft={onActiveAccountLeft}
          onActiveAccountSignOutPending={onActiveAccountSignOutPending}
          onConnect={onConnect}
          disconnect={disconnect}
          isLocalActive={isLocalActive}
          localHubStatus={localHubStatus}
          focusTroubleshoot={focusTroubleshoot}
          initialSection={settingsInitialSection}
          supportIssueUrl={supportIssueUrl}
          canPeekChat={canPeekChat}
        />
      )}
      {supportPrompt.visible && supportPrompt.step && (
        <SupportPrompt
          step={supportPrompt.step}
          issueUrl={supportIssueUrl}
          onPositive={supportPrompt.choosePositive}
          onNegative={supportPrompt.chooseNegative}
          onStar={supportPrompt.completeStar}
          onAlreadyStarred={supportPrompt.completeAlreadyStarred}
          onIssue={supportPrompt.completeIssue}
          onDismiss={supportPrompt.dismiss}
        />
      )}
    </div>
  );
}
function Root() {
  useLanguage();
  return (
    <>
      <App />
      {desktop && <DesktopUpdates notice />}
    </>
  );
}
createRoot(document.getElementById("root")!).render(<Root />);
