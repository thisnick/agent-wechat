import { useEffect, useRef } from "react";
import type { HubSession, SessionState } from "./session.ts";
import { messageAvailable } from "./route-targets.ts";
import { formatRoute, type ChatsRoute, type ViewRoute } from "./routes.ts";
import { useConversationNavigation } from "./conversation-navigation.tsx";

/**
 * Returns the active message route target when `view` is a `message` view matching
 * the currently activated account and selected conversation, plus `paused` while an
 * overlay dialog route (`settings`, `new-chat`) is shown over it. Keeping
 * `RouteMessage` mounted across dialog routes cancels an unfinished reveal when the
 * dialog opens without repeating an already-completed reveal when the dialog closes.
 */
export function routeMessageTarget(
  route: ChatsRoute,
  view: ViewRoute,
  state: Pick<SessionState, "account" | "selected">,
): { account: string; thread: string; message: string; hash: string; paused: boolean } | null {
  if (view.name !== "message" || !state.account || state.account !== view.account || state.selected !== view.thread) {
    return null;
  }
  return {
    account: state.account,
    thread: view.thread,
    message: view.message,
    hash: formatRoute(view),
    paused: route.name !== "message",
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
  paused = false,
  missing,
}: {
  session: HubSession;
  account: string;
  thread: string;
  message: string | null;
  /** Optional trigger counter so clicking a notification for the already-open message re-reveals it. */
  attempt?: number;
  /** True while an overlay dialog (`settings`, `new-chat`) covers the message view. */
  paused?: boolean;
  missing: () => void;
}) {
  const navigation = useConversationNavigation();
  const navigationRef = useRef(navigation);
  navigationRef.current = navigation;
  const hasNavigation = Boolean(navigation);
  const report = useRef(missing);
  report.current = missing;
  const settledRef = useRef<{ session: HubSession; key: string } | null>(null);
  useEffect(() => {
    if (!message || !hasNavigation || paused || attempt < 0) return;
    const key = JSON.stringify([account, thread, message, attempt]);
    if (settledRef.current?.session === session && settledRef.current.key === key) return;
    const controller = new AbortController();
    void (async () => {
      const available = await messageAvailable(session.client, account, thread, message);
      if (controller.signal.aborted) return;
      if (!available) {
        settledRef.current = { session, key };
        report.current();
        return;
      }
      const nav = navigationRef.current;
      if (!nav) return;
      const outcome = await nav.reveal(message, { accountId: account, threadId: thread, signal: controller.signal });
      if (controller.signal.aborted) return;
      settledRef.current = { session, key };
      if (outcome.status === "not_found") report.current();
    })();
    return () => {
      controller.abort();
    };
  }, [session, account, thread, message, hasNavigation, attempt, paused]);
  return null;
}
