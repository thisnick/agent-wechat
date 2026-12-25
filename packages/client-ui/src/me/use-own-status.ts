import type { OwnTextStatus, SetOwnTextStatusInput } from "@agent-wechat/shared";
import { useCallback, useEffect, useRef, useState } from "react";
import type { Connection } from "../connection.ts";
import { readableProfileError } from "./profile-helpers.ts";

export type OwnStatusHandle = {
  status: OwnTextStatus | null;
  loading: boolean;
  refreshing: boolean;
  saving: boolean;
  clearing: boolean;
  error: string;
  refresh: () => Promise<void>;
  setStatus: (input: SetOwnTextStatusInput, idempotencyKey: string) => Promise<OwnTextStatus>;
  clearStatus: () => Promise<void>;
};

/**
 * Live state hook for the logged-in account's 24-hour personal status.
 * Reads live from WeChat without maintaining a stored local copy.
 */
export function useOwnStatus(connection: Connection, accountId: string | null): OwnStatusHandle {
  const [status, setStatusState] = useState<OwnTextStatus | null>(null);
  const [loading, setLoading] = useState(Boolean(accountId));
  const [refreshing, setRefreshing] = useState(false);
  const [saving, setSaving] = useState(false);
  const [clearing, setClearing] = useState(false);
  const [error, setError] = useState("");
  const mountedRef = useRef(true);
  const activeAccountRef = useRef<string | null>(accountId);
  activeAccountRef.current = accountId;
  const abortRef = useRef<AbortController | null>(null);
  const requestIdRef = useRef(0);

  const load = useCallback(
    async (isRefresh: boolean) => {
      const target = activeAccountRef.current;
      if (!target) return;
      abortRef.current?.abort();
      const controller = new AbortController();
      abortRef.current = controller;
      const reqId = ++requestIdRef.current;
      if (isRefresh) setRefreshing(true);
      else setLoading(true);
      setError("");
      try {
        const view = await connection.session.client.ownTextStatus(target, controller.signal);
        if (controller.signal.aborted || !mountedRef.current || activeAccountRef.current !== target || reqId !== requestIdRef.current) return;
        setStatusState(view.status);
      } catch (cause) {
        if (controller.signal.aborted || !mountedRef.current || activeAccountRef.current !== target || reqId !== requestIdRef.current) return;
        setError(readableProfileError(cause));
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
    setStatusState(null);
    setSaving(false);
    setClearing(false);
    setError("");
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

  useEffect(
    () => () => {
      mountedRef.current = false;
      abortRef.current?.abort();
    },
    [],
  );

  const refresh = useCallback(async () => {
    await load(true);
  }, [load]);

  const setStatus = useCallback(
    async (input: SetOwnTextStatusInput, idempotencyKey: string): Promise<OwnTextStatus> => {
      if (!accountId) throw new Error("No active account");
      const target = accountId;
      abortRef.current?.abort();
      requestIdRef.current += 1;
      setSaving(true);
      try {
        const created = await connection.session.client.setOwnTextStatus(target, input, idempotencyKey);
        if (mountedRef.current && activeAccountRef.current === target) {
          setStatusState(created);
          setError("");
        }
        return created;
      } finally {
        if (mountedRef.current && activeAccountRef.current === target) {
          setSaving(false);
        }
      }
    },
    [accountId, connection.session.client],
  );

  const clearStatus = useCallback(async () => {
    if (!accountId) return;
    const target = accountId;
    abortRef.current?.abort();
    requestIdRef.current += 1;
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
    refresh,
    setStatus,
    clearStatus,
  };
}
