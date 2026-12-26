import { useCallback, useEffect, useRef, useState } from "react";
import type { Connection } from "./connection.ts";
import { desktop, desktopCallActions, desktopNotifications, notificationRoute, type DesktopCallAction, type NotificationTarget } from "./desktop.ts";
import { isOnReminderChatRoute } from "./message-reminders-helpers.ts";
import { router, type Router } from "./router.ts";
import { formatRoute, type Route } from "./routes.ts";

const NOTIFICATION_OPEN_TIMEOUT_MS = 15_000;

/** Pending due-reminder jump when a clicked desktop reminder notification carries no local `messageId`. */
export type DesktopReminderJump = {
  /** Monotonic sequence so repeated clicks for the already-open chat still trigger a jump. */
  id: number;
  accountId: string;
  threadId: string;
  serverId: string;
};

/** Desktop notification click state consumed by `Chats` / `RouteMessage` / `useReminderWorkflow`. */
export type DesktopNotificationState = {
  /** Monotonic click counter so clicking a notification for the already-open message still re-reveals it. */
  attempt: number;
  /** Route hash opened by a reminder notification with a local `messageId`, so a missing target uses reminder wording. */
  reminderMessageHash: string | null;
  /** Pending server-ID reminder jump when a reminder notification had no local `messageId`. */
  pendingReminderJump: DesktopReminderJump | null;
  /** Clears a pending reminder jump once `Chats` has started it. */
  consumePendingReminderJump: (id: number) => void;
};

/**
 * Classifies a clicked desktop notification target into its destination route plus any
 * reminder fallback metadata:
 * - Regular notifications open their route with no reminder metadata.
 * - Due-reminder notifications with a resolved local `messageId` open the `message` route
 *   and tag its hash so missing-message fallback uses the reminder list's wording.
 * - Due-reminder notifications without a local `messageId` open the original `chat` route
 *   and queue a server-ID jump via `ReminderJumpController`.
 */
export function classifyDesktopNotification(
  target: NotificationTarget,
  attempt: number,
): {
  route: Route;
  reminderMessageHash: string | null;
  pendingReminderJump: DesktopReminderJump | null;
} {
  const route = notificationRoute(target);
  if (!target.reminderServerId) {
    return { route, reminderMessageHash: null, pendingReminderJump: null };
  }
  if (target.messageId) {
    return {
      route,
      reminderMessageHash: formatRoute(route),
      pendingReminderJump: null,
    };
  }
  return {
    route,
    reminderMessageHash: null,
    pendingReminderJump: {
      id: attempt,
      accountId: target.accountId,
      threadId: target.threadId,
      serverId: target.reminderServerId,
    },
  };
}

/**
 * Navigates to a desktop notification's target route and acknowledges the target
 * thread once it is open so a manual unread mark clears on explicit notification
 * opens while automatic session activations (restart, sign-in, reconcile) never
 * clear manual unread marks on their own.
 */
export function openDesktopNotificationRoute(
  connection: Pick<Connection, "session">,
  route: Route,
  nav: Pick<Router, "push" | "hash" | "subscribe"> = router,
): () => void {
  const targetHash = formatRoute(route);
  nav.push(route);
  if (!("thread" in route)) return () => {};

  const { account, thread } = route;
  let done = false;
  let unsubSession: (() => void) | null = null;
  let unsubNav: (() => void) | null = null;
  let timer: ReturnType<typeof setTimeout> | null = null;

  const stop = () => {
    if (done) return;
    done = true;
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
    unsubSession?.();
    unsubNav?.();
  };

  const tryAcknowledge = (): boolean => {
    if (done) return true;
    if (nav.hash() !== targetHash) {
      stop();
      return true;
    }
    const snap = connection.session.snapshot();
    if (snap.account !== account || snap.loading || snap.opening) return false;
    stop();
    if (snap.selected === thread) {
      void connection.session.readOnInteraction(account, thread);
    }
    return true;
  };

  if (!tryAcknowledge()) {
    unsubSession = connection.session.subscribe(() => {
      tryAcknowledge();
    });
    unsubNav = nav.subscribe(() => {
      if (nav.hash() !== targetHash) stop();
    });
    timer = setTimeout(stop, NOTIFICATION_OPEN_TIMEOUT_MS);
  }
  return stop;
}

type DesktopActionsRuntime = {
  enabled?: boolean;
  subscribeMessages?: (connection: Connection, open: (route: Route, target: NotificationTarget) => void) => () => void;
  subscribeCalls?: (connection: Connection, onAction: (action: DesktopCallAction) => void) => () => void;
  nav?: Pick<Router, "push" | "hash" | "subscribe">;
};

