import { FriendRequests, contactSelectionKey, useContactRequests, type ContactCardTarget, type RequestSelection } from "./contact-requests.tsx";
import { ContactDetailDialog } from "./contact-detail-dialog.tsx";
import { ContactLabelsView } from "./contact-labels-view.tsx";
import { useContactLabels } from "./contact-labels-queries.ts";
import { OmniSearch } from "./omni-search.tsx";
import "./contact-requests.css";
import "./contact-details.css";
import "./contact-labels.css";
import { ChatsRail, ChatsSidebar } from "./chat-sidebar.tsx";
import { conversationCategory, conversationUnreadCounts, savedConversationCategories } from "./conversation-filters.ts";
import { minimizedThreads } from "./minimized-groups.ts";
import { useMinimizedSidebar } from "./use-minimized-sidebar.ts";
import { useThreadPinPreview } from "./thread-pinning.tsx";
import { t, useLanguage } from "./i18n.ts";
import { DesktopUpdates } from "./desktop-updates.tsx";
import { SupportPrompt, useSupportIssueUrl, useSupportPrompt } from "./support-prompt.tsx";
import { desktop, desktopConnect, desktopHubStatus, desktopInvoke, installDesktopLinks, type DesktopSession, type LocalHubStatus } from "./desktop.ts";
import { useDesktopActions } from "./desktop-actions.ts";
import { DesktopWelcome } from "./desktop-ui.tsx";
import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore, type CSSProperties } from "react";
import { NativeApiError, type NativeMessage } from "@agent-wechat/shared";
import { bootstrap, type Connection } from "./connection.ts";
import { SimulatorTools } from "./simulator-tools.tsx";
import { readableError, type Account } from "./session.ts";
import { ErrorNotice, Welcome } from "./ui.tsx";
import { useContactCardDrafts, useStickerDrafts } from "./composer-drafts.ts";
import { ShareContactCardDialog } from "./contact-cards.tsx";
import type { ShareCardAttempt, ShareCardTarget } from "./contact-card-helpers.ts";
import { sendAttachmentBatch } from "./attachment-drafts.ts";
import { conversationName, orderThreads } from "./thread-preview.ts";
import { AccountChooser } from "./account-chooser.tsx";
import { SettingsDialog } from "./settings-dialog.tsx";
import { AccountMenu } from "./account-menu.tsx";
import { NewChat } from "./new-chat.tsx";
import { PhotoViewer } from "./photo-viewer.tsx";
import { router, useHash, useRoute } from "./router.ts";
import { formatRoute, isChatsRoute, isViewRoute, parseRoute, type ChatsRoute, type Route, type ViewRoute } from "./routes.ts";
import { conversationAvailable } from "./route-targets.ts";
import { RouteMessage } from "./route-message.tsx";
import { ReplyContext } from "./reply-context.ts";
import { canReply } from "./reply.ts";
import { ForwardContext } from "./forward-context.ts";
import { DownloadMessagesDialog } from "./download-messages.tsx";
import { ForwardMessagesDialog } from "./forward-messages.tsx";
import { useMessageSelection } from "./message-selection.ts";
import { ConversationNavigation } from "./conversation-navigation.tsx";
import "./style.css";
import "./onboarding.css";
import "./client.css";
import "./thread-folding.css";
import "./calls/calls.css";
import { ChatHeader } from "./chat-header.tsx";
import { ChatBanners } from "./chat-banners.tsx";
import { CallStage } from "./calls/call-stage.tsx";
import { CallInlineBanners, CallWorkspaceChrome } from "./calls/call-workspace.tsx";
import { clampSplitChatWidth, readSavedSplitWidth } from "./calls/call-layout.ts";
import { CallSplitResizer } from "./calls/call-split-resizer.tsx";
import type { CallControllerState } from "./calls/call-controller.ts";
const NOOP_SUBSCRIBE = () => () => {};
const NULL_CALL_SNAPSHOT = (): CallControllerState | null => null;
import { canMentionAll, validMentionTokens, type MentionToken } from "./mentions.ts";
import { ConnectionForm, Login } from "./login.tsx";
import { ChatComposer } from "./chat-composer.tsx";
import { ConversationMessages } from "./conversation-messages.tsx";
import { Details } from "./conversation-details.tsx";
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
  return returning
    ? { name: connection.cache.view(returning.id).section === "contacts" ? "contacts" : "chats", server, account: returning.id }
    : { name: "accounts", server };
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
  const adding = useRef(false);
  const [managed, setManaged] = useState<string | null>(null);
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
    intent.name === "accounts" ? "accounts" : !account ? "opening" : !account.authenticated || signingIn === account.id ? "login" : "chats";
  useEffect(() => {
    if (own) return;
    const home = homeRoute(connection, state.accounts);
    fallBack(requested && requested.name !== "servers" ? t("main.linkForDifferentHub") : null, home);
  }, [own, address]);
  useDesktopActions(connection);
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
  function open(item: Account) {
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
      <Welcome simulator={simulator}>
        <AccountChooser
          connection={connection}
          session={session}
          state={state}
          simulator={simulator}
          busy={busy}
          error={error}
          shown={shown}
          localHubBanner={localHubBanner}
          managed={managed}
          setManaged={setManaged}
          open={open}
          add={add}
          disconnect={disconnect}
        />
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
      addAccount={() => void add()}
      addingAccount={busy}
      onConnect={onConnect}
      disconnect={disconnect}
      isLocalActive={isLocalActive}
      localHubStatus={localHubStatus}
      localHubBanner={localHubBanner}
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
  addAccount,
  addingAccount,
  onConnect,
  disconnect,
  isLocalActive,
  localHubStatus,
  localHubBanner,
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
  addAccount: () => void;
  addingAccount: boolean;
  onConnect: (connection: Connection) => void;
  disconnect: (openSettings?: boolean) => void;
  isLocalActive: boolean;
  localHubStatus: LocalHubStatus | null;
  localHubBanner: string | null;
}) {
  const { session, simulator } = connection,
    state = useSyncExternalStore(session.subscribe, session.snapshot);
  const [focusTroubleshoot, setFocusTroubleshoot] = useState(false);
  const savedView = state.account ? connection.cache.view(state.account) : {};
  const [query] = useState("");
  const [omniScope, setOmniScope] = useState<string | null>(null);
  const [requestSelection, setRequestSelection] = useState<RequestSelection | null>(null);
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
  const callSplitActive = callStageOpen && callSplitChat && view.name !== "friend-requests" && view.name !== "contact-labels";
  const section = view.name === "contacts" || view.name === "friend-requests" || view.name === "contact-labels" ? "contacts" : "chats";
  const contactLabels = useContactLabels(connection, state.account, section === "contacts");
  const minimized = useMinimizedSidebar({ view, section, account: state.account, connection, here, listRoute });
  const routeThread = "thread" in view ? view.thread : null;
  const mobile = routeThread !== null || view.name === "friend-requests" || view.name === "contact-labels";
  const details = view.name === "info";
  const settings = route.name === "settings";
  useEffect(() => {
    if (!settings) setFocusTroubleshoot(false);
  }, [settings]);
  const newChat = route.name === "new-chat";
  const synced = route.account === state.account;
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
    const narrow = window.matchMedia("(max-width: 720px)");
    const report = () => {
      const focusedThread =
        section === "chats" && (!narrow.matches || mobile) && !settings && !newChat && !accountMenu && (!callStageOpen || callSplitActive)
          ? state.selected
          : null;
      void desktopInvoke("notifications_context", {
        focus: {
          connectionId: connection.desktopId,
          accountId: state.account,
          threadId: focusedThread,
        },
      });
    };
    report();
    narrow.addEventListener("change", report);
    return () => {
      narrow.removeEventListener("change", report);
      void desktopInvoke("notifications_context", { focus: null });
    };
  }, [connection, state.account, state.selected, section, mobile, settings, newChat, accountMenu, callStageOpen, callSplitActive]);
  useEffect(() => {
    if (state.account) connection.cache.saveView(state.account, { section, categories });
  }, [connection, state.account, section, categories]);
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const draftsNow = useRef(drafts);
  draftsNow.current = drafts;
  const [mentionDrafts, setMentionDrafts] = useState<Record<string, MentionToken[]>>({});
  const [mentionProblems, setMentionProblems] = useState<Record<string, boolean>>({});
  const [mentionOpen, setMentionOpen] = useState(0);
  const [replyDrafts, setReplyDrafts] = useState<Record<string, NativeMessage>>({});
  const [draftReady, setDraftReady] = useState("");
  const [quoteRestoring, setQuoteRestoring] = useState(false);
  const pendingQuote = useRef<{ messageId: string; serverId: string } | undefined>(undefined);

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
  function changeDraft(text: string, tokens: MentionToken[] = []) {
    draftsNow.current = { ...draftsNow.current, [draftKey]: text };
    setDrafts((values) => ({ ...values, [draftKey]: text }));
    setMentionDrafts((values) => ({ ...values, [draftKey]: tokens }));
  }
  useEffect(() => {
    if (!state.account || !state.selected) return;
    const account = state.account,
      thread = state.selected;
    const saved = connection.cache.readState<{
      text: string;
      quote?: { messageId: string; serverId: string };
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
    pendingQuote.current = saved?.quote;
    setQuoteRestoring(!!saved?.quote);
    setDrafts((values) => ({
      ...values,
      [draftKey]: typeof saved?.text === "string" ? saved.text : (values[draftKey] ?? ""),
    }));
    setDraftReady(draftKey);
    if (saved?.quote) {
      const quote = saved.quote;
      let resolved = false;
      const existing = state.messages.find((message) => message.id === quote.messageId);
      void (existing ? Promise.resolve(existing) : session.client.message(account, quote.messageId))
        .then((message) => {
          if (
            !cancelled &&
            pendingQuote.current === quote &&
            message.accountId === account &&
            message.threadId === thread &&
            message.serverId === quote.serverId &&
            canReply(message)
          ) {
            resolved = true;
            setReplyDrafts((values) => ({ ...values, [draftKey]: message }));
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
  const reply = savedReply && (state.messages.find((message) => message.id === savedReply.id) ?? savedReply);
  const replyInvalid = !!reply && (!canReply(reply) || reply.serverId !== savedReply?.serverId || state.capabilities.quotedTextSend !== true);
  useEffect(() => {
    if (draftReady !== draftKey || !state.account || !state.selected) return;
    if (mentionProblems[draftKey]) return;
    const quote = savedReply?.serverId ? { messageId: savedReply.id, serverId: savedReply.serverId } : pendingQuote.current;
    connection.cache.writeState(
      state.account,
      state.selected,
      draft || quote ? { text: draft, ...(quote && { quote }), ...(draftMentions.length > 0 && { mentionTokens: draftMentions }) } : null,
      "drafts",
    );
  }, [connection, draftReady, draftKey, draft, savedReply, quoteRestoring, state.account, state.selected, draftMentions, mentionProblems]);
  const leftGroup = state.selectedGroup?.isInGroup === false;
  const active = account?.authenticated !== false && !leftGroup;
  const forwardEnabled = active && state.capabilities.messageForward === true;
  const downloadEnabled = state.capabilities.messageDownload === true;
  const msgSelection = useMessageSelection({
    connection,
    account: state.account,
    selectedThreadId: state.selected,
    messages: state.messages,
    forwardEnabled,
    downloadEnabled,
  });
  const supportIssueUrl = useSupportIssueUrl(connection.hubVersion);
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
    view.name === "media";
  const supportPrompt = useSupportPrompt({
    simulator,
    suppressed: supportSuppressed,
    hardInterrupt: supportHardInterrupt,
  });
  function send() {
    const text = draftsNow.current[draftKey] ?? draft;
    if (
      (!text.trim() && !attachments.files.length && !stickerDraft && !contactCardDraft) ||
      !!stickerDraft?.busy ||
      !!contactCardDraft?.busy ||
      (!text.trim() && !!reply) ||
      !!attachments.submission ||
      !state.account ||
      !state.selected ||
      !active ||
      replyInvalid ||
      pendingQuote.current ||
      mentionProblems[draftKey] ||
      allMentionBlocked
    )
      return;
    const stickerAccount = state.account,
      stickerConversation = state.selected,
      stagedSticker = stickerDraft,
      stagedCard = contactCardDraft;
    const batch = attachments.files.length ? connection.attachmentDrafts.claim(state.account, state.selected) : null;
    if (attachments.files.length && !batch) return;
    const outbox = batch ? connection.mediaOutbox(batch.account) : null;
    setAttachmentSendError(null);
    if (text.trim()) {
      connection.cache.writeState(state.account, state.selected, null, "drafts");
      changeDraft("");
      clearReply();
    }
    const beforeTextSendKeys = text.trim() ? new Set(session.snapshot().sends.map((item) => item.key)) : null;
    const beforeMediaKeys = outbox ? new Set(outbox.snapshot().map((item) => item.key)) : null;
    void (text.trim() ? session.send(text, reply, draftMentions) : Promise.resolve(true))
      .then(async (queued) => {
        const current = batch ? connection.attachmentDrafts.finish(batch, queued) : true;
        if (queued) {
          if (stagedSticker) await sendStagedSticker(stickerAccount, draftKey, stickerConversation, stagedSticker);
          if (stagedCard) await sendStagedContactCard(stickerAccount, draftKey, stickerConversation, stagedCard);
          if (current && batch && outbox) {
            void session.readOnInteraction(batch.account, batch.thread);
            await sendAttachmentBatch(outbox, batch);
          }
          const textAccepted =
            beforeTextSendKeys !== null &&
            !session
              .snapshot()
              .sends.some(
                (item) =>
                  !beforeTextSendKeys.has(item.key) &&
                  (item.uncertain ||
                    !!item.error ||
                    item.intent?.state === "failed" ||
                    item.intent?.state === "needs_review" ||
                    item.intent?.state === "cancelled"),
              );
          const mediaAccepted =
            current &&
            batch !== null &&
            outbox !== null &&
            beforeMediaKeys !== null &&
            !outbox
              .snapshot()
              .some(
                (item) =>
                  !beforeMediaKeys.has(item.key) &&
                  (item.uncertain ||
                    !!item.error ||
                    item.stage === "failed" ||
                    item.stage === "cancelled" ||
                    item.job?.state === "failed" ||
                    item.job?.state === "needs_review" ||
                    item.job?.state === "cancelled"),
              );
          const stickerAccepted = !!stagedSticker && !stickerDraftsNow.current[draftKey]?.error;
          const cardAccepted = !!stagedCard && !contactCardDraftsNow.current[draftKey]?.error;
          if (textAccepted || mediaAccepted || stickerAccepted || cardAccepted) {
            supportPrompt.onMessageSent();
          }
          return;
        }
        if (!current) return;
        // Keep new input, including its recipient identities, if typing resumed.
        if (!draftsNow.current[draftKey]) {
          // Restore to the original conversation even if navigation changed.
          draftsNow.current = { ...draftsNow.current, [draftKey]: text };
          setDrafts((values) => ({ ...values, [draftKey]: text }));
          setMentionDrafts((values) => ({ ...values, [draftKey]: draftMentions }));
          if (reply) setReplyDrafts((replies) => (replies[draftKey] ? replies : { ...replies, [draftKey]: reply }));
        }
      })
      .catch((error) => {
        if (batch) connection.attachmentDrafts.finish(batch, false);
        setAttachmentSendError({ target: draftKey, message: readableError(error) });
      });
  }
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
  const callChatUnread = Boolean(callTargetThreadId && (state.threads.find((item) => item.id === callTargetThreadId)?.unreadCount ?? 0) > 0);
  const effectiveCallSplitWidth = clampSplitChatWidth(callSplitWidth, typeof window !== "undefined" ? window.innerWidth : 1280);
  const toggleCallSplitChat = () => {
    if (!callSplitActive && callTargetThreadId) {
      if (state.selected !== callTargetThreadId || view.name === "friend-requests" || view.name === "contact-labels") {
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
        requests={requests}
        accountMenu={accountMenu}
        setAccountMenu={setAccountMenu}
      />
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
      />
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
      {view.name === "friend-requests" ? (
        <FriendRequests
          connection={connection}
          account={state.account!}
          requests={requests}
          review={setRequestSelection}
          back={() => router.push({ name: "contacts", ...here })}
        />
      ) : view.name === "contact-labels" && state.account ? (
        <ContactLabelsView
          connection={connection}
          account={state.account}
          contacts={state.contacts}
          labelsState={contactLabels}
          onOpenContact={openContactCard}
          back={() => router.push({ name: "contacts", ...here })}
        />
      ) : (
        <main className="workspace">
          <ChatHeader
            connection={connection}
            state={state}
            account={account}
            here={here}
            listRoute={minimized.showMinimized ? minimized.minimizedRoute : listRoute}
            chatRoute={chatRoute}
            view={view}
            details={details}
            minimized={selectedThread?.folded === true}
            selectedName={selectedName}
            name={name}
            callController={callController}
            callSplitActive={callSplitActive}
            closeCallSplitChat={closeCallSplitChat}
            setGroupCallPicker={setGroupCallPicker}
            onOpenContact={openContactCard}
            find={find}
            setFind={setFind}
            inChat={inChat}
            setInChat={setInChat}
          />
          {callController && state.account && (
            <CallInlineBanners
              connection={connection}
              account={state.account}
              controller={callController}
              selectedThreadId={state.selected}
              resolveName={name}
            />
          )}
          <ChatBanners
            session={session}
            state={state}
            account={account}
            here={here}
            localHubBanner={localHubBanner}
            setFocusTroubleshoot={setFocusTroubleshoot}
            shownNotice={shownNotice}
            dismissNotice={dismissNotice}
            routeThread={routeThread}
            leftGroup={leftGroup}
            switchAccount={switchAccount}
          />
          {simulator && <SimulatorTools state={state} simBody={simBody} setSimBody={setSimBody} simStatus={simStatus} setSimStatus={setSimStatus} />}
          <ConversationNavigation key={`${state.account}:${state.selected}`} session={session} closeSearch={() => setInChat("")}>
            <ReplyContext.Provider
              value={{
                enabled: active && state.capabilities.quotedTextSend === true,
                reply(message) {
                  if (message.accountId !== state.account || message.threadId !== state.selected || !canReply(message)) return;
                  pendingQuote.current = undefined;
                  setQuoteRestoring(false);
                  setReplyDrafts((replies) => ({
                    ...replies,
                    [draftKey]: message,
                  }));
                  focusMessage();
                },
              }}
            >
              <ForwardContext.Provider
                value={{
                  enabled: forwardEnabled,
                  downloadEnabled,
                  selecting: msgSelection.selectingForThread,
                  selectedIds: msgSelection.selectedIds,
                  canSelect: msgSelection.canSelect,
                  forwardOne: msgSelection.forwardOne,
                  startSelect: msgSelection.startSelect,
                  toggleSelect: msgSelection.toggleSelect,
                }}
              >
                <PhotoViewer
                  connection={connection}
                  route={{
                    id: route.name === "media" ? route.message : null,
                    open: (message) => state.selected && router.push({ name: "media", ...here, thread: state.selected, message }),
                    move: (message) => state.selected && router.replace({ name: "media", ...here, thread: state.selected, message }),
                    close: () => state.selected && router.up(chatRoute(state.selected)),
                    showMessage: (message) => state.selected && router.replace({ name: "message", ...here, thread: state.selected, message }),
                    missing: () => state.selected && fallBack(t("main.photoOrVideoNotAvailable"), chatRoute(state.selected)),
                  }}
                >
                  {view.name === "message" && state.account && state.selected === view.thread && (
                    <RouteMessage
                      session={session}
                      account={state.account}
                      thread={view.thread}
                      message={view.message}
                      missing={() => fallBack(t("main.messageNotInChat"), chatRoute(view.thread))}
                    />
                  )}
                  <div className="body-row">
                    <section className="conversation" aria-label={t("main.conversation")}>
                      <ConversationMessages
                        connection={connection}
                        session={session}
                        state={state}
                        account={account}
                        view={view}
                        find={find}
                        inChat={inChat}
                        setInChat={setInChat}
                        name={name}
                        selectedThread={selectedThread}
                        msgSelection={msgSelection}
                        openMessageSenderCard={openMessageSenderCard}
                        setRequestSelection={setRequestSelection}
                      />
                      <ChatComposer
                        connection={connection}
                        session={session}
                        state={state}
                        simulator={simulator}
                        active={active}
                        selectedName={selectedName}
                        name={name}
                        msgSelection={msgSelection}
                        forwardEnabled={forwardEnabled}
                        downloadEnabled={downloadEnabled}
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
                        pendingQuote={pendingQuote}
                        quoteRestoring={quoteRestoring}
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
                      />
                    </section>
                    {details && state.selected && (
                      <Details
                        key={`${state.account}:${state.selected}`}
                        connection={connection}
                        threadId={state.selected}
                        name={selectedName}
                        onOpenContact={openContactCard}
                        onOpenGroupCallPicker={(callType) =>
                          setGroupCallPicker({
                            groupId: state.selected!,
                            groupName: selectedName,
                            callType,
                          })
                        }
                      />
                    )}
                  </div>
                </PhotoViewer>
              </ForwardContext.Provider>
            </ReplyContext.Provider>
          </ConversationNavigation>
        </main>
      )}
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
      {omniScope !== null && (
        <OmniSearch
          key={state.account}
          connection={connection}
          account={state.account!}
          initialScope={omniScope}
          suspended={requestSelection !== null}
          requests={requests.items}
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

      {accountMenu && (
        <AccountMenu
          connection={connection}
          state={state}
          here={here}
          setAccountMenu={setAccountMenu}
          switchAccount={switchAccount}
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
          view={view}
          theme={theme}
          setTheme={setTheme}
          switchAccount={switchAccount}
          onConnect={onConnect}
          disconnect={disconnect}
          isLocalActive={isLocalActive}
          localHubStatus={localHubStatus}
          focusTroubleshoot={focusTroubleshoot}
          supportIssueUrl={supportIssueUrl}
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
