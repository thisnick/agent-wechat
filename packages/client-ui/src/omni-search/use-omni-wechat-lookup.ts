import { useCallback, useEffect, useRef, useState } from "react";
import { NativeApiError } from "@agent-wechat/shared";
import type { Connection } from "../connection.ts";
import { contactDiscoveryError } from "../contact-privacy.ts";
import { t } from "../i18n.ts";
import { isUnsupportedHubRoute } from "../readable-error.ts";
import { readableError } from "../session.ts";
import {
  isWechatNotFoundError,
  isWechatRateLimitedError,
  type OmniWechatCache,
  WECHAT_MIN_LOOKUP_INTERVAL_MS,
  WECHAT_REJECTION_COOLDOWN_MS,
  type WechatLookupEntryState,
  type WechatLookupPayload,
  type WechatLookupTarget,
} from "./omni-search-types.ts";

export type OmniWechatLookupState = {
  entries: Record<WechatLookupTarget, WechatLookupEntryState>;
  cooldownRemaining: Record<WechatLookupTarget, boolean>;
  lookup: (target: WechatLookupTarget) => void;
  refreshFound: (target: WechatLookupTarget) => void;
  invalidateTarget: (target: WechatLookupTarget) => void;
  cancel: (target: WechatLookupTarget) => void;
};

const IDLE_ENTRIES: Record<WechatLookupTarget, WechatLookupEntryState> = {
  person: { status: "idle" },
  official_account: { status: "idle" },
};

function initialEntryFromCache(cache: OmniWechatCache, account: string, target: WechatLookupTarget, trimmed: string, nowMs: number): WechatLookupEntryState {
  if (!trimmed) return { status: "idle" };
  const cached = cache.get(account, target, trimmed, nowMs);
  if (!cached) return { status: "idle" };
  if (cached.kind === "found") return { status: "found", payload: cached.payload };
  return { status: "not_found" };
}

/**
 * Explicit-only WeChat server lookup controller for OmniSearch (`POST /search/contacts`
 * and `POST /official-accounts/search`).
 *
 * Never fires while typing. Enforces session caching (5 min hits capped by token expiry,
 * 60 s misses), in-flight deduplication, a 1.5 s minimum interval between distinct live
 * requests, a 10 s cooldown after rate-limit/rejection errors, and immediate client-side
 * cancellation via `AbortController`.
 */
