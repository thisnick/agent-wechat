import {
  FriendRequests,
  contactSelectionKey,
  useContactRequests,
  type ContactCardTarget,
  type RequestSelection,
} from "./contact-requests.tsx";
import { ContactDetailDialog } from "./contact-detail-dialog.tsx";
import { OmniSearch } from "./omni-search.tsx";
import "./contact-requests.css";
import { ConversationRow } from "./conversation-row.tsx";
import { ConversationFilterBar } from "./conversation-filter-bar.tsx";
import { conversationCategory, conversationUnreadCounts, savedConversationCategories } from "./conversation-filters.ts";
import { useThreadPinPreview } from "./thread-pinning.tsx";
import { richText, t, useLanguage } from "./i18n.ts";
import { DesktopUpdates } from "./desktop-updates.tsx";
import {
  SupportPrompt,
  SupportSettingsLinks,
  useSupportIssueUrl,
  useSupportPrompt,
} from "./support-prompt.tsx";
import {
  desktop,
  desktopCallActions,
  desktopConnect,
  desktopHubStatus,
  desktopInvoke,
  desktopNotifications,
  installDesktopLinks,
  type DesktopSession,
  type LocalHubStatus,
} from "./desktop.ts";
import { DesktopWelcome, DesktopPreferences } from "./desktop-ui.tsx";
import { LocalCacheSettings } from "./local-cache-settings.tsx";
import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type CSSProperties,
  type PointerEvent as ReactPointerEvent,
} from "react";
import {
  NativeApiError,
  type MessageForwardMode,
  type NativeMessage,
} from "@agent-wechat/shared";
import {
  bootstrap,
  control,
  type Connection,
} from "./connection.ts";
import {
  readableError,
  type Account,
} from "./session.ts";
import { Button, ErrorNotice, Icon, LanguageSelect, Logo, Welcome } from "./ui.tsx";
import { PendingAttachments } from "./media.tsx";
import { messageDate as date } from "./message-time.ts";
import { AttachmentPicker, AttachmentTray } from "./attachment-picker.tsx";
import { StickerPicker, StickerDraftPreview, waitStickerJob, type StickerDraft } from "./stickers.tsx";
import {
  ContactCardPicker,
  ContactCardDraftPreview,
  ShareContactCardDialog,
  waitContactCardSend,
} from "./contact-cards.tsx";
import {
  shouldResetContactCardSendKey,
  type ContactCardDraft,
  type ShareCardAttempt,
  type ShareCardTarget,
} from "./contact-card-helpers.ts";
import { sendAttachmentBatch } from "./attachment-drafts.ts";
import { ComposerHelp } from "./composer-help.tsx";
import { ConversationAvatar, HubAvatar } from "./avatars.tsx";
import { conversationName, orderThreads } from "./thread-preview.ts";
import { AccountSettings, ProfileDialog } from "./account-settings.tsx";
import { NewChat } from "./new-chat.tsx";
import { PhotoViewer } from "./photo-viewer.tsx";
import { router, useHash, useRoute } from "./router.ts";
import {
  formatRoute,
  isChatsRoute,
  isViewRoute,
  parseRoute,
  type ChatsRoute,
  type Route,
  type ViewRoute,
} from "./routes.ts";
import { conversationAvailable } from "./route-targets.ts";
import { RouteMessage } from "./route-message.tsx";
import { ReplyContext } from "./reply-context.ts";
import { canReply } from "./reply.ts";
import { ForwardContext } from "./forward-context.ts";
import { canForwardMessage, type ForwardAttempt } from "./forward-helpers.ts";
import { ForwardMessagesDialog, ForwardSelectionBar } from "./forward-messages.tsx";
import { ConversationNavigation } from "./conversation-navigation.tsx";
import {
  ConversationScroll,
  ConversationItem,
} from "./conversation-scroll.tsx";
import "./style.css";
import "./onboarding.css";
import "./client.css";
import "./calls/calls.css";
import {
  CallHeaderActions,
  CallInlineBanners,
  CallStage,
  CallWorkspaceChrome,
} from "./calls/call-stage.tsx";
import {
  clampSplitChatWidth,
  readSavedSplitWidth,
  saveSplitWidth,
} from "./calls/call-layout.ts";
import type { CallControllerState } from "./calls/call-controller.ts";
const NOOP_SUBSCRIBE = () => () => {};
const NULL_CALL_SNAPSHOT = (): CallControllerState | null => null;
import { MentionEditor } from "./mention-editor.tsx";
import { allMentionProblem, canMentionAll, removeAllMentions, validMentionTokens, type MentionToken } from "./mentions.ts";
import { ConnectionForm, Login } from "./login.tsx";
import { Message, MessageDate, Pending, ReplyPreview, SearchResults } from "./chat-message.tsx";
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
  useEffect(() => desktop ? installDesktopLinks() : undefined, []);
  const [connection, setConnection] = useState<Connection | null>(null);
  const [starting, setStarting] = useState(true);
  // Choosing a hub is a view of the address, so Back returns from it.
  const changingHub = useRoute()?.name === "servers";
  const [error, setError] = useState("");
  const [welcomeSettings, setWelcomeSettings] = useState(false);
  const [theme, setTheme] = useTheme();
  useEffect(() => {
    let cancelled = false;
    void (desktop ? desktopInvoke<DesktopSession | null>("desktop_bootstrap").then((session) => session ? desktopConnect(session) : null) : bootstrap())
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
    document.body.classList.toggle(
      "onboarding-active",
      !connection || changingHub,
    );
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
        onBack={
          connection
            ? () => router.back(homeRoute(connection, connection.session.snapshot().accounts))
            : undefined
        }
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
  const account =
    intent.name !== "accounts" ? state.accounts.find((item) => item.id === intent.account) : undefined;
  const screen: "accounts" | "login" | "chats" | "opening" =
    intent.name === "accounts"
      ? "accounts"
      : !account
      ? "opening"
      : !account.authenticated || signingIn === account.id
      ? "login"
      : "chats";
  useEffect(() => {
    if (own) return;
    const home = homeRoute(connection, state.accounts);
    fallBack(requested && requested.name !== "servers" ? t("main.linkForDifferentHub") : null, home);
  }, [own, address]);
  useEffect(() => {
    if (!desktop) return;
    const stopMessages = desktopNotifications(connection, (route) => router.push(route));
    let cancelPendingAnswer: (() => void) | null = null;
    const stopCalls = desktopCallActions(connection, (action) => {
      cancelPendingAnswer?.();
      cancelPendingAnswer = null;
      router.push({
        name: "chat",
        server: connection.serverId,
        account: action.accountId,
        thread: action.peerId,
      });
      const isAuthenticated = connection.session
        .snapshot()
        .accounts.some((item) => item.id === action.accountId && item.authenticated);
      if (!isAuthenticated) return;
      const controller = connection.calls(action.accountId);
      controller.start();
      if (action.action === "answer") {
        const answerOptions = { cameraEnabled: action.callType === "video" };
        const tryAnswer = (): boolean => {
          const snap = controller.snapshot();
          if (
            snap.currentCall ||
            snap.status === "disabled" ||
            snap.status === "unavailable"
          ) {
            return true;
          }
          if (
            snap.status === "ready" &&
            !snap.actionPending &&
            snap.currentOffer?.callId === action.callId
          ) {
            void controller.answerOffer(answerOptions);
            return true;
          }
          return false;
        };
        if (!tryAnswer()) {
          const unsub = controller.subscribe(() => {
            if (tryAnswer()) {
              cancelPendingAnswer?.();
              cancelPendingAnswer = null;
            }
          });
          const timer = setTimeout(() => {
            cancelPendingAnswer?.();
            cancelPendingAnswer = null;
          }, 6000);
          cancelPendingAnswer = () => {
            clearTimeout(timer);
            unsub();
          };
        }
      }
    });
    return () => {
      cancelPendingAnswer?.();
      stopMessages();
      stopCalls();
    };
  }, [connection]);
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
    if (intent.name === "login" && screen === "chats")
      router.replace({ name: "chats", server: serverId, account: intent.account });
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
    if (
      activation.current?.connection === connection &&
      activation.current.account === wanted
    )
      return;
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
      const id = simulator
        ? `account-${crypto.randomUUID().slice(0, 8)}`
        : undefined;
      let number = 1;
      while (
        state.accounts.some(
          (item) =>
            item.alias === `account-${number}` ||
            item.id === `account-${number}`,
        )
      )
        number++;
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
        {state.signInRequired === account.id && (
          <ErrorNotice>{t("main.wechatSignedOutSignAgain")}</ErrorNotice>
        )}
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
            if (!accounts.some((item) => item.id === account.id && item.authenticated === true))
              throw new NativeApiError(409, "auth_required");
            setSigningIn(null);
          }}
        />
      </Welcome>
    );
  if (screen === "accounts") {
    const shown = notice?.hash === hash ? notice.text : "";
    return (
      <Welcome simulator={simulator}>
        <div className="welcome-heading">
          <h1>
            {state.accounts.length
              ? t("main.chooseAccount")
              : t("main.signWechat")}
          </h1>
          {!state.accounts.length && (
            <p>
              {simulator
                ? t("main.createSyntheticAccountTryConnected")
                : t("main.addWechatAccountGetStarted")}
            </p>
          )}
        </div>
        {state.signInRequired && (
          <ErrorNotice>
            {t("main.wechatSignedOutSignAgain")}
          </ErrorNotice>
        )}
        {localHubBanner && (
          <ErrorNotice>
            {localHubBanner}{" "}
            <button
              type="button"
              className="text-button"
              onClick={() => disconnect(true)}
            >
              {t("main.troubleshoot")}
            </button>
          </ErrorNotice>
        )}
        {shown && <ErrorNotice>{shown}</ErrorNotice>}
        <div className="login-accounts">
          {state.accounts.map((a) => (
            <div className="profile-row" key={a.id}>
              <button
                className="login-account"
                disabled={busy}
                onClick={() => void open(a)}
              >
                <HubAvatar
                  connection={connection}
                  account={a.id}
                  username={a.ownUsername}
                  name={a.alias || a.id}
                />
                <span>
                  <strong>{a.alias || a.id}</strong>
                  <small>
                    {a.authenticated
                      ? t("main.openChats")
                      : t("main.signWechat")}
                  </small>
                </span>
                <Icon name="chevron" />
              </button>
              <button
                className="profile-manage"
                aria-label={t("main.manage", { value: a.alias || a.id })}
                title={t("main.manageProfile")}
                disabled={busy}
                onClick={() => setManaged(a.id)}
              >
                <Icon name="settings" />
              </button>
            </div>
          ))}
        </div>
        {managed && state.accounts.some((a) => a.id === managed) && (
          <ProfileDialog
            connection={connection}
            account={state.accounts.find((a) => a.id === managed)!}
            close={() => setManaged(null)}
            signedOut={() => {
              session.deactivate(managed);
              setManaged(null);
            }}
            removed={() => {
              session.deactivate(managed);
              void connection.clearCache(managed);
              setManaged(null);
            }}
            signedIn={() => {
              const a = state.accounts.find((a) => a.id === managed);
              setManaged(null);
              if (a) void open(a);
            }}
          />
        )}
        {error && <ErrorNotice>{error}</ErrorNotice>}
        <button
          className="continue-button"
          disabled={busy}
          onClick={() => void add()}
        >
          {busy
            ? t("main.opening")
            : t("main.addWechatAccount")}{" "}
          <Icon name="plus" />
        </button>
        <button className="quiet-button" onClick={() => disconnect(false)}>
          {t("main.connectDifferentAgentWechatHub")}
        </button>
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
  const [omniScope,setOmniScope]=useState<string|null>(null);
  const [requestSelection,setRequestSelection]=useState<RequestSelection|null>(null);
  const requests=useContactRequests(connection,state.account!);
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
  useEffect(()=>{setOmniScope(null);setRequestSelection(null);setGroupCallPicker(null);setCallInviteOpen(false);setCallSplitChat(false);},[state.account,connection]);
  const ownedCall = callState?.currentCall?.ownedByThisClient ? callState.currentCall : null;
  const callStageOpen =
    !!ownedCall &&
    (callState?.presentationMode === "theater" || callState?.presentationMode === "fullscreen");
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
  const [categories, setCategories] = useState(() =>
    savedConversationCategories(state.account ? connection.cache.view(state.account) : {}),
  );
  const [accountMenu, setAccountMenu] = useState(false);
  // What is on screen follows the address. A dialog (settings, new chat) shows
  // over the view that was open before it.
  const here = { server: connection.serverId, account: state.account! };
  const listRoute: Route = { name: "chats", ...here };
  const chatRoute = (thread: string): Route => ({ name: "chat", ...here, thread });
  const lastView = useRef<ViewRoute>({ name: "chats", ...here });
  if (isViewRoute(route)) lastView.current = route;
  const view = isViewRoute(route) ? route : lastView.current;
  const callSplitActive = callStageOpen && callSplitChat && view.name !== "friend-requests";
  const section = view.name === "contacts" || view.name === "friend-requests" ? "contacts" : "chats";
  const routeThread = "thread" in view ? view.thread : null;
  const mobile = routeThread !== null || view.name === "friend-requests";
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
        section === "chats" &&
        (!narrow.matches || mobile) &&
        !settings &&
        !newChat &&
        !accountMenu &&
        (!callStageOpen || callSplitActive)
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
    return () => { narrow.removeEventListener("change", report); void desktopInvoke("notifications_context", { focus: null }); };
  }, [connection, state.account, state.selected, section, mobile, settings, newChat, accountMenu, callStageOpen, callSplitActive]);
  useEffect(() => {
    if (state.account)
      connection.cache.saveView(state.account, { section, categories });
  }, [connection, state.account, section, categories]);
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const draftsNow = useRef(drafts);
  draftsNow.current = drafts;
  const [mentionDrafts, setMentionDrafts] = useState<Record<string, MentionToken[]>>({});
  const [mentionProblems, setMentionProblems] = useState<Record<string, boolean>>({});
  const [mentionOpen, setMentionOpen] = useState(0);
  const [replyDrafts, setReplyDrafts] = useState<Record<string, NativeMessage>>(
    {},
  );
  const [draftReady, setDraftReady] = useState("");
  const [quoteRestoring, setQuoteRestoring] = useState(false);
  const pendingQuote = useRef<
    { messageId: string; serverId: string } | undefined
  >(undefined);

  const messageInput = useRef<HTMLTextAreaElement>(null);
  const composerInput = useRef<HTMLDivElement>(null);
  const mentionInput = useRef<HTMLDivElement>(null);
  function focusMessage() { (mentionInput.current ?? messageInput.current)?.focus({ preventScroll: true }); }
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
    return conversationName(
      id,
      state.contacts.find((item) => item.id === id)?.displayName || thread?.displayName,
      thread?.avatarMembers,
      account?.ownUsername,
    );
  };
  const selectedName = state.selected ? name(state.selected) : "";
  const draftKey = `${state.account}:${state.selected}`,
    draft = drafts[draftKey] ?? "";
  useSyncExternalStore(connection.attachmentDrafts.subscribe, connection.attachmentDrafts.snapshot);
  const attachments = connection.attachmentDrafts.get(state.account ?? "", state.selected ?? "");
  const [stickerDrafts, setStickerDrafts] = useState<Record<string, StickerDraft>>({});
  const stickerDraftsNow = useRef(stickerDrafts);
  const stickerDraft = stickerDrafts[draftKey];
  function putSticker(target: string, draft?: StickerDraft) {
    const next = { ...stickerDraftsNow.current };
    if (draft) next[target] = draft; else delete next[target];
    stickerDraftsNow.current = next; setStickerDrafts(next);
  }
  async function sendStagedSticker(account: string, target: string, conversation: string, draft: StickerDraft) {
    if (stickerDraftsNow.current[target]?.key !== draft.key || stickerDraftsNow.current[target]?.busy) return;
    putSticker(target, { ...draft, busy: true, error: undefined });
    try {
      const job = draft.jobId ? await session.client.job(account, draft.jobId) : await session.client.sendSticker(account, { kind: "sticker", threadId: conversation, source: draft.source }, draft.key);
      if (stickerDraftsNow.current[target]?.key === draft.key) putSticker(target, { ...draft, busy: true, jobId: job.id });
      await waitStickerJob(session.client, account, job);
      if (stickerDraftsNow.current[target]?.key === draft.key) putSticker(target);
    } catch (error) {
      const current = stickerDraftsNow.current[target];
      if (current?.key === draft.key) putSticker(target, { ...current, busy: false, error: readableError(error) });
    }
  }
  const [contactCardDrafts, setContactCardDrafts] = useState<Record<string, ContactCardDraft>>({});
  const contactCardDraftsNow = useRef(contactCardDrafts);
  const contactCardDraft = contactCardDrafts[draftKey];
  const cardSendAbort = useRef<AbortController | null>(null);
  useEffect(() => {
    const controller = new AbortController();
    cardSendAbort.current = controller;
    return () => {
      controller.abort();
    };
  }, [state.account, connection]);
  function putContactCard(target: string, draft?: ContactCardDraft) {
    const next = { ...contactCardDraftsNow.current };
    if (draft) next[target] = draft; else delete next[target];
    contactCardDraftsNow.current = next; setContactCardDrafts(next);
  }
  async function sendStagedContactCard(account: string, target: string, conversation: string, draft: ContactCardDraft) {
    if (contactCardDraftsNow.current[target]?.key !== draft.key || contactCardDraftsNow.current[target]?.busy) return;
    const signal = cardSendAbort.current?.signal;
    putContactCard(target, { ...draft, busy: true, error: undefined });
    let hadSendId = !!draft.sendId;
    try {
      const intent = draft.sendId
        ? await session.client.send(account, draft.sendId, signal)
        : await session.client.sendContactCard(
            account,
            { kind: "contact_card", threadId: conversation, contactId: draft.contactId },
            draft.key,
            signal,
          );
      hadSendId = true;
      if (contactCardDraftsNow.current[target]?.key === draft.key) {
        putContactCard(target, { ...draft, busy: true, sendId: intent.id });
      }
      await waitContactCardSend(session.client, account, intent, signal);
      if (signal?.aborted) return;
      if (contactCardDraftsNow.current[target]?.key === draft.key) putContactCard(target);
      if (session.snapshot().account === account) void session.refresh().catch(() => {});
    } catch (error) {
      const current = contactCardDraftsNow.current[target];
      if (current?.key === draft.key) {
        if (signal?.aborted) {
          putContactCard(target, { ...current, busy: false });
        } else if (shouldResetContactCardSendKey(error, hadSendId)) {
          putContactCard(target, {
            ...current,
            key: crypto.randomUUID(),
            sendId: undefined,
            busy: false,
            error: readableError(error),
          });
        } else {
          putContactCard(target, { ...current, busy: false, error: readableError(error) });
        }
      }
    }
  }
  const [shareCardTarget, setShareCardTarget] = useState<ShareCardTarget | null>(null);
  const shareCardAttempts = useRef(new Map<string, ShareCardAttempt>());
  const [forwardSelection, setForwardSelection] = useState<{
    threadId: string;
    ids: string[];
  } | null>(null);
  const [forwardDialog, setForwardDialog] = useState<{
    sourceThreadId: string;
    messages: NativeMessage[];
    initialMode: MessageForwardMode;
  } | null>(null);
  const forwardAttempts = useRef(new Map<string, ForwardAttempt>());
  useEffect(() => {
    setShareCardTarget(null);
    shareCardAttempts.current.clear();
    setForwardSelection(null);
    setForwardDialog(null);
    forwardAttempts.current.clear();
  }, [state.account, connection]);
  useEffect(() => {
    setForwardSelection((current) =>
      current && current.threadId === state.selected ? current : null,
    );
  }, [state.selected]);
  const selectingForThread =
    !!forwardSelection && forwardSelection.threadId === state.selected;
  const selectedForwardIds = useMemo(
    () => new Set(selectingForThread ? forwardSelection.ids : []),
    [selectingForThread, forwardSelection],
  );
  const selectedForwardMessages = useMemo(
    () =>
      selectingForThread
        ? state.messages.filter(
            (m) => selectedForwardIds.has(m.id) && canForwardMessage(m),
          )
        : [],
    [selectingForThread, state.messages, selectedForwardIds],
  );
  function toggleForwardSelect(message: NativeMessage) {
    if (!canForwardMessage(message)) return;
    setForwardSelection((current) => {
      if (!current || current.threadId !== message.threadId) {
        return { threadId: message.threadId, ids: [message.id] };
      }
      if (current.ids.includes(message.id)) {
        return {
          ...current,
          ids: current.ids.filter((id) => id !== message.id),
        };
      }
      if (current.ids.length >= 100) return current;
      return { ...current, ids: [...current.ids, message.id] };
    });
  }
  const [attachmentSendError, setAttachmentSendError] = useState<{ target: string; message: string } | null>(null);
  const draftMentions = mentionDrafts[draftKey] ?? EMPTY_MENTIONS;
  const allowAllMention = canMentionAll(state.selectedGroup, state.selected);
  const allMentionBlocked = draftMentions.some(token => token.userId === null) && !allowAllMention;
  const inlineCapable = state.capabilities.inlineTextMentions === true && !!state.selected?.endsWith("@chatroom");
  const inlineEditor = inlineCapable || draftMentions.length > 0;
  function changeDraft(text: string, tokens: MentionToken[] = []) {
    draftsNow.current = { ...draftsNow.current, [draftKey]: text };
    setDrafts(values => ({ ...values, [draftKey]: text }));
    setMentionDrafts(values => ({ ...values, [draftKey]: tokens }));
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
    setMentionDrafts(values => ({ ...values, [draftKey]: validMentions ? saved ? saved.mentionTokens ?? [] : values[draftKey] ?? [] : [] }));
    setMentionProblems(values => ({ ...values, [draftKey]: !validMentions }));
    setReplyDrafts((values) => {
      const next = { ...values };
      delete next[draftKey];
      return next;
    });
    pendingQuote.current = saved?.quote;
    setQuoteRestoring(!!saved?.quote);
    setDrafts((values) => ({
      ...values,
      [draftKey]:
        typeof saved?.text === "string" ? saved.text : values[draftKey] ?? "",
    }));
    setDraftReady(draftKey);
    if (saved?.quote) {
      const quote = saved.quote;
      let resolved = false;
      const existing = state.messages.find(
        (message) => message.id === quote.messageId,
      );
      void (
        existing
          ? Promise.resolve(existing)
          : session.client.message(account, quote.messageId)
      )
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
  const reply =
    savedReply &&
    (state.messages.find((message) => message.id === savedReply.id) ??
      savedReply);
  const replyInvalid =
    !!reply &&
    (!canReply(reply) ||
      reply.serverId !== savedReply?.serverId ||
      state.capabilities.quotedTextSend !== true);
  useEffect(() => {
    if (draftReady !== draftKey || !state.account || !state.selected) return;
    if (mentionProblems[draftKey]) return;
    const quote = savedReply?.serverId
      ? { messageId: savedReply.id, serverId: savedReply.serverId }
      : pendingQuote.current;
    connection.cache.writeState(
      state.account,
      state.selected,
      draft || quote ? { text: draft, ...(quote && { quote }), ...(draftMentions.length > 0 && { mentionTokens: draftMentions }) } : null,
      "drafts",
    );
  }, [
    connection,
    draftReady,
    draftKey,
    draft,
    savedReply,
    quoteRestoring,
    state.account,
    state.selected,
    draftMentions,
    mentionProblems,
  ]);
  const leftGroup = state.selectedGroup?.isInGroup === false;
  const active = account?.authenticated !== false && !leftGroup;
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
  async function simulate(op: Record<string, unknown>) {
    try {
      await control({ account: state.account, ...op });
      setSimStatus(t("main.scenarioApplied"));
    } catch {
      setSimStatus(t("main.scenarioControlFailed"));
    }
  }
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
      pendingQuote.current
      || mentionProblems[draftKey]
      || allMentionBlocked
    )
      return;
    const stickerAccount = state.account, stickerConversation = state.selected, stagedSticker = stickerDraft, stagedCard = contactCardDraft;
    const batch = attachments.files.length ? connection.attachmentDrafts.claim(state.account, state.selected) : null;
    if (attachments.files.length && !batch) return;
    const outbox = batch ? connection.mediaOutbox(batch.account) : null;
    setAttachmentSendError(null);
    if (text.trim()) {
      connection.cache.writeState(
        state.account,
        state.selected,
        null,
        "drafts",
      );
      changeDraft("");
      clearReply();
    }
    const beforeTextSendKeys = text.trim()
      ? new Set(session.snapshot().sends.map((item) => item.key))
      : null;
    const beforeMediaKeys = outbox
      ? new Set(outbox.snapshot().map((item) => item.key))
      : null;
    void (text.trim() ? session.send(text, reply, draftMentions) : Promise.resolve(true)).then(async (queued) => {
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
          !session.snapshot().sends.some(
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
          !outbox.snapshot().some(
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
        const stickerAccepted =
          !!stagedSticker && !stickerDraftsNow.current[draftKey]?.error;
        const cardAccepted =
          !!stagedCard && !contactCardDraftsNow.current[draftKey]?.error;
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
        setDrafts(values => ({ ...values, [draftKey]: text }));
        setMentionDrafts(values => ({ ...values, [draftKey]: draftMentions }));
        if (reply)
          setReplyDrafts((replies) =>
            replies[draftKey] ? replies : { ...replies, [draftKey]: reply },
          );
      }
    }).catch(error => {
      if (batch) connection.attachmentDrafts.finish(batch, false);
      setAttachmentSendError({ target: draftKey, message: readableError(error) });
    });
  }
  function acknowledgeComposer() {
    if (state.account && state.selected)
      void session.readOnInteraction(state.account, state.selected);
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
  function select(id: string, mode: "push" | "replace" = "push", keepInfo = true) {
    // Commit the selected composer within the click gesture, including on mobile.
    // History continues loading without delaying focus or stealing it later.
    flushSync(() => {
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
      const request = requests.items.find(
        (item) =>
          item.peerId === contact.id && !item.isContact && item.actionable,
      );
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
  const selectedThread = state.selected
    ? state.threads.find((thread) => thread.id === state.selected)
    : undefined;
  const unreadCounts = useMemo(() => conversationUnreadCounts(state.threads), [state.threads]);
  const search = query.toLowerCase();
  const threads = orderThreads(useThreadPinPreview(connection, state.account!, state.threads)).filter((thread) => {
    if (categories.length) {
      const category = conversationCategory(thread);
      if (!category || !categories.includes(category)) return false;
    }
    return name(thread.id).toLowerCase().includes(search) ||
      (thread.id.endsWith("@chatroom") && thread.id.toLowerCase().includes(search));
  });
  const firstPinned = threads.find((thread) => thread.pinned === true)?.id;
  const callPeerName = callTargetThreadId ? name(callTargetThreadId) : t("calls.activeCallFallback");
  const callChatUnread = Boolean(
    callTargetThreadId &&
      (state.threads.find((item) => item.id === callTargetThreadId)?.unreadCount ?? 0) > 0,
  );
  const effectiveCallSplitWidth = clampSplitChatWidth(
    callSplitWidth,
    typeof window !== "undefined" ? window.innerWidth : 1280,
  );
  const toggleCallSplitChat = () => {
    if (!callSplitActive && callTargetThreadId) {
      if (state.selected !== callTargetThreadId || view.name === "friend-requests") {
        select(callTargetThreadId);
      }
      setCallSplitChat(true);
    } else {
      setCallSplitChat(false);
    }
  };
  const onSplitResizerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    event.currentTarget.setPointerCapture(event.pointerId);
    setResizingCallSplit(true);
    callSplitDragRef.current = {
      id: event.pointerId,
      startX: event.clientX,
      startWidth: effectiveCallSplitWidth,
      latestWidth: effectiveCallSplitWidth,
    };
  };
  const onSplitResizerMove = (event: ReactPointerEvent<HTMLDivElement>) => {
    const drag = callSplitDragRef.current;
    if (!drag || drag.id !== event.pointerId) return;
    const next = clampSplitChatWidth(drag.startWidth + (drag.startX - event.clientX), window.innerWidth);
    drag.latestWidth = next;
    setCallSplitWidth(next);
  };
  const endSplitResize = (event: ReactPointerEvent<HTMLDivElement>) => {
    const drag = callSplitDragRef.current;
    if (!drag || drag.id !== event.pointerId) return;
    callSplitDragRef.current = null;
    setResizingCallSplit(false);
    if (event.type === "pointerup") {
      saveSplitWidth(drag.latestWidth);
    }
  };
  return (
    <div
      className={`shell ${mobile ? "mobile-chat" : ""} ${callStageOpen ? "call-stage-open" : ""} ${callSplitActive ? "call-split-open" : ""}`}
      style={
        callSplitActive
          ? ({ "--call-split-width": `${effectiveCallSplitWidth}px` } as CSSProperties)
          : undefined
      }
    >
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
        <div
          className={`call-split-resizer ${resizingCallSplit ? "is-dragging" : ""}`}
          role="separator"
          aria-orientation="vertical"
          aria-label={t("calls.resizeChatPane")}
          tabIndex={0}
          onPointerDown={onSplitResizerDown}
          onPointerMove={onSplitResizerMove}
          onPointerUp={endSplitResize}
          onPointerCancel={endSplitResize}
          onLostPointerCapture={() => {
            callSplitDragRef.current = null;
            setResizingCallSplit(false);
          }}
          onKeyDown={(event) => {
            if (event.key === "ArrowLeft") {
              event.preventDefault();
              const next = clampSplitChatWidth(effectiveCallSplitWidth + 24, window.innerWidth);
              setCallSplitWidth(next);
              saveSplitWidth(next);
            } else if (event.key === "ArrowRight") {
              event.preventDefault();
              const next = clampSplitChatWidth(effectiveCallSplitWidth - 24, window.innerWidth);
              setCallSplitWidth(next);
              saveSplitWidth(next);
            }
          }}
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
      ) : (
        <main className="workspace">
        <header className="chat-header">
          <Button
            icon="back"
            label={t("main.backConversations")}
            className="back-btn"
            onClick={() => router.up(listRoute)}
          />
          {state.selected && state.account && (
            <ConversationAvatar
              connection={connection}
              account={state.account}
              username={state.selected}
              name={selectedName}
              members={
                state.threads.find((thread) => thread.id === state.selected)
                  ?.avatarMembers
              }
            />
          )}
          <div className="chat-heading">
            <h2>{selectedName || "AgentWechat"}</h2>
            <p>
              {state.selected === "filehelper"
                ? t("main.notesYourself")
                : state.selected
                ? state.selected.endsWith("@chatroom")
                  ? t("main.groupConversation")
                  : t("main.wechatConversation")
                : t("main.chooseConversation")}
            </p>
          </div>
          <div className="header-actions">
            {callController && !callSplitActive && (
              <CallHeaderActions
                controller={callController}
                threadId={state.selected}
                threadName={selectedName}
                ownUsername={account?.ownUsername}
                resolveName={name}
                onOpenGroupPicker={(callType) =>
                  setGroupCallPicker({
                    groupId: state.selected!,
                    groupName: selectedName,
                    callType,
                  })
                }
              />
            )}
            <Button
              icon="search"
              label={t("main.findConversation")}
              onClick={() => {
                setFind(!find);
                setInChat("");
              }}
            />
            <Button
              icon="panel"
              label={t("main.conversationDetails")}
              onClick={() =>
                details
                  ? router.up(chatRoute(view.name === "info" ? view.thread : state.selected!))
                  : state.selected && router.push({ name: "info", ...here, thread: state.selected })
              }
            />
            {callSplitActive && (
              <Button
                icon="close"
                label={t("calls.closeChat")}
                onClick={closeCallSplitChat}
              />
            )}
          </div>
          {find && (
            <label className="search conversation-search">
              <input
                aria-label={t("main.findChat")}
                placeholder={t("main.findChat2")}
                autoFocus
                maxLength={64}
                value={inChat}
                onChange={(e) => setInChat(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Escape") {
                    setInChat("");
                    setFind(false);
                  }
                }}
              />
            </label>
          )}
        </header>
        {callController && state.account && (
          <CallInlineBanners
            connection={connection}
            account={state.account}
            controller={callController}
            selectedThreadId={state.selected}
            resolveName={name}
          />
        )}
        {localHubBanner ? (
          <div className="banner" role="alert">
            {localHubBanner}
            <button
              type="button"
              onClick={() => {
                setFocusTroubleshoot(true);
                router.push({ name: "settings", ...here });
              }}
            >
              {t("main.troubleshoot")}
            </button>
          </div>
        ) : state.error ? (
          <div className="banner" role="alert">
            {state.error}
            <button
              onClick={() => {
                session.clearError();
                void session.refresh().catch(() => {});
              }}
            >
              {t("main.refresh")}
            </button>
          </div>
        ) : null}
        {shownNotice && routeThread && (
          <div className="banner route-notice" role="status">
            {shownNotice}
            <button onClick={dismissNotice}>{t("main.dismiss")}</button>
          </div>
        )}
        {leftGroup && (
          <div className="banner">
            {t("main.noLongerGroupCachedHistory")}
          </div>
        )}
        {account?.authenticated === false && (
          <div className="banner">
            {t("main.signWechatAgainSendMessages")}
            <button onClick={() => switchAccount}>{t("main.sign")}</button>
          </div>
        )}
        {simulator && (
          <details className="simulator-tools">
            <summary>{t("main.simulatorControls")}</summary>
            <div className="sim-controls">
              <input
                aria-label={t("main.syntheticIncomingText")}
                value={simBody}
                onChange={(e) => setSimBody(e.target.value)}
              />
              <button
                onClick={() =>
                  void simulate({
                    op: "inbound",
                    peer: state.selected || "sim_mei",
                    body: simBody,
                  })
                }
              >
                {t("main.receiveMessage")}
              </button>
              <button
                onClick={() =>
                  void simulate({
                    op: "inbound",
                    peer: state.selected || "sim_mei",
                    body: simBody,
                    self_sent: true,
                  })
                }
              >
                {t("main.sendPhone")}
              </button>
              <button
                onClick={() =>
                  void simulate({
                    op: "advertise_image",
                    peer: state.selected || "sim_mei",
                  })
                }
              >
                {t("main.unavailableImage")}
              </button>
              {["image", "file", "video", "voice", "sticker"].map((kind) => (
                <button
                  key={kind}
                  disabled={
                    kind !== "sticker" &&
                    (!Array.isArray(state.capabilities.mediaKinds) ||
                      !state.capabilities.mediaKinds.includes(kind))
                  }
                  onClick={() =>
                    void simulate({
                      op: "receive_media",
                      peer: state.selected || "sim_mei",
                      kind,
                    })
                  }
                >
                  {t("main.receive", { kind })}
                </button>
              ))}
              <button
                onClick={() =>
                  void simulate({ op: "send_fault", fault: "reject" })
                }
              >
                {t("main.rejectNextSend")}
              </button>
              <button
                onClick={() =>
                  void simulate({
                    op: "send_fault",
                    fault: "lost_acknowledgment",
                  })
                }
              >
                {t("main.loseNextAcknowledgment")}
              </button>
            </div>
            <p role="status">
              {simStatus ||
                t("main.syntheticUpstreamOnlyNoOfficial")}
            </p>
          </details>
        )}
        <ConversationNavigation
          key={`${state.account}:${state.selected}`}
          session={session}
          closeSearch={() => setInChat("")}
        >
          <ReplyContext.Provider
            value={{
              enabled: active && state.capabilities.quotedTextSend === true,
              reply(message) {
                if (
                  message.accountId !== state.account ||
                  message.threadId !== state.selected ||
                  !canReply(message)
                )
                  return;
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
                enabled: active && state.capabilities.messageForward === true,
                selecting: selectingForThread,
                selectedIds: selectedForwardIds,
                forwardOne(message) {
                  if (
                    message.accountId !== state.account ||
                    !canForwardMessage(message)
                  )
                    return;
                  setForwardDialog({
                    sourceThreadId: message.threadId,
                    messages: [message],
                    initialMode: "separate",
                  });
                },
                startSelect(message) {
                  if (
                    message.accountId !== state.account ||
                    message.threadId !== state.selected ||
                    !canForwardMessage(message)
                  )
                    return;
                  setForwardSelection({
                    threadId: message.threadId,
                    ids: [message.id],
                  });
                },
                toggleSelect: toggleForwardSelect,
              }}
            >
            <PhotoViewer
              connection={connection}
              route={{
                id: route.name === "media" ? route.message : null,
                open: (message) =>
                  state.selected &&
                  router.push({ name: "media", ...here, thread: state.selected, message }),
                move: (message) =>
                  state.selected &&
                  router.replace({ name: "media", ...here, thread: state.selected, message }),
                close: () => state.selected && router.up(chatRoute(state.selected)),
                showMessage: (message) =>
                  state.selected &&
                  router.replace({ name: "message", ...here, thread: state.selected, message }),
                missing: () =>
                  state.selected &&
                  fallBack(t("main.photoOrVideoNotAvailable"), chatRoute(state.selected)),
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
                <section
                  className="conversation"
                  aria-label={t("main.conversation")}
                >
                  <ConversationScroll
                    key={`${state.account}:${state.selected}:${!!(
                      find && inChat.trim()
                    )}`}
                    searching={!!(find && inChat.trim())}
                    position={
                      state.account && state.selected && view.name !== "message"
                        ? {
                            cache: connection.cache,
                            account: state.account,
                            thread: state.selected,
                          }
                        : undefined
                    }
                    history={{
                      hasMore: !!state.nextMessages,
                      loading: state.loading,
                      load: () => session.older(),
                    }}
                    leading={
                      state.messages[0] ? (
                        <MessageDate value={state.messages[0].createdAt} />
                      ) : null
                    }
                  >
                    {find &&
                    inChat.trim() &&
                    state.account &&
                    state.selected ? (
                      <SearchResults
                        key={`${state.account}:${state.selected}`}
                        connection={connection}
                        account={state.account}
                        thread={state.selected}
                        query={inChat}
                        name={name}
                        close={() => setInChat("")}
                      />
                    ) : (
                      <>
                        {state.messages.map((m, index) => {
                          const canSelect = canForwardMessage(m);
                          const isChecked = selectedForwardIds.has(m.id);
                          const messageNode = (
                            <Message
                              message={m}
                              thread={
                                selectedThread?.id === m.threadId
                                  ? selectedThread
                                  : undefined
                              }
                              connection={connection}
                              name={name}
                              ownUsername={account?.ownUsername}
                              onOpenSenderCard={
                                selectingForThread
                                  ? undefined
                                  : openMessageSenderCard
                              }
                              onOpenContactCard={
                                selectingForThread
                                  ? undefined
                                  : (messageId, summary) =>
                                      setRequestSelection({
                                        card: { messageId, summary },
                                      })
                              }
                            />
                          );
                          return (
                            <ConversationItem key={m.id} messageId={m.id}>
                              {selectingForThread ? (
                                <div
                                  className={`message-select-row${canSelect ? " is-selectable" : ""}${isChecked ? " is-selected" : ""}`}
                                  onClick={(event) => {
                                    if (
                                      !canSelect ||
                                      (event.target as HTMLElement).closest(
                                        "button, a, input",
                                      )
                                    )
                                      return;
                                    toggleForwardSelect(m);
                                  }}
                                >
                                  <button
                                    type="button"
                                    role="checkbox"
                                    aria-checked={isChecked}
                                    aria-label={t("forward.selectMessage")}
                                    disabled={!canSelect}
                                    className="message-select-check"
                                    onClick={() => toggleForwardSelect(m)}
                                  >
                                    {isChecked && <Icon name="check" />}
                                  </button>
                                  {messageNode}
                                </div>
                              ) : (
                                messageNode
                              )}
                              {state.messages[index + 1] &&
                                date(m.createdAt).toDateString() !==
                                  date(
                                    state.messages[index + 1].createdAt,
                                  ).toDateString() && (
                                  <MessageDate
                                    value={state.messages[index + 1].createdAt}
                                  />
                                )}
                            </ConversationItem>
                          );
                        })}
                        {state.sends
                          .filter(
                            (s) =>
                              s.threadId === state.selected &&
                              !s.dismissed &&
                              s.intent?.state !== "cancelled",
                          )
                          .map((s) => (
                            <ConversationItem
                              key={s.key}
                              messageId={`pending:${s.key}`}
                            >
                              <Pending
                                send={s}
                                check={() => session.checkSend(s.key)}
                                cancel={() => session.cancelSend(s.key)}
                                dismiss={() => session.dismissSend(s.key)}
                              />
                            </ConversationItem>
                          ))}
                        <ConversationItem messageId="pending-media">
                          {state.account && (
                            <PendingAttachments
                              key={state.account}
                              connection={connection}
                              account={state.account}
                              threadId={state.selected}
                              messages={state.messages}
                            />
                          )}
                          {!state.loading &&
                            state.selected &&
                            state.messages.length === 0 && (
                              <p className="empty-chat">
                                {t("main.startConversation")}
                              </p>
                            )}
                        </ConversationItem>
                      </>
                    )}
                  </ConversationScroll>
                  <div className="composer-wrap">
                    {selectingForThread ? (
                      <ForwardSelectionBar
                        selectedMessages={selectedForwardMessages}
                        onForwardSeparate={() => {
                          if (!state.selected || selectedForwardMessages.length === 0) return;
                          setForwardDialog({
                            sourceThreadId: state.selected,
                            messages: selectedForwardMessages,
                            initialMode: "separate",
                          });
                        }}
                        onForwardCombine={() => {
                          if (!state.selected || selectedForwardMessages.length === 0) return;
                          setForwardDialog({
                            sourceThreadId: state.selected,
                            messages: selectedForwardMessages,
                            initialMode: "combine",
                          });
                        }}
                        onCancel={() => setForwardSelection(null)}
                      />
                    ) : (
                    <div className="composer" ref={composerInput}>
                      {state.account && stickerDraft && <StickerDraftPreview connection={connection} account={state.account} draft={stickerDraft} remove={() => putSticker(draftKey)} />}
                      {state.account && contactCardDraft && (
                        <ContactCardDraftPreview
                          connection={connection}
                          account={state.account}
                          draft={contactCardDraft}
                          remove={() => putContactCard(draftKey)}
                        />
                      )}
                      {!reply && pendingQuote.current && (
                        <div className="composer-reply">
                          <span className="reply-source">
                            {quoteRestoring
                              ? t("main.loadingReply")
                              : t("main.quotedMessageUnavailable")}
                          </span>
                          <Button
                            icon="close"
                            label={t("main.removeReply")}
                            onClick={clearReply}
                          />
                        </div>
                      )}
                      {reply && (
                        <ReplyPreview
                          message={reply}
                          name={name}
                          invalid={replyInvalid}
                          cancel={clearReply}
                        />
                      )}
                      <AttachmentTray draft={attachments}
                        remove={id => { connection.attachmentDrafts.remove(state.account!, state.selected!, id); focusMessage(); }}
                        quality={original => connection.attachmentDrafts.quality(state.account!, state.selected!, original ? "original" : "normal")} />
                      {attachmentSendError?.target === draftKey && <p className="attachment-error" role="alert">{attachmentSendError.message}</p>}
                      {attachments.files.length > 0 && reply && !draft.trim() && <p className="field-help">{t("main.writeTextQuotedReplyFiles")}</p>}
                      {inlineEditor && state.account && state.selected ? <MentionEditor
                        key={draftKey} connection={connection} account={state.account} thread={state.selected} inputRef={mentionInput}
                        value={draft} tokens={draftMentions} disabled={!active} allowMentions={inlineCapable && active}
                        canMentionAll={allowAllMention}
                        openRequest={mentionOpen} placeholder={t("main.message", { selectedName })} onChange={changeDraft} onSend={send} onFocus={acknowledgeComposer} onEscape={clearReply}
                      /> : <textarea
                        ref={messageInput}
                        aria-label={t("main.message2")}
                        onFocus={acknowledgeComposer}
                        onClick={acknowledgeComposer}
                        onCompositionStart={() => {
                          composing.current = true;
                        }}
                        onCompositionEnd={() => {
                          composing.current = false;
                        }}
                        onBlur={() => {
                          composing.current = false;
                        }}
                        rows={2}
                        placeholder={
                          state.selected
                            ? t("main.message", { selectedName })
                            : t("main.chooseConversation")
                        }
                        value={draft}
                        disabled={!state.selected || !active}
                        onChange={(e) => changeDraft(e.target.value)}
                        onKeyDown={(e) => {
                          // WebKit can end composition before its confirming Enter.
                          // Leave IME keys untouched so candidate selection keeps working.
                          if (
                            e.defaultPrevented ||
                            composing.current ||
                            e.nativeEvent.isComposing ||
                            e.nativeEvent.keyCode === 229
                          ) {
                            return;
                          }
                          if (e.key === "Escape" && reply) {
                            e.preventDefault();
                            clearReply();
                            return;
                          }
                          if (e.key === "Enter" && !e.shiftKey) {
                            e.preventDefault();
                            if (!e.repeat) send();
                          }
                        }}
                      />}
                      {mentionProblems[draftKey] && (
                        <p className="mention-error" role="alert">
                          {richText("main.mentionRestoreFailed", {
                            action: (
                              <button
                                onClick={() => {
                                  setMentionProblems((values) => ({
                                    ...values,
                                    [draftKey]: false,
                                  }));
                                  changeDraft(draft);
                                }}
                              >
                                {t("main.keepOnlyText")}
                              </button>
                            ),
                          })}
                        </p>
                      )}
                      {allMentionBlocked && (
                        <p className="mention-error" role="alert">
                          {allMentionProblem(state.selectedGroup, state.selected)}{" "}
                          <button
                            type="button"
                            onClick={() => {
                              const next = removeAllMentions(draft, draftMentions);
                              changeDraft(next.text, next.tokens);
                            }}
                          >
                            {t("main.removeEveryone")}
                          </button>{" "}
                          <button
                            type="button"
                            disabled={!active || state.opening}
                            onClick={() => {
                              void session
                                .refreshConversations(
                                  state.account,
                                  false,
                                  state.selected ?? undefined,
                                )
                                .catch(() => {});
                            }}
                          >
                            {t("main.refresh")}
                          </button>
                        </p>
                      )}
                      <div className="composer-bottom">
                        <div className="composer-tools" role="group" aria-label={t("main.messageActions")}>
                          {state.account && state.capabilities.stickers === true && (
                            <StickerPicker
                              key={`sticker:${JSON.stringify([state.account, state.selected])}`}
                              connection={connection}
                              account={state.account}
                              enabled={active && !!state.selected && !stickerDraft?.busy}
                              stage={(draft) => {
                                putSticker(draftKey, draft);
                                focusMessage();
                              }}
                            />
                          )}
                          {state.account && <AttachmentPicker key={`attachment:${JSON.stringify([state.account, state.selected])}`} connection={connection} account={state.account} threadId={state.selected}
                            composerRef={composerInput} mediaKinds={Array.isArray(state.capabilities.mediaKinds) ? state.capabilities.mediaKinds : []}
                            capabilities={state.capabilities}
                            focusMessage={focusMessage}
                            enabled={active && !attachments.submission && Array.isArray(state.capabilities.mediaKinds) && state.capabilities.mediaKinds.length > 0} />}
                          <Button icon="mention" label={t("main.mentionSomeone")}
                            title={!state.selected?.endsWith("@chatroom") ? t("main.mentionsAvailableGroupChats") : !inlineCapable ? t("main.updateHubUseInlineMentions") : t("main.mentionSomeone")}
                            disabled={!inlineCapable || !active} onClick={() => setMentionOpen(value => value + 1)} />
                          {state.account && state.capabilities.contactCardSend === true && (
                            <ContactCardPicker
                              key={`contact-card:${JSON.stringify([state.account, state.selected])}`}
                              connection={connection}
                              account={state.account}
                              enabled={active && !!state.selected && !contactCardDraft?.busy}
                              stage={(draft) => {
                                putContactCard(draftKey, draft);
                                focusMessage();
                              }}
                            />
                          )}
                        </div>
                        {simulator && <span className="composer-hint">{t("main.messagesStaySimulator")}</span>}
                        <ComposerHelp label={t("main.keyboardShortcuts")}><span><kbd>Enter</kbd> {t("main.send")}</span><span><kbd>Shift</kbd> + <kbd>Enter</kbd> {t("main.newLine")}</span></ComposerHelp>
                        <button
                          className="send-btn"
                          disabled={
                            !state.selected ||
                            (!draft.trim() && !attachments.files.length && !stickerDraft && !contactCardDraft) ||
                            !!stickerDraft?.busy ||
                            !!contactCardDraft?.busy ||
                            (!draft.trim() && !!reply) ||
                            !!attachments.submission ||
                            !active ||
                            !!pendingQuote.current ||
                            replyInvalid || mentionProblems[draftKey] || allMentionBlocked
                          }
                          onClick={send}
                        >
                          {t("main.send2")} <Icon name="send" />
                        </button>
                      </div>
                    </div>
                    )}
                  </div>
                </section>
                {details && state.selected && (
                  <Details
                    key={`${state.account}:${state.selected}`}
                    connection={connection}
                    threadId={state.selected}
                    name={selectedName}
                    onShareCard={(target) => setShareCardTarget(target)}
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
                  request:
                    requests.items.find(
                      (item) => item.id === requestSelection.request.id,
                    ) ?? requestSelection.request,
                }
              : requestSelection
          }
          close={() => setRequestSelection(null)}
          changed={() => {
            requests.refresh();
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
      {forwardDialog && state.account && (
        <ForwardMessagesDialog
          connection={connection}
          account={state.account}
          sourceThreadId={forwardDialog.sourceThreadId}
          messages={forwardDialog.messages}
          initialMode={forwardDialog.initialMode}
          attempts={forwardAttempts.current}
          resolveName={name}
          close={() => setForwardDialog(null)}
          forwarded={(destination) => {
            setForwardSelection(null);
            void session.refresh().catch(() => {});
            select(destination);
          }}
        />
      )}


      {accountMenu && (
        <div
          className="account-menu"
          role="dialog"
          aria-label={t("main.switchAccount")}
        >
          <div className="eyebrow">{t("main.wechatAccounts")}</div>
          {state.accounts.map((a) => (
            <button
              key={a.id}
              className={`account-option ${
                a.id === state.account ? "selected" : ""
              }`}
              onClick={() => {
                setAccountMenu(false);
                if (a.authenticated) router.push({ name: "chats", server: here.server, account: a.id });
                else switchAccount();
              }}
            >
              <HubAvatar
                connection={connection}
                account={a.id}
                username={a.ownUsername}
                name={a.alias || a.id}
              />
              <span>
                <strong>{a.alias || a.id}</strong>
                <small>
                  {a.authenticated
                    ? t("main.signed")
                    : t("main.signNeeded")}
                </small>
              </span>
            </button>
          ))}
          <button
            className="account-option account-action"
            disabled={addingAccount}
            onClick={() => {
              setAccountMenu(false);
              addAccount();
            }}
          >
            <Icon name="plus" />{" "}
            <span>
              {addingAccount
                ? t("main.opening")
                : t("main.addWechatAccount")}
            </span>
          </button>
          <button
            className="account-option account-action"
            onClick={() => switchAccount()}
          >
            <Icon name="people" />{" "}
            <span>{t("main.chooseAccount")}</span>
          </button>
        </div>
      )}
      {newChat && state.account && (
        <NewChat
          key={state.account}
          connection={connection}
          account={state.account}
          close={() => router.up(view)}
          open={(id) => select(id, "replace")}
        />
      )}
      {settings && (
        <div className="overlay-backdrop" onClick={() => router.up(view)}>
          <section
            className="modal settings-modal"
            role="dialog"
            aria-modal="true"
            aria-label={t("main.settings")}
            onClick={(e) => e.stopPropagation()}
          >
            <div className="modal-head">
              <h2>{t("main.settings")}</h2>
              <Button
                icon="close"
                label={t("main.closeSettings")}
                onClick={() => router.up(view)}
              />
            </div>
            <div className="modal-body">
              <label className="setting">
                {t("main.appearance")}
                <select
                  value={theme}
                  onChange={(e) => setTheme(e.target.value)}
                >
                  <option value="system">{t("main.system")}</option>
                  <option value="light">{t("main.light")}</option>
                  <option value="dark">{t("main.dark")}</option>
                </select>
              </label>
              <label className="setting">
                {t("main.language")}
                <LanguageSelect />
              </label>
              <div className="setting">
                <span>
                  agent-wechat hub<small>{connection.endpoint}</small>
                </span>
                {simulator
                  ? t("main.simulator2")
                  : isLocalActive && localHubStatus?.state === "starting"
                    ? t("desktopUi.localHubStarting")
                    : isLocalActive && localHubStatus?.state === "official_conflict"
                      ? t("desktopUi.localHubPaused")
                      : isLocalActive &&
                          (localHubStatus?.state === "stopped" ||
                            localHubStatus?.state === "crashed" ||
                            localHubStatus?.state === "failed")
                        ? t("desktopUi.localHubStopped")
                        : state.connected
                          ? t("main.connected")
                          : state.reconnecting
                            ? t("main.reconnecting")
                            : state.error
                              ? t("main.unreachable")
                              : t("main.connecting")}
              </div>
              {desktop && (
                <>
                  <DesktopPreferences
                    onConnection={onConnect}
                    onDisconnect={() => disconnect(false)}
                    focusTroubleshoot={focusTroubleshoot}
                    issueUrl={supportIssueUrl}
                  />
                  <button className="secondary" onClick={() => disconnect(false)}>{t("main.switchHub")}</button>
                </>
              )}
              {state.account && (
                <LocalCacheSettings
                  connection={connection}
                  account={state.account}
                />
              )}
              <div className="setting settings-accounts">
                <span>{t("main.accounts")}</span>
                <button className="secondary" onClick={() => switchAccount()}>
                  {t("main.manage2")}
                </button>
              </div>
              {account && (
                <AccountSettings
                  key={account.id}
                  connection={connection}
                  account={account}
                  signedOut={() => {
                    session.deactivate(account.id);
                    switchAccount(true);
                  }}
                  removed={() => {
                    session.deactivate(account.id);
                    void connection.clearCache(account.id);
                    switchAccount(true);
                  }}
                />
              )}
              <SupportSettingsLinks issueUrl={supportIssueUrl} />
            </div>
          </section>
        </div>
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
  return <><App />{desktop && <DesktopUpdates notice />}</>;
}
createRoot(document.getElementById("root")!).render(<Root />);
