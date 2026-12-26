import { useEffect, useRef } from "react";
import type { HubSession, SessionState } from "./session.ts";
import { messageAvailable } from "./route-targets.ts";
import { formatRoute, type ChatsRoute } from "./routes.ts";
import { useConversationNavigation } from "./conversation-navigation.tsx";

/**
 * Returns the active message route target when `route` is a live `message` route
 * matching the currently activated account and selected conversation. Dialog routes
 * such as `settings` and `new-chat` return `null` so an in-flight reveal unmounts
 * and cancels instead of racing the dialog or forcing navigation back to chat.
 */
export function routeMessageTarget(
  route: ChatsRoute,
  state: Pick<SessionState, "account" | "selected">,
): { account: string; thread: string; message: string; hash: string } | null {
  if (route.name !== "message" || !state.account || state.account !== route.account || state.selected !== route.thread) {
    return null;
  }
  return {
    account: state.account,
    thread: route.thread,
    message: route.message,
    hash: formatRoute(route),
  };
}

/**
 * Scrolls the conversation to the message named by the address and highlights
 * it, once that conversation is open. `missing` runs when the message is not
 * part of this conversation.
 */
export function RouteMessage({
  session,
  account,
  thread,
  message,
  attempt = 0,
  missing,
}: {
  session: HubSession;
  account: string;
  thread: string;
  message: string | null;
  /** Optional trigger counter so clicking a notification for the already-open message re-reveals it. */
  attempt?: number;
  missing: () => void;
}) {
  const navigation = useConversationNavigation();
  const navigationRef = useRef(navigation);
  navigationRef.current = navigation;
  const hasNavigation = Boolean(navigation);
  const report = useRef(missing);
  report.current = missing;
  useEffect(() => {
    if (!message || !hasNavigation || attempt < 0) return;
    const controller = new AbortController();
    void (async () => {
      const available = await messageAvailable(session.client, account, thread, message);
      if (controller.signal.aborted) return;
      if (!available) {
        report.current();
        return;
      }
      const nav = navigationRef.current;
      if (!nav) return;
      const outcome = await nav.reveal(message, { accountId: account, threadId: thread, signal: controller.signal });
      if (controller.signal.aborted) return;
      if (outcome.status === "not_found") report.current();
    })();
    return () => {
      controller.abort();
    };
  }, [session, account, thread, message, hasNavigation, attempt]);
  return null;
}