export function useOmniWechatLookup({
  connection,
  account,
  query,
  cache,
  now = Date.now,
  connected = true,
}: {
  connection: Connection;
  account: string;
  query: string;
  cache: OmniWechatCache;
  now?: () => number;
  connected?: boolean;
}): OmniWechatLookupState {
  const trimmed = query.trim();
  const lookupKey = `${account}\0${trimmed}`;
  const readCachedEntries = useCallback((): Record<WechatLookupTarget, WechatLookupEntryState> => {
    const currentMs = now();
    return {
      person: initialEntryFromCache(cache, account, "person", trimmed, currentMs),
      official_account: initialEntryFromCache(cache, account, "official_account", trimmed, currentMs),
    };
  }, [cache, account, trimmed, now]);
  const [entriesState, setEntriesState] = useState<{ key: string; entries: Record<WechatLookupTarget, WechatLookupEntryState> }>(() => ({
    key: lookupKey,
    entries: readCachedEntries(),
  }));
  const [cooldownUntil, setCooldownUntil] = useState<Record<WechatLookupTarget, number>>({
    person: 0,
    official_account: 0,
  });

  const setEntry = useCallback(
    (target: WechatLookupTarget, entry: WechatLookupEntryState) => {
      setEntriesState((current) => {
        const base = current.key === lookupKey ? current.entries : readCachedEntries();
        return { key: lookupKey, entries: { ...base, [target]: entry } };
      });
    },
    [lookupKey, readCachedEntries],
  );

  const controllersRef = useRef<Partial<Record<WechatLookupTarget, AbortController>>>({});
  const lastLiveRequestAtRef = useRef<number>(0);
  const cooldownUntilRef = useRef<Record<WechatLookupTarget, number>>({
    person: 0,
    official_account: 0,
  });

  const abortAll = useCallback(() => {
    for (const target of ["person", "official_account"] as const) {
      controllersRef.current[target]?.abort();
      delete controllersRef.current[target];
    }
  }, []);

  useEffect(() => {
    abortAll();
    setEntriesState({ key: lookupKey, entries: readCachedEntries() });
    return abortAll;
  }, [lookupKey, readCachedEntries, abortAll]);

  const wasConnectedRef = useRef(connected);
  useEffect(() => {
    const wasConnected = wasConnectedRef.current;
    wasConnectedRef.current = connected;
    if (wasConnected || !connected) return;
    setEntriesState((current) => {
      if (current.key !== lookupKey) return current;
      let changed = false;
      const next = { ...current.entries };
      for (const target of ["person", "official_account"] as const) {
        if (next[target].status === "unsupported") {
          next[target] = { status: "idle" };
          changed = true;
        }
      }
      return changed ? { key: current.key, entries: next } : current;
    });
  }, [connected, lookupKey]);

  // Re-enable Try again automatically when any active cooldown expires.
  useEffect(() => {
    const currentMs = now();
    const soonest = Math.min(
      cooldownUntil.person > currentMs ? cooldownUntil.person : Number.POSITIVE_INFINITY,
      cooldownUntil.official_account > currentMs ? cooldownUntil.official_account : Number.POSITIVE_INFINITY,
    );
    if (!Number.isFinite(soonest)) return;
    const timer = setTimeout(
      () => {
        const expiredNow = now();
        setCooldownUntil((current) => ({
          person: current.person > expiredNow ? current.person : 0,
          official_account: current.official_account > expiredNow ? current.official_account : 0,
        }));
      },
      Math.max(50, soonest - currentMs + 20),
    );
    return () => clearTimeout(timer);
  }, [cooldownUntil, now]);

  const cancel = useCallback(
    (target: WechatLookupTarget) => {
      controllersRef.current[target]?.abort();
      delete controllersRef.current[target];
      setEntry(target, { status: "idle" });
    },
    [setEntry],
  );

  const invalidateTarget = useCallback(
    (target: WechatLookupTarget) => {
      cache.clearAccountTarget(account, target);
      controllersRef.current[target]?.abort();
      delete controllersRef.current[target];
      setEntriesState((current) => {
        const base = current.key === lookupKey ? current.entries : readCachedEntries();
        return base[target].status === "idle" ? current : { key: lookupKey, entries: { ...base, [target]: { status: "idle" } } };
      });
    },
    [cache, account, lookupKey, readCachedEntries],
  );

  const runLookup = useCallback(
    (target: WechatLookupTarget, bypassThrottle: boolean) => {
      if (!trimmed || controllersRef.current[target]) return;

      const currentMs = now();
      if (!bypassThrottle) {
        const cached = cache.get(account, target, trimmed, currentMs);
        if (cached) {
          setEntry(target, cached.kind === "found" ? { status: "found", payload: cached.payload } : { status: "not_found" });
          return;
        }

        if (cooldownUntilRef.current[target] > currentMs) {
          const until = cooldownUntilRef.current[target];
          setCooldownUntil((current) => (current[target] === until ? current : { ...current, [target]: until }));
          setEntry(target, { status: "error", message: t("omniSearch.lookupCooldown"), cooldownUntilMs: until });
          return;
        }

        const sinceLast = currentMs - lastLiveRequestAtRef.current;
        if (lastLiveRequestAtRef.current > 0 && sinceLast < WECHAT_MIN_LOOKUP_INTERVAL_MS) {
          const until = lastLiveRequestAtRef.current + WECHAT_MIN_LOOKUP_INTERVAL_MS;
          const nextUntil = Math.max(cooldownUntilRef.current[target], until);
          cooldownUntilRef.current[target] = nextUntil;
          setCooldownUntil((current) => ({ ...current, [target]: nextUntil }));
          setEntry(target, { status: "error", message: t("omniSearch.lookupCooldown"), cooldownUntilMs: until });
          return;
        }
      }

      const controller = new AbortController();
      controllersRef.current[target] = controller;
      lastLiveRequestAtRef.current = currentMs;
      setEntry(target, { status: "loading" });

      const client = connection.session.client;
      const request: Promise<WechatLookupPayload> =
        target === "person"
          ? client.searchContacts(account, trimmed, controller.signal).then((result) => ({ target: "person", result }))
          : client.searchOfficialAccounts(account, trimmed, controller.signal).then((result) => ({ target: "official_account", result }));

      void request
        .then((payload) => {
          if (controller.signal.aborted || controllersRef.current[target] !== controller) return;
          delete controllersRef.current[target];
          cache.setFound(account, payload, now(), trimmed);
          setEntry(target, { status: "found", payload });
        })
        .catch((error) => {
          if (controller.signal.aborted || controllersRef.current[target] !== controller) return;
          delete controllersRef.current[target];
          if (target === "official_account" && isUnsupportedHubRoute(error)) {
            setEntry(target, { status: "unsupported" });
            return;
          }
          if (isWechatNotFoundError(error)) {
            cache.setNotFound(account, target, trimmed, now());
            setEntry(target, { status: "not_found" });
            return;
          }
          const rateLimited = isWechatRateLimitedError(error);
          const cooldownUntilMs = rateLimited ? now() + WECHAT_REJECTION_COOLDOWN_MS : undefined;
          if (cooldownUntilMs) {
            cooldownUntilRef.current[target] = cooldownUntilMs;
            setCooldownUntil((current) => ({ ...current, [target]: cooldownUntilMs }));
          }
          const message =
            target === "person"
              ? error instanceof NativeApiError && error.code === "contact_discovery_rejected"
                ? t("omniSearch.personLookupNoMatch")
                : contactDiscoveryError(error)
              : readableError(error);
          setEntry(target, { status: "error", message, cooldownUntilMs });
        });
    },
    [account, cache, connection.session.client, trimmed, setEntry, now],
  );

  const lookup = useCallback((target: WechatLookupTarget) => runLookup(target, false), [runLookup]);

  const refreshFound = useCallback(
    (target: WechatLookupTarget) => {
      cache.clearAccountTarget(account, target);
      controllersRef.current[target]?.abort();
      delete controllersRef.current[target];
      runLookup(target, true);
    },
    [account, cache, runLookup],
  );

  const currentMs = now();
  const currentEntries = entriesState.key === lookupKey ? entriesState.entries : readCachedEntries();
  return {
    entries: trimmed ? currentEntries : IDLE_ENTRIES,
    cooldownRemaining: {
      person: cooldownUntil.person > currentMs,
      official_account: cooldownUntil.official_account > currentMs,
    },
    lookup,
    refreshFound,
    invalidateTarget,
    cancel,
  };
}
