import { useEffect, useRef } from "react";
import type { HubSession } from "./session.ts";
import { messageAvailable } from "./route-targets.ts";
import { useConversationNavigation } from "./conversation-navigation.tsx";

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
  missing,
}: {
  session: HubSession;
  account: string;
  thread: string;
  message: string | null;
  missing: () => void;
}) {
  const navigation = useConversationNavigation();
  const navigationRef = useRef(navigation);
  navigationRef.current = navigation;
  const hasNavigation = Boolean(navigation);
  const report = useRef(missing);
  report.current = missing;
  useEffect(() => {
    if (!message || !hasNavigation) return;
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
  }, [session, account, thread, message, hasNavigation]);
  return null;
}
