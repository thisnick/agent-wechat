import type { MomentFeedRead } from "@agent-wechat/shared";
import { useCallback, useEffect, useMemo, useSyncExternalStore } from "react";
import type { Connection } from "../connection.ts";
import {
  EMPTY_MOMENT_FEED_STATUS_STATE,
  MomentFeedStatusController,
  type MomentFeedFetchBaseline,
  type MomentFeedStatusState,
} from "./moment-feed-status-store.ts";

export {
  EMPTY_MOMENT_FEED_STATUS_STATE,
  isFeedIndicatorShownInItems,
  MAX_MOMENT_FEED_READ_UP_TO,
  MomentFeedStatusController,
  planFeedLoadMarkRead,
  validMomentFeedReadCutoff,
  type MomentFeedFetchBaseline,
  type MomentFeedLoadClearPlan,
  type MomentFeedStatusClient,
  type MomentFeedStatusState,
} from "./moment-feed-status-store.ts";

const NOOP_SUBSCRIBE = () => () => {};
const EMPTY_SNAPSHOT = (): MomentFeedStatusState => EMPTY_MOMENT_FEED_STATUS_STATE;
const EMPTY_BASELINE = (): MomentFeedFetchBaseline => ({
  status: EMPTY_MOMENT_FEED_STATUS_STATE,
  liveUpdateSeq: 0,
  refreshing: false,
  refreshSeq: 0,
});

export type MomentFeedStatusHandle = MomentFeedStatusState & {
  refresh: () => Promise<void>;
  markRead: (upTo?: number) => Promise<MomentFeedRead | null>;
  captureFetchBaseline: () => MomentFeedFetchBaseline;
};

/**
 * Keeps the active account's Moments feed update indicator (`SnsTopItem_1`)
 * synchronized across the left rail, topbar tabs, and feed view via
 * `GET /moments/status`, `moment_feed.updated`, and `moment_feed.read`.
 */
export function useMomentFeedStatus(connection: Connection, account: string | null): MomentFeedStatusHandle {
  const controller = useMemo(
    () =>
      account
        ? new MomentFeedStatusController({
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
    void controller.refresh();
    return () => controller.stop();
  }, [controller]);

  const state = useSyncExternalStore(controller ? controller.subscribe : NOOP_SUBSCRIBE, controller ? controller.snapshot : EMPTY_SNAPSHOT);

  const refresh = useCallback(() => (controller ? controller.refresh() : Promise.resolve()), [controller]);
  const markRead = useCallback((upTo?: number) => (controller ? controller.markRead(upTo) : Promise.resolve(null)), [controller]);
  const captureFetchBaseline = useCallback(() => (controller ? controller.captureFetchBaseline() : EMPTY_BASELINE()), [controller]);

  return {
    ...state,
    refresh,
    markRead,
    captureFetchBaseline,
  };
}
