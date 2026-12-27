import { NativeApiError, type OwnTextStatus, type SetOwnTextStatusInput } from "@agent-wechat/shared";
import { useCallback, useEffect, useRef, useState } from "react";
import type { Connection } from "../connection.ts";
import { isUnsupportedHubRoute } from "../readable-error.ts";
import { readableProfileError } from "./profile-helpers.ts";

/** Whether a failed status publish may have been accepted by WeChat before the reply was lost. */
export function isUncertainStatusPublishError(cause: unknown): boolean {
  if (cause instanceof NativeApiError) {
    if (cause.code === "text_status_uncertain") return true;
    return cause.status >= 500 && cause.code !== "text_status_rejected" && cause.code !== "upstream_unavailable";
  }
  return true;
}

export type OwnStatusRefreshResult = { ok: true; status: OwnTextStatus | null } | { ok: false; error: string };

export type OwnStatusHandle = {
  status: OwnTextStatus | null;
  loading: boolean;
  refreshing: boolean;
  saving: boolean;
  clearing: boolean;
  error: string;
  routeUnsupported: boolean;
  refresh: () => Promise<OwnStatusRefreshResult>;
  setStatus: (input: SetOwnTextStatusInput, idempotencyKey: string) => Promise<OwnTextStatus>;
  clearStatus: () => Promise<void>;
};

/**
 * Live state hook for the logged-in account's 24-hour personal status.
 * Reads live from WeChat; publish idempotency receipts stay in the daemon sidecar.
 */
export function useOwnStatus(connection: Connection, accountId: string | null, connected = true): OwnStatusHandle {
  const [status, setStatusState] = useState<OwnTextStatus | null>(null);
  const [loading, setLoading] = useState(Boolean(accountId));
  const [refreshing, setRefreshing] = useState(false);
  const [saving, setSaving] = useState(false);
  const [clearing, setClearing] = useState(false);
  const [error, setError] = useState("");
  const [routeUnsupported, setRouteUnsupported] = useState(false);
  const routeUnsupportedRef = useRef(false);
  routeUnsupportedRef.current = routeUnsupported;
  const wasConnectedRef = useRef(connected);
  const mountedRef = useRef(true);
  const activeAccountRef = useRef<string | null>(accountId);
  activeAccountRef.current = accountId;
  const abortRef = useRef<AbortController | null>(null);
  const requestIdRef = useRef(0);

  const load = useCallback(
    async (isRefresh: boolean): Promise<OwnStatusRefreshResult> => {
      const target = activeAccountRef.current;
      if (!target) return { ok: false, error: "" };
      abortRef.current?.abort();
      const controller = new AbortController();
      abortRef.current = controller;
      const reqId = ++requestIdRef.current;
      if (isRefresh) {
        setLoading(false);
        setRefreshing(true);
      } else {
        setRefreshing(false);
        setLoading(true);
      }
      setError("");
      try {
        const view = await connection.session.client.ownTextStatus(target, controller.signal);
        if (controller.signal.aborted || !mountedRef.current || activeAccountRef.current !== target || reqId !== requestIdRef.current) {
          return { ok: false, error: "" };
        }
        setRouteUnsupported(false);
        setStatusState(view.status);
        return { ok: true, status: view.status };
      } catch (cause) {
        if (controller.signal.aborted || !mountedRef.current || activeAccountRef.current !== target || reqId !== requestIdRef.current) {
          return { ok: false, error: "" };
        }
        if (isUnsupportedHubRoute(cause)) {
          setRouteUnsupported(true);
          setStatusState(null);
          setError("");
          return { ok: false, error: "" };
        }
        setRouteUnsupported(false);
        const message = readableProfileError(cause);
        setError(message);
        return { ok: false, error: message };
      } finally {
        if (mountedRef.current && activeAccountRef.current === target && reqId === requestIdRef.current) {
          setLoading(false);
          setRefreshing(false);
        }
      }
    },
    [connection.session.client],
  );

  useEffect(() => {
    mountedRef.current = true;
    abortRef.current?.abort();
    requestIdRef.current += 1;
    routeUnsupportedRef.current = false;
    setStatusState(null);
    setSaving(false);
    setClearing(false);
    setError("");
    setRouteUnsupported(false);
    if (!accountId) {
      setLoading(false);
      setRefreshing(false);
      return;
    }
    void load(false);
    return () => {
      abortRef.current?.abort();
    };
  }, [accountId, load]);

  useEffect(() => {
    const wasConnected = wasConnectedRef.current;
    wasConnectedRef.current = connected;
    if (!wasConnected && connected && accountId && routeUnsupportedRef.current) {
      void load(true);
    }
  }, [connected, accountId, load]);

  useEffect(
    () => () => {
      mountedRef.current = false;
      abortRef.current?.abort();
    },
    [],
  );

  const refresh = useCallback(async (): Promise<OwnStatusRefreshResult> => load(true), [load]);

  const setStatus = useCallback(
    async (input: SetOwnTextStatusInput, idempotencyKey: string): Promise<OwnTextStatus> => {
      if (!accountId) throw new Error("No active account");
      const target = accountId;
      abortRef.current?.abort();
      requestIdRef.current += 1;
      setLoading(false);
      setRefreshing(false);
      setSaving(true);
      try {
        const created = await connection.session.client.setOwnTextStatus(target, input, idempotencyKey);
        if (mountedRef.current && activeAccountRef.current === target) {
          setStatusState(created);
          setError("");
        }
        return created;
      } catch (cause) {
        if (isUncertainStatusPublishError(cause) && mountedRef.current && activeAccountRef.current === target) {
          await load(true);
        }
        throw cause;
      } finally {
        if (mountedRef.current && activeAccountRef.current === target) {
          setSaving(false);
        }
      }
    },
    [accountId, connection.session.client, load],
  );

  const clearStatus = useCallback(async () => {
    if (!accountId) return;
    const target = accountId;
    abortRef.current?.abort();
    requestIdRef.current += 1;
    setLoading(false);
    setRefreshing(false);
    setClearing(true);
    setError("");
    try {
      await connection.session.client.clearOwnTextStatus(target);
      if (mountedRef.current && activeAccountRef.current === target) {
        setStatusState(null);
      }
    } catch (cause) {
      if (mountedRef.current && activeAccountRef.current === target) {
        setError(readableProfileError(cause));
      }
      throw cause;
    } finally {
      if (mountedRef.current && activeAccountRef.current === target) {
        setClearing(false);
      }
    }
  }, [accountId, connection.session.client]);

  return {
    status,
    loading,
    refreshing,
    saving,
    clearing,
    error,
    routeUnsupported,
    refresh,
    setStatus,
    clearStatus,
  };
}
