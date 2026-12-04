import { useEffect } from "react";
import type { Connection } from "./connection.ts";
import { desktop, desktopCallActions, desktopNotifications } from "./desktop.ts";
import { router } from "./router.ts";

/**
 * In the desktop app, opens the chat a notification or a call action names, and answers the call
 * when the action asks to, once its offer has arrived (for at most six seconds).
 */
export function useDesktopActions(connection: Connection) {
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
}
