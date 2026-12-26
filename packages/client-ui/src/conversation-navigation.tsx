import { createContext, useContext, useEffect, useRef, useState, type ReactNode } from "react";
import { useMessageScroller } from "@shadcn/react/message-scroller";
import type { NativeMessage } from "@agent-wechat/shared";
import type { HubSession } from "./session.ts";
import { linkAbortSignals, type MessageRevealOutcome } from "./session-reveal.ts";

export type RevealOptions = {
  accountId?: string;
  threadId?: string;
  signal?: AbortSignal;
};

const Navigation = createContext<{
  jump: (message: NativeMessage) => Promise<MessageRevealOutcome>;
  jumpQuote: (message: NativeMessage) => Promise<MessageRevealOutcome>;
  /** Scrolls to a message of the open conversation by its ID, loading older history if needed. */
  reveal: (id: string, options?: RevealOptions) => Promise<MessageRevealOutcome>;
  target: { id: string; sequence: number } | null;
} | null>(null);
export const useConversationNavigation = () => useContext(Navigation);

export function ConversationNavigation({ session, closeSearch, children }: { session: HubSession; closeSearch: () => void; children: ReactNode }) {
  const [target, setTarget] = useState<{ id: string; sequence: number } | null>(null);
  const pending = useRef<AbortController | null>(null);
  useEffect(() => () => pending.current?.abort(), []);
  async function navigate(
    message: Pick<NativeMessage, "accountId" | "threadId">,
    resolve: (signal: AbortSignal) => Promise<MessageRevealOutcome>,
    externalSignal?: AbortSignal,
  ): Promise<MessageRevealOutcome> {
    if (externalSignal?.aborted) return { status: "cancelled" };
    const state = session.snapshot();
    if (state.account !== message.accountId || state.selected !== message.threadId) return { status: "cancelled" };
    pending.current?.abort();
    const controller = new AbortController();
    pending.current = controller;
    const linked = linkAbortSignals(controller.signal, externalSignal);
    if (linked.signal.aborted) {
      linked.cleanup();
      if (pending.current === controller) pending.current = null;
      return { status: "cancelled" };
    }
    closeSearch();
    try {
      const outcome = await resolve(linked.signal);
      if (linked.signal.aborted) return { status: "cancelled" };
      if (outcome.status === "found") setTarget({ id: outcome.message.id, sequence: Date.now() });
      return outcome;
    } catch {
      return linked.signal.aborted ? { status: "cancelled" } : { status: "failed" };
    } finally {
      linked.cleanup();
      if (pending.current === controller) pending.current = null;
    }
  }
  const jump = (message: NativeMessage) => navigate(message, (signal) => session.revealMessage(message.id, signal));
  const jumpQuote = (message: NativeMessage) => navigate(message, (signal) => session.revealQuote(message, signal));
  const reveal = (id: string, options?: RevealOptions) => {
    const { account, selected } = session.snapshot();
    return navigate(
      { accountId: options?.accountId ?? account ?? "", threadId: options?.threadId ?? selected ?? "" },
      (signal) => session.revealMessage(id, signal),
      options?.signal,
    );
  };
  return <Navigation.Provider value={{ jump, jumpQuote, reveal, target }}>{children}</Navigation.Provider>;
}

export function ScrollToQuotedMessage({ resolveAnchorId }: { resolveAnchorId?: (id: string) => string }) {
  const navigation = useConversationNavigation();
  const { scrollToMessage } = useMessageScroller();
  const resolveRef = useRef(resolveAnchorId);
  resolveRef.current = resolveAnchorId;
  useEffect(() => {
    if (!navigation?.target) return;
    const targetId = resolveRef.current ? resolveRef.current(navigation.target.id) : navigation.target.id;
    const id = requestAnimationFrame(() =>
      scrollToMessage(targetId, {
        align: "center",
        behavior: "smooth",
      }),
    );
    return () => cancelAnimationFrame(id);
  }, [navigation?.target, scrollToMessage]);
  return null;
}
