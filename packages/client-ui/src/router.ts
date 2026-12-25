import { useMemo, useSyncExternalStore } from "react";
import { formatRoute, parseRoute, type Route } from "./routes.ts";

type Environment = Pick<Window, "location" | "history" | "addEventListener" | "removeEventListener">;
type Entry = { from?: string } | null;
export type NavigationGuard = (route: Route | null, proceed: () => void) => boolean;

/**
 * The address bar as a small store. `push` adds a history entry, `replace`
 * rewrites the current one, and `up` and `back` leave a view the way Back would. Each
 * entry remembers the hash it was opened from, so leaving a view can use real
 * Back when the previous entry is the wanted view instead of stacking duplicates.
 */
export function createRouter(win: Environment) {
  const listeners = new Set<() => void>();
  const guards = new Set<NavigationGuard>();
  let listening = false;
  let lastHash = win.location?.hash ?? "";
  let lastState: unknown = win.history?.state;
  let bypassExternal = false;
  // In-memory only (reset on reload/restart): remembers a hash navigated to explicitly in this session.
  let explicitOpenHash: string | null = null;

  const notify = () => {
    for (const listener of [...listeners]) listener();
  };
  const hash = () => win.location.hash;
  const from = () => (win.history.state as Entry)?.from;
  function blocked(route: Route | null, proceed: () => void): boolean {
    for (const fn of [...guards]) {
      if (fn(route, proceed)) return true;
    }
    return false;
  }
  const handleExternal = () => {
    const nextHash = hash();
    if (nextHash === lastHash) {
      bypassExternal = false;
      return;
    }
    if (bypassExternal) {
      bypassExternal = false;
      explicitOpenHash = null;
      lastHash = nextHash;
      lastState = win.history.state;
      notify();
      return;
    }
    const nextRoute = parseRoute(nextHash);
    const proceed = () => {
      if (listening) bypassExternal = true;
      win.history.back();
    };
    if (blocked(nextRoute, proceed)) {
      win.history.pushState(lastState, "", lastHash);
      return;
    }
    explicitOpenHash = nextHash;
    lastHash = nextHash;
    lastState = win.history.state;
    notify();
  };
  function syncWindowListeners(): void {
    const want = listeners.size > 0 || guards.size > 0;
    if (want === listening) return;
    listening = want;
    if (want) {
      lastHash = hash();
      lastState = win.history.state;
      win.addEventListener("hashchange", handleExternal);
      win.addEventListener("popstate", handleExternal);
    } else {
      bypassExternal = false;
      win.removeEventListener("hashchange", handleExternal);
      win.removeEventListener("popstate", handleExternal);
    }
  }
  function guard(fn: NavigationGuard): () => void {
    guards.add(fn);
    syncWindowListeners();
    return () => {
      guards.delete(fn);
      syncWindowListeners();
    };
  }
  function subscribe(listener: () => void): () => void {
    listeners.add(listener);
    syncWindowListeners();
    return () => {
      listeners.delete(listener);
      syncWindowListeners();
    };
  }
  function push(route: Route): void {
    const next = formatRoute(route);
    if (next === hash()) {
      explicitOpenHash = next;
      return;
    }
    const commit = () => {
      if (next === hash()) {
        explicitOpenHash = next;
        return;
      }
      const entry: Entry = { from: hash() };
      bypassExternal = false;
      explicitOpenHash = next;
      win.history.pushState(entry, "", next);
      lastHash = next;
      lastState = entry;
      notify();
    };
    if (blocked(route, commit)) return;
    commit();
  }
  /** Rewrites the current entry without invoking user navigation guards (used for forced redirects and post-save updates). */
  function replace(route: Route): void {
    const next = formatRoute(route);
    explicitOpenHash = null;
    if (next === hash()) return;
    bypassExternal = false;
    win.history.replaceState(win.history.state, "", next);
    lastHash = next;
    lastState = win.history.state;
    notify();
  }
  /** Leaves a view for `route`: real Back when the previous entry is that route, else a replacement. */
  function up(route: Route): void {
    const target = formatRoute(route);
    if (target === hash()) return;
    const commit = () => {
      if (target === hash()) return;
      if (from() === target) {
        if (listening) bypassExternal = true;
        win.history.back();
      } else {
        replace(route);
      }
    };
    if (blocked(route, commit)) return;
    commit();
  }
  /** Goes back to where this entry was opened from, or to `fallback` for an entry opened directly. */
  function back(fallback: Route): void {
    const prev = from();
    const targetRoute = prev !== undefined ? (parseRoute(prev) ?? fallback) : fallback;
    const commit = () => {
      if (from() !== undefined) {
        if (listening) bypassExternal = true;
        win.history.back();
      } else {
        replace(fallback);
      }
    };
    if (blocked(targetRoute, commit)) return;
    commit();
  }
  /** Returns true once when `expectedHash` was opened explicitly during this session (not restored on startup/reload). */
  function consumeExplicitOpen(expectedHash: string = hash()): boolean {
    if (explicitOpenHash === null || explicitOpenHash !== expectedHash) return false;
    explicitOpenHash = null;
    return true;
  }
  return { subscribe, guard, hash, push, replace, up, back, consumeExplicitOpen };
}

export type Router = ReturnType<typeof createRouter>;

/** The address bar of this page. */
export const router: Router = createRouter(globalThis as unknown as Environment);

/** The current address hash. */
export function useHash(): string {
  return useSyncExternalStore(router.subscribe, router.hash);
}

/** The current route, or `null` when the hash is empty or not a known route. */
export function useRoute(): Route | null {
  const hash = useHash();
  return useMemo(() => parseRoute(hash), [hash]);
}
