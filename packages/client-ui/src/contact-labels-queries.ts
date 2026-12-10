import { useCallback, useEffect, useRef, useState } from "react";
import { isEventKind, NativeApiError, type NativeContactLabel, type NativeOperation } from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import { parseCreatedLabelResult } from "./contact-label-helpers.ts";
import { t } from "./i18n.ts";
import { pause, readableError } from "./session.ts";

const LABEL_OP_POLL_MS = 600;
const LABEL_OP_MAX_POLLS = 60;
const TERMINAL_STATES = new Set(["succeeded", "failed", "cancelled", "needs_review"]);

export async function waitForLabelOperation(connection: Connection, account: string, initial: NativeOperation, signal: AbortSignal): Promise<NativeOperation> {
  let operation = initial;
  let polls = 0;
  while (!TERMINAL_STATES.has(operation.state)) {
    signal.throwIfAborted();
    if (polls >= LABEL_OP_MAX_POLLS) throw new Error(t("contactsUi.saveUncertainDetail"));
    polls += 1;
    await new Promise<void>((resolve) => {
      let settled = false;
      const done = () => {
        if (settled) return;
        settled = true;
        off();
        signal.removeEventListener("abort", done);
        clearTimeout(timer);
        resolve();
      };
      const off = connection.session.onEvent((event, eventAccount) => {
        if (eventAccount === account && isEventKind(event, "operation.updated") && event.data.id === operation.id) {
          done();
        }
      });
      signal.addEventListener("abort", done, { once: true });
      const timer = setTimeout(done, LABEL_OP_POLL_MS);
    });
    signal.throwIfAborted();
    operation = await connection.session.client.operation(account, operation.id, signal);
  }
  if (operation.state === "needs_review") throw new Error(t("contactsUi.saveUncertainDetail"));
  if (operation.state !== "succeeded") throw new Error(t("contactsUi.saveFailedDetail"));
  return operation;
}

export type ContactLabelsState = {
  items: NativeContactLabel[];
  refreshPending: boolean;
  loading: boolean;
  refreshing: boolean;
  error: string | null;
  reload: () => Promise<void>;
  refresh: () => Promise<void>;
  createLabel: (name: string) => Promise<{ id: number; name: string; reused: boolean } | null>;
  renameLabel: (id: number, name: string) => Promise<void>;
  deleteLabel: (id: number) => Promise<void>;
};

/**
 * Subscribe to the account's contact labels (`GET /contact-labels`), reloading
 * automatically on `contacts.labels.updated` events and event-stream gaps.
 */
export function useContactLabels(connection: Connection, account: string | null, enabled = true): ContactLabelsState {
  const [items, setItems] = useState<NativeContactLabel[]>([]);
  const [refreshPending, setRefreshPending] = useState(false);
  const [loading, setLoading] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const requestRef = useRef(0);
  const abortRef = useRef<AbortController | null>(null);
  const mutationAbortRef = useRef<AbortController>(new AbortController());

  const reload = useCallback(async () => {
    if (!account || !enabled) return;
    abortRef.current?.abort();
    const controller = new AbortController();
    abortRef.current = controller;
    const seq = ++requestRef.current;
    setLoading(true);
    try {
      const list = await connection.session.client.contactLabels(account, controller.signal);
      if (seq !== requestRef.current || controller.signal.aborted) return;
      setItems(list.items);
      setRefreshPending(list.refreshPending);
      setError(null);
    } catch (caught) {
      if (controller.signal.aborted || seq !== requestRef.current) return;
      if (caught instanceof NativeApiError && caught.status === 403) {
        setItems([]);
        setRefreshPending(false);
      }
      setError(readableError(caught));
    } finally {
      if (seq === requestRef.current) setLoading(false);
    }
  }, [account, connection, enabled]);

  useEffect(() => {
    if (!account || !enabled) {
      setItems([]);
      setRefreshPending(false);
      setLoading(false);
      setError(null);
      return;
    }
    mutationAbortRef.current = new AbortController();
    void reload();
    const offEvent = connection.session.onEvent((event, eventAccount) => {
      if (eventAccount === account && isEventKind(event, "contacts.labels.updated")) {
        void reload();
      }
    });
    const offGap = connection.session.onEventGap((gapAccount) => {
      if (gapAccount === account) void reload();
    });
    return () => {
      offEvent();
      offGap();
      abortRef.current?.abort();
      mutationAbortRef.current.abort();
    };
  }, [account, connection, enabled, reload]);

  const refresh = useCallback(async () => {
    if (!account || refreshing) return;
    setRefreshing(true);
    setError(null);
    const signal = mutationAbortRef.current.signal;
    try {
      const op = await connection.session.client.refreshContactLabels(account);
      await waitForLabelOperation(connection, account, op, signal);
      await reload();
    } catch (caught) {
      if (!signal.aborted) setError(readableError(caught));
    } finally {
      if (!signal.aborted) setRefreshing(false);
    }
  }, [account, connection, refreshing, reload]);

  const createLabel = useCallback(
    async (name: string) => {
      if (!account) return null;
      const signal = mutationAbortRef.current.signal;
      const op = await connection.session.client.createContactLabel(account, name);
      const settled = await waitForLabelOperation(connection, account, op, signal);
      const parsed = parseCreatedLabelResult(settled.result);
      await reload();
      return parsed;
    },
    [account, connection, reload],
  );

  const renameLabel = useCallback(
    async (labelId: number, name: string) => {
      if (!account) return;
      const signal = mutationAbortRef.current.signal;
      const op = await connection.session.client.renameContactLabel(account, labelId, name);
      await waitForLabelOperation(connection, account, op, signal);
      await reload();
    },
    [account, connection, reload],
  );

  const deleteLabel = useCallback(
    async (labelId: number) => {
      if (!account) return;
      const signal = mutationAbortRef.current.signal;
      try {
        const op = await connection.session.client.deleteContactLabel(account, labelId);
        await waitForLabelOperation(connection, account, op, signal);
      } catch (caught) {
        if (!(caught instanceof NativeApiError && caught.status === 404 && caught.code === "contact_label_not_found")) {
          throw caught;
        }
      }
      // Give the local profile a moment if a contact sync update is landing alongside deletion.
      await pause(50, signal).catch(() => undefined);
      await reload();
    },
    [account, connection, reload],
  );

  return { items, refreshPending, loading, refreshing, error, reload, refresh, createLabel, renameLabel, deleteLabel };
}
