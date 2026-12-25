import { useEffect } from "react";
import type { Connection } from "./connection.ts";
import { desktop, desktopCallActions, desktopNotifications } from "./desktop.ts";
import { router, type Router } from "./router.ts";
import { formatRoute, type Route } from "./routes.ts";

const NOTIFICATION_OPEN_TIMEOUT_MS = 15_000;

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

/**
 * In the desktop app, opens the chat a notification or a call action names, and answers the call
 * when the action asks to, once its offer has arrived (for at most six seconds).
 */
export function useDesktopActions(connection: Connection) {
  useEffect(() => {
    if (!desktop) return;
    let cancelPendingOpen: (() => void) | null = null;
    const openRoute = (route: Route) => {
      cancelPendingOpen?.();
      cancelPendingOpen = openDesktopNotificationRoute(connection, route);
    };
    const stopMessages = desktopNotifications(connection, openRoute);
    let cancelPendingAnswer: (() => void) | null = null;
    const stopCalls = desktopCallActions(connection, (action) => {
      cancelPendingAnswer?.();
      cancelPendingAnswer = null;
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
  }, [connection]);
}
