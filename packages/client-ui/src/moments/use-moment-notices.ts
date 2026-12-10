import type { MomentNoticesRead } from "@agent-wechat/shared";
import { useCallback, useEffect, useMemo, useSyncExternalStore } from "react";
import type { Connection } from "../connection.ts";
import { EMPTY_MOMENT_NOTICES_STATE, MomentNoticesController, type MomentNoticesFilter, type MomentNoticesState } from "./moment-notices-store.ts";

export {
  EMPTY_MOMENT_NOTICES_STATE,
  formatNoticeBadgeCount,
  isNoticeWithinReadCutoff,
  mergeNoticePages,
  MomentNoticesController,
  NOTICES_PAGE_LIMIT,
  RECENT_NOTICES_LIMIT,
  UNREAD_COUNT_LIMIT,
  upsertNotice,
  type MomentNoticesClient,
  type MomentNoticesFilter,
  type MomentNoticesState,
} from "./moment-notices-store.ts";

const NOOP_SUBSCRIBE = () => () => {};
const EMPTY_SNAPSHOT = (): MomentNoticesState => EMPTY_MOMENT_NOTICES_STATE;

export type MomentNoticesHandle = MomentNoticesState & {
  loadList: (filter?: MomentNoticesFilter, options?: { refresh?: boolean }) => Promise<void>;
  setFilter: (filter: MomentNoticesFilter) => void;
  refresh: () => Promise<void>;
  loadMore: () => Promise<void>;
  loadRecent: (force?: boolean) => Promise<void>;
  markAllRead: () => Promise<MomentNoticesRead | null>;
  dismissRemoteSyncWarning: () => void;
};

/**
 * Keeps the active account's Moments unread badge count and notifications list
 * live across all workspace sections via `moment_notice.*` SSE events and
 * stream gap recovery.
 */
export function useMomentNotices(connection: Connection, account: string | null): MomentNoticesHandle {
  const controller = useMemo(
    () =>
      account
        ? new MomentNoticesController({
            client: connection.session.client,
            account,
            onEvent: connection.session.onEvent,
            onEventGap: connection.session.onEventGap,
            autoStart: false,
          })
        : null,
    [connection, account],
  );

  useEffect(() => {
    if (!controller) return;
    controller.start();
    void controller.refreshUnread();
    return () => controller.stop();
  }, [controller]);

  const state = useSyncExternalStore(controller ? controller.subscribe : NOOP_SUBSCRIBE, controller ? controller.snapshot : EMPTY_SNAPSHOT);

  const loadList = useCallback(
    (filter?: MomentNoticesFilter, options?: { refresh?: boolean }) => (controller ? controller.loadList(filter, options) : Promise.resolve()),
    [controller],
  );
  const setFilter = useCallback(
    (filter: MomentNoticesFilter) => {
      controller?.setFilter(filter);
    },
    [controller],
  );
  const refresh = useCallback(() => (controller ? controller.refresh() : Promise.resolve()), [controller]);
  const loadMore = useCallback(() => (controller ? controller.loadMore() : Promise.resolve()), [controller]);
  const loadRecent = useCallback((force?: boolean) => (controller ? controller.loadRecent(force) : Promise.resolve()), [controller]);
  const markAllRead = useCallback(() => (controller ? controller.markAllRead() : Promise.resolve(null)), [controller]);
  const dismissRemoteSyncWarning = useCallback(() => {
    controller?.dismissRemoteSyncWarning();
  }, [controller]);

  return {
    ...state,
    loadList,
    setFilter,
    refresh,
    loadMore,
    loadRecent,
    markAllRead,
    dismissRemoteSyncWarning,
  };
}
