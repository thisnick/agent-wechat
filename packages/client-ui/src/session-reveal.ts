import type { NativeMessage } from "@agent-wechat/shared";

/** Outcome of paging a chat's history to reveal a target message. */
export type MessageRevealOutcome = { status: "found"; message: NativeMessage } | { status: "not_found" | "failed" | "cancelled" };

/** Result of one older-history page fetch attempted by a reveal loop. */
export type OlderPageResult = "loaded" | "failed" | "reloaded" | "skipped";

export type RevealSessionView = {
  isCurrent: () => boolean;
  messages: () => NativeMessage[];
  account: string;
  selected: string;
  loading: () => boolean;
  initialHistoryFailed: () => boolean;
  nextCursor: () => string | null;
  loadOlderPage: () => Promise<OlderPageResult>;
  pause: (ms: number, signal: AbortSignal) => Promise<void>;
};

/**
 * Waits for an active load and pages older history until `match` finds the target message,
 * history ends or `maxPages` is reached (`not_found`), this jump's own history load fails
 * (`failed`), or the caller/session cancels or reloads the chat (`cancelled`).
 */
export async function revealInSession(
  view: RevealSessionView,
  match: (messages: NativeMessage[], account: string, selected: string) => NativeMessage | undefined,
  signal: AbortSignal,
  maxPages?: number,
): Promise<MessageRevealOutcome> {
  let pagesLoaded = 0;
  while (view.isCurrent()) {
    const found = match(view.messages(), view.account, view.selected);
    if (found) return { status: "found", message: found };
    if (view.loading()) {
      await view.pause(50, signal);
      continue;
    }
    if (view.initialHistoryFailed()) return { status: "failed" };
    const cursor = view.nextCursor();
    if (!cursor || (maxPages != null && pagesLoaded >= maxPages)) return { status: "not_found" };
    const step = await view.loadOlderPage();
    if (!view.isCurrent() || step === "reloaded") return { status: "cancelled" };
    if (step === "failed") return { status: "failed" };
    if (step === "skipped") {
      if (!view.loading()) return { status: "not_found" };
      continue;
    }
    pagesLoaded += 1;
    if (view.nextCursor() === cursor) {
      const after = match(view.messages(), view.account, view.selected);
      return after ? { status: "found", message: after } : { status: "not_found" };
    }
  }
  return { status: "cancelled" };
}