/**
 * In the desktop app, opens the chat or message a notification or call action names,
 * tracks due-reminder fallback/jump metadata on the same click path, and answers calls
 * when requested once the offer arrives (for at most six seconds).
 */
export function useDesktopActions(connection: Connection, currentRoute: Route, runtime?: DesktopActionsRuntime): DesktopNotificationState {
  const [state, setState] = useState<{
    attempt: number;
    reminderMessageHash: string | null;
    pendingReminderJump: DesktopReminderJump | null;
  }>({
    attempt: 0,
    reminderMessageHash: null,
    pendingReminderJump: null,
  });
  const attemptRef = useRef(0);
  const enabled = runtime?.enabled ?? desktop;
  const subscribeMessages = runtime?.subscribeMessages ?? desktopNotifications;
  const subscribeCalls = runtime?.subscribeCalls ?? desktopCallActions;
  const nav = runtime?.nav ?? router;

  const connectionRef = useRef(connection);
  useEffect(() => {
    if (connectionRef.current === connection) return;
    connectionRef.current = connection;
    setState((prev) => (prev.reminderMessageHash || prev.pendingReminderJump ? { ...prev, reminderMessageHash: null, pendingReminderJump: null } : prev));
  }, [connection]);

  const currentHash = formatRoute(currentRoute);
  const routeAccount = "account" in currentRoute ? currentRoute.account : undefined;
  const routeThread = "thread" in currentRoute ? currentRoute.thread : undefined;
  useEffect(() => {
    setState((prev) => {
      const keepHash = prev.reminderMessageHash === currentHash ? prev.reminderMessageHash : null;
      const keepJump =
        prev.pendingReminderJump &&
        isOnReminderChatRoute(
          { name: currentRoute.name, account: routeAccount, thread: routeThread },
          prev.pendingReminderJump.accountId,
          prev.pendingReminderJump.threadId,
        )
          ? prev.pendingReminderJump
          : null;
      if (keepHash === prev.reminderMessageHash && keepJump === prev.pendingReminderJump) return prev;
      return { ...prev, reminderMessageHash: keepHash, pendingReminderJump: keepJump };
    });
  }, [currentHash, currentRoute.name, routeAccount, routeThread]);

  useEffect(() => {
    if (!enabled) return;
    let cancelPendingOpen: (() => void) | null = null;
    const openRoute = (route: Route) => {
      cancelPendingOpen?.();
      cancelPendingOpen = openDesktopNotificationRoute(connection, route, nav);
    };
    const stopMessages = subscribeMessages(connection, (_route, target) => {
      const attempt = ++attemptRef.current;
      const classified = classifyDesktopNotification(target, attempt);
      openRoute(classified.route);
      setState({
        attempt,
        reminderMessageHash: classified.reminderMessageHash,
        pendingReminderJump: classified.pendingReminderJump,
      });
    });
    let cancelPendingAnswer: (() => void) | null = null;
    const stopCalls = subscribeCalls(connection, (action) => {
      cancelPendingAnswer?.();
      cancelPendingAnswer = null;
      setState((prev) => (prev.reminderMessageHash || prev.pendingReminderJump ? { ...prev, reminderMessageHash: null, pendingReminderJump: null } : prev));
      openRoute({
        name: "chat",
        server: connection.serverId,
        account: action.accountId,
        thread: action.peerId,
      });
      const isAuthenticated = connection.session.snapshot().accounts.some((item) => item.id === action.accountId && item.authenticated);
      if (!isAuthenticated) return;
      const controller = connection.calls(action.accountId);
      controller.start();
      if (action.action === "answer") {
        const answerOptions = { cameraEnabled: action.callType === "video" };
        const tryAnswer = (): boolean => {
          const snap = controller.snapshot();
          if (snap.currentCall || snap.status === "disabled" || snap.status === "unavailable") {
            return true;
          }
          if (snap.status === "ready" && !snap.actionPending && snap.currentOffer?.callId === action.callId) {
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
      cancelPendingOpen?.();
      cancelPendingAnswer?.();
      stopMessages();
      stopCalls();
    };
  }, [connection, enabled, nav, subscribeCalls, subscribeMessages]);

  const consumePendingReminderJump = useCallback((id: number) => {
    setState((prev) => (prev.pendingReminderJump?.id === id ? { ...prev, pendingReminderJump: null } : prev));
  }, []);

  return {
    attempt: state.attempt,
    reminderMessageHash: state.reminderMessageHash,
    pendingReminderJump: state.pendingReminderJump,
    consumePendingReminderJump,
  };
}
