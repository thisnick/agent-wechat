import type { NativeMessage } from "@agent-wechat/shared";

/** Maximum number of older history pages a bounded reminder jump will fetch before stopping. */
export const MAX_REVEAL_PAGES = 20;

/** Outcome of paging a chat's history to reveal a target message. */
export type MessageRevealOutcome = { status: "found"; message: NativeMessage } | { status: "not_found" | "limit_reached" | "failed" | "cancelled" };

/** Per-page match decision: return a resolved outcome to stop immediately, or `null` to keep paging. */
export type RevealMatch = { status: "found"; message: NativeMessage } | { status: "not_found" } | null;

/** Outcome of one initial or refresh chat open. */
export type ThreadOpenResult = "loaded" | "failed" | "cancelled";

/** Result of one older-history page fetch attempted by a reveal loop. */
export type OlderPageResult =
  | { kind: "loaded" }
  | { kind: "failed"; threadGeneration?: number }
  | { kind: "cancelled" }
  | { kind: "reloaded" }
  | { kind: "skipped" }
  | { kind: "cursor_expired_reloaded"; threadGeneration: number };

export type RevealHost = {
  account: string;
  selected: string;
  isAccountCurrent: () => boolean;
  threadGeneration: () => number;
  messages: () => NativeMessage[];
  loading: () => boolean;
  hasUsableHistory: () => boolean;
  nextCursor: () => string | null;
  activeOpenFlight: () => { threadGeneration: number; promise: Promise<ThreadOpenResult> } | undefined;
  openCurrentThread: () => { threadGeneration: number; promise: Promise<ThreadOpenResult> };
  loadOlderPage: (signal: AbortSignal, allowExpiredRecovery: boolean) => Promise<OlderPageResult>;
};

/** Combines up to two abort signals into a per-request controller without mutating either input signal. */
export function linkAbortSignals(primary: AbortSignal | undefined, secondary: AbortSignal | undefined): { signal: AbortSignal; cleanup: () => void } {
  const controller = new AbortController();
  if (primary?.aborted || secondary?.aborted) {
    controller.abort();
    return { signal: controller.signal, cleanup: () => {} };
  }
  const onAbort = () => controller.abort();
  primary?.addEventListener("abort", onAbort, { once: true });
  secondary?.addEventListener("abort", onAbort, { once: true });
  return {
    signal: controller.signal,
    cleanup: () => {
      primary?.removeEventListener("abort", onAbort);
      secondary?.removeEventListener("abort", onAbort);
    },
  };
}

export function pause(milliseconds: number, signal: AbortSignal): Promise<void> {
  return new Promise((resolve) => {
    if (signal.aborted) {
      resolve();
      return;
    }
    const done = () => {
      clearTimeout(timer);
      signal.removeEventListener("abort", done);
      resolve();
    };
    const timer = setTimeout(done, milliseconds);
    signal.addEventListener("abort", done, { once: true });
  });
}

type RaceOutcome<T> = { kind: "value"; value: T } | { kind: "aborted" } | { kind: "rejected" };

/** Resolve immediately if `signal` aborts while `promise` is still pending, distinguishing aborts from rejections. */
export function raceAbort<T>(promise: Promise<T>, signal: AbortSignal): Promise<RaceOutcome<T>> {
  if (signal.aborted) {
    void promise.catch(() => {});
    return Promise.resolve({ kind: "aborted" });
  }
  return new Promise((resolve) => {
    const onAbort = () => resolve({ kind: "aborted" });
    signal.addEventListener("abort", onAbort, { once: true });
    void promise.then(
      (value) => {
        signal.removeEventListener("abort", onAbort);
        resolve({ kind: "value", value });
      },
      () => {
        signal.removeEventListener("abort", onAbort);
        resolve({ kind: "rejected" });
      },
    );
  });
}

/**
 * Waits for an active open and pages older history until `match` resolves (`found` or
 * immediate `not_found`), history ends (`not_found`), an optional `maxPages` cap is reached
 * (`limit_reached`), this jump's own page load fails (`failed`), or the caller/session
 * cancels or switches away (`cancelled`).
 *
 * Paging is unlimited by default (still stopping on null/repeated cursors); only callers
 * that pass `maxPages` (such as reminder jumps) stop early with `limit_reached`.
 * Keeps no state about earlier session failures: cached history with a cursor is always
 * paged, an uncached chat with no usable history retries the first load once per jump,
 * and an expired paging cursor reloads the chat once and continues paging from the fresh cursor.
 */
