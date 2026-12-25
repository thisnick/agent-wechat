import { useEffect, useRef, type RefObject } from "react";
import { isSystemMessageType } from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";

const DEFAULT_DEBOUNCE_MS = 250;
const MAX_PENDING_COMMITTED_IDS = 64;

/**
 * Schedules a debounced pin-list refresh whenever a newly committed system notice
 * (`isSystemMessageType(message.type)`) arrives in the open group, or after an event-stream gap.
 * Matches only the structured message type (never notice text) and ignores historical scrollback.
 */
export function useRemoteGroupPinRefresh({
  session,
  accountId,
  groupId,
  enabled,
  busyRef,
  onRefresh,
  debounceMs = DEFAULT_DEBOUNCE_MS,
}: {
  session: Connection["session"];
  accountId: string | null;
  groupId: string | null;
  enabled: boolean;
  busyRef: RefObject<boolean>;
  onRefresh: () => void;
  debounceMs?: number;
}) {
  const onRefreshRef = useRef(onRefresh);
  onRefreshRef.current = onRefresh;

  useEffect(() => {
    if (!enabled || !accountId || !groupId) return;
    const pendingCommitted = new Set<string>();
    let timer: ReturnType<typeof setTimeout> | undefined;
    let active = true;

    const scheduleRefresh = () => {
      if (!active) return;
      clearTimeout(timer);
      timer = setTimeout(() => {
        timer = undefined;
        if (!active) return;
        if (busyRef.current) {
          scheduleRefresh();
          return;
        }
        onRefreshRef.current();
      }, debounceMs);
    };

    const inspectMessage = (messageId: string): boolean => {
      const snapshot = session.snapshot();
      if (snapshot.account !== accountId || snapshot.selected !== groupId) return false;
      const found = snapshot.messages?.find((item) => item.id === messageId && item.threadId === groupId);
      if (!found) return false;
      if (isSystemMessageType(found.type)) scheduleRefresh();
      return true;
    };

    const flushPending = () => {
      if (pendingCommitted.size === 0) return;
      for (const id of [...pendingCommitted]) {
        if (inspectMessage(id)) pendingCommitted.delete(id);
      }
    };

    const offEvent =
      typeof session.onEvent === "function"
        ? session.onEvent((event, eventAccount) => {
            if (eventAccount !== accountId || event.kind !== "message.committed") return;
            if (event.data.threadId !== groupId || typeof event.data.messageId !== "string") return;
            const messageId = event.data.messageId;
            if (inspectMessage(messageId)) return;
            if (pendingCommitted.size >= MAX_PENDING_COMMITTED_IDS) {
              const oldest = pendingCommitted.values().next().value;
              if (oldest !== undefined) pendingCommitted.delete(oldest);
            }
            pendingCommitted.add(messageId);
          })
        : undefined;

    const offSubscribe = typeof session.subscribe === "function" ? session.subscribe(flushPending) : undefined;

    const offGap =
      typeof session.onEventGap === "function"
        ? session.onEventGap((gapAccount) => {
            if (gapAccount === accountId) scheduleRefresh();
          })
        : undefined;

    return () => {
      active = false;
      clearTimeout(timer);
      pendingCommitted.clear();
      offEvent?.();
      offSubscribe?.();
      offGap?.();
    };
  }, [accountId, busyRef, debounceMs, enabled, groupId, session]);
}
