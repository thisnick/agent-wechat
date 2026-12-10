/** Pure pull-to-refresh gesture math and page-preserving list refresh merge helpers. */

export const PULL_DEADZONE_PX = 8;
export const PULL_THRESHOLD_PX = 56;
export const PULL_MAX_PX = 84;
export const PULL_HORIZONTAL_SLOP_RATIO = 1.2;

export type PullGesturePhase = "idle" | "tracking" | "pulling" | "ready";

export type PullGestureState = {
  phase: PullGesturePhase;
  touchId: number | null;
  startX: number;
  startY: number;
  distance: number;
};

export const IDLE_PULL_GESTURE: PullGestureState = {
  phase: "idle",
  touchId: null,
  startX: 0,
  startY: 0,
  distance: 0,
};

/** Smooth rubber-band damping: ~118 px vertical drag reaches the 56 px refresh threshold; caps at 84 px. */
export function dampedPullDistance(rawDeltaY: number): number {
  if (!Number.isFinite(rawDeltaY) || rawDeltaY <= PULL_DEADZONE_PX) return 0;
  const effective = rawDeltaY - PULL_DEADZONE_PX;
  const damped = PULL_MAX_PX * (1 - Math.exp(-effective / 100));
  return Math.min(PULL_MAX_PX, Math.max(0, Math.round(damped * 10) / 10));
}

/** Progress ratio in `[0, 1]` toward the release-to-refresh threshold. */
export function pullProgress(distance: number): number {
  if (!Number.isFinite(distance) || distance <= 0) return 0;
  return Math.min(1, distance / PULL_THRESHOLD_PX);
}

/** Begin tracking a single-finger touch gesture only when scrolled to the top and idle. */
export function startPullGesture({
  touchId,
  clientX,
  clientY,
  scrollTop,
  refreshing,
  disabled,
}: {
  touchId: number;
  clientX: number;
  clientY: number;
  scrollTop: number;
  refreshing: boolean;
  disabled: boolean;
}): PullGestureState {
  if (disabled || refreshing || scrollTop > 0) return IDLE_PULL_GESTURE;
  return {
    phase: "tracking",
    touchId,
    startX: clientX,
    startY: clientY,
    distance: 0,
  };
}

/** Advance an active pull gesture from a `touchmove` sample. */
export function movePullGesture(
  current: PullGestureState,
  {
    touchId,
    clientX,
    clientY,
    scrollTop,
  }: {
    touchId: number;
    clientX: number;
    clientY: number;
    scrollTop: number;
  },
): { next: PullGestureState; shouldPreventDefault: boolean } {
  if (current.phase === "idle" || current.touchId !== touchId) {
    return { next: current, shouldPreventDefault: false };
  }
  if (scrollTop > 0) {
    return { next: IDLE_PULL_GESTURE, shouldPreventDefault: false };
  }
  const dx = clientX - current.startX;
  const dy = clientY - current.startY;

  if (current.phase === "tracking") {
    if (dy <= 0) {
      if (Math.abs(dy) > PULL_DEADZONE_PX || Math.abs(dx) > PULL_DEADZONE_PX) {
        return { next: IDLE_PULL_GESTURE, shouldPreventDefault: false };
      }
      return { next: current, shouldPreventDefault: false };
    }
    if (Math.abs(dx) * PULL_HORIZONTAL_SLOP_RATIO > dy && Math.abs(dx) > PULL_DEADZONE_PX) {
      return { next: IDLE_PULL_GESTURE, shouldPreventDefault: false };
    }
    if (dy <= PULL_DEADZONE_PX) {
      return { next: current, shouldPreventDefault: false };
    }
  }

  const distance = dampedPullDistance(dy);
  if (distance <= 0) {
    return {
      next: { ...current, phase: "tracking", distance: 0 },
      shouldPreventDefault: false,
    };
  }
  const phase: PullGesturePhase = distance >= PULL_THRESHOLD_PX ? "ready" : "pulling";
  return {
    next: { ...current, phase, distance },
    shouldPreventDefault: true,
  };
}

/** Complete an active pull gesture on `touchend` / `touchcancel`. */
export function finishPullGesture(current: PullGestureState, cancelled = false): { next: PullGestureState; shouldRefresh: boolean } {
  const shouldRefresh = !cancelled && current.phase === "ready";
  return { next: IDLE_PULL_GESTURE, shouldRefresh };
}

/**
 * Merge a freshly fetched first page into an already-loaded multi-page list:
 * - Replaces the refreshed head up to the last overlapping item (picking up new items, edits, and head deletions).
 * - Preserves already-loaded older pages below the refreshed window without losing their `next` cursor.
 * - When the refreshed page shares no IDs with `existing` (more than one page of new items arrived),
 *   replaces the list with `incoming` and `incomingNext` so intermediate items stay reachable by scrolling.
 * - When the server reports `incomingNext === null`, the full list fits on page 1 so stale tail entries are dropped.
 */
export function mergeRefreshedPage<T>(
  existing: readonly T[],
  incoming: readonly T[],
  getId: (item: T) => string | number,
  existingNext: string | null,
  incomingNext: string | null,
): { items: T[]; next: string | null } {
  if (existing.length === 0 || incoming.length === 0 || incomingNext === null) {
    return { items: [...incoming], next: incomingNext };
  }

  const incomingIds = new Set<string | number>();
  for (const item of incoming) incomingIds.add(getId(item));

  let lastOverlapIndex = -1;
  for (let i = 0; i < existing.length; i += 1) {
    if (incomingIds.has(getId(existing[i]))) {
      lastOverlapIndex = i;
    }
  }

  if (lastOverlapIndex < 0) {
    return { items: [...incoming], next: incomingNext };
  }

  const tail = existing.slice(lastOverlapIndex + 1).filter((item) => !incomingIds.has(getId(item)));
  if (tail.length === 0) {
    return { items: [...incoming], next: incomingNext };
  }
  return {
    items: [...incoming, ...tail],
    next: existingNext,
  };
}