export async function revealInSession(
  host: RevealHost,
  match: (messages: NativeMessage[], account: string, selected: string) => RevealMatch,
  signal: AbortSignal,
  maxPages?: number,
): Promise<MessageRevealOutcome> {
  let threadGen = host.threadGeneration();
  const isCurrent = () => !signal.aborted && host.isAccountCurrent() && host.threadGeneration() === threadGen;
  let pagesLoaded = 0;
  let triedFirstLoad = false;
  let recoveredExpiredCursor = false;
  let openFailedDuringJump = false;
  let waitedFlight: Promise<ThreadOpenResult> | undefined;
  const seenCursors = new Set<string>();

  while (isCurrent()) {
    const matched = match(host.messages(), host.account, host.selected);
    if (matched) return matched;

    const flight = host.activeOpenFlight();
    if (flight && flight.threadGeneration === threadGen && flight.promise !== waitedFlight) {
      waitedFlight = flight.promise;
      const raced = await raceAbort(flight.promise, signal);
      if (raced.kind === "aborted" || !isCurrent()) return { status: "cancelled" };
      if (raced.kind === "rejected") {
        triedFirstLoad = true;
        openFailedDuringJump = true;
        if (!host.hasUsableHistory()) return { status: "failed" };
        continue;
      }
      if (raced.value === "cancelled") return { status: "cancelled" };
      triedFirstLoad = true;
      if (raced.value === "failed") {
        openFailedDuringJump = true;
        if (!host.hasUsableHistory()) return { status: "failed" };
      } else {
        openFailedDuringJump = false;
      }
      continue;
    }

    if (host.loading()) {
      await pause(50, signal);
      continue;
    }

    if (!host.hasUsableHistory()) {
      if (triedFirstLoad) return { status: "failed" };
      triedFirstLoad = true;
      const opened = host.openCurrentThread();
      const raced = await raceAbort(opened.promise, signal);
      if (raced.kind === "aborted" || !host.isAccountCurrent() || host.threadGeneration() !== opened.threadGeneration) {
        return { status: "cancelled" };
      }
      if (raced.kind === "rejected") return { status: "failed" };
      if (raced.value === "cancelled") return { status: "cancelled" };
      threadGen = opened.threadGeneration;
      if (raced.value === "failed") {
        openFailedDuringJump = true;
        if (!host.hasUsableHistory()) return { status: "failed" };
      } else {
        openFailedDuringJump = false;
      }
      continue;
    }

    const cursor = host.nextCursor();
    if (!cursor || seenCursors.has(cursor)) return { status: openFailedDuringJump ? "failed" : "not_found" };
    if (maxPages !== undefined && pagesLoaded >= maxPages) {
      return { status: openFailedDuringJump ? "failed" : "limit_reached" };
    }
    seenCursors.add(cursor);

    const racedStep = await raceAbort(host.loadOlderPage(signal, !recoveredExpiredCursor), signal);
    if (racedStep.kind === "aborted") return { status: "cancelled" };
    if (racedStep.kind === "rejected") return { status: "failed" };
    const step = racedStep.value;
    if (step.kind === "cursor_expired_reloaded") {
      if (signal.aborted || !host.isAccountCurrent() || host.threadGeneration() !== step.threadGeneration) {
        return { status: "cancelled" };
      }
      if (recoveredExpiredCursor) return { status: "failed" };
      recoveredExpiredCursor = true;
      openFailedDuringJump = false;
      pagesLoaded = 0;
      seenCursors.clear();
      threadGen = step.threadGeneration;
      continue;
    }
    if (step.kind === "failed") {
      const expectedGen = step.threadGeneration ?? threadGen;
      if (signal.aborted || !host.isAccountCurrent() || host.threadGeneration() !== expectedGen) return { status: "cancelled" };
      return { status: "failed" };
    }
    if (!isCurrent() || step.kind === "reloaded" || step.kind === "cancelled") return { status: "cancelled" };
    if (step.kind === "skipped") {
      seenCursors.delete(cursor);
      if (!host.loading()) return { status: openFailedDuringJump ? "failed" : "not_found" };
      continue;
    }
    pagesLoaded += 1;
  }
  return { status: "cancelled" };
}
