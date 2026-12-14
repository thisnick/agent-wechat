import { AlertCircle, RotateCw } from "lucide-react";
import { type RefObject, useEffect, useRef, useState } from "react";
import { t } from "./i18n.ts";
import { Spinner } from "./primitives/spinner.tsx";
import {
  IDLE_PULL_GESTURE,
  type PullGesturePhase,
  type PullGestureState,
  finishPullGesture,
  movePullGesture,
  pullProgress,
  startPullGesture,
} from "./pull-to-refresh-state.ts";
import "./pull-to-refresh.css";

const IGNORED_TARGET_SELECTOR = "input, textarea, select, video, audio, .filter-scroller, .ui-horizontal-scroller";

export type UsePullToRefreshOptions = {
  /** Scroll container element (reactive — reattaches listeners when conditionally mounted/unmounted). */
  container?: HTMLElement | null;
  /** Scroll container ref for unconditionally mounted containers. */
  containerRef?: RefObject<HTMLElement | null>;
  refreshing: boolean;
  disabled?: boolean;
  onRefresh: () => void | Promise<void>;
};

export type PullToRefreshState = {
  pullDistance: number;
  phase: PullGesturePhase;
  refreshing: boolean;
};

/**
 * Shared touch-only pull-to-refresh hook paired with `useInfiniteScroll`.
 * Activates only on single-finger downward touch pulls starting at `scrollTop <= 0`,
 * never fights browser scroll/overscroll (`overscroll-behavior-y: contain`), and keeps
 * at most one refresh in flight at a time.
 */
export function usePullToRefresh({ container, containerRef, refreshing, disabled = false, onRefresh }: UsePullToRefreshOptions): PullToRefreshState {
  const [gesture, setGesture] = useState<PullGestureState>(IDLE_PULL_GESTURE);
  const [localRefreshing, setLocalRefreshing] = useState(false);
  const gestureRef = useRef<PullGestureState>(IDLE_PULL_GESTURE);
  const inFlightRef = useRef(false);
  const mountedRef = useRef(true);
  const stateRef = useRef({ refreshing, disabled, onRefresh });
  stateRef.current = { refreshing, disabled, onRefresh };

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    const element = container ?? containerRef?.current ?? null;
    if (!element) return;

    const updateGesture = (next: PullGestureState) => {
      const prev = gestureRef.current;
      gestureRef.current = next;
      if (prev.phase !== next.phase || prev.distance !== next.distance) {
        setGesture(next);
      }
    };

    const handleTouchStart = (event: TouchEvent) => {
      if (event.touches.length !== 1) {
        updateGesture(IDLE_PULL_GESTURE);
        return;
      }
      const target = event.target;
      if (target instanceof Element && typeof target.closest === "function" && target.closest(IGNORED_TARGET_SELECTOR)) {
        updateGesture(IDLE_PULL_GESTURE);
        return;
      }
      const touch = event.touches[0];
      const next = startPullGesture({
        touchId: touch.identifier,
        clientX: touch.clientX,
        clientY: touch.clientY,
        scrollTop: element.scrollTop,
        refreshing: stateRef.current.refreshing || inFlightRef.current,
        disabled: stateRef.current.disabled,
      });
      updateGesture(next);
    };

    const handleTouchMove = (event: TouchEvent) => {
      const current = gestureRef.current;
      if (current.phase === "idle" || current.touchId === null) return;
      if (event.touches.length !== 1) {
        updateGesture(IDLE_PULL_GESTURE);
        return;
      }
      let matched: Touch | null = null;
      for (let i = 0; i < event.touches.length; i += 1) {
        const candidate = event.touches[i];
        if (candidate.identifier === current.touchId) {
          matched = candidate;
          break;
        }
      }
      if (!matched) {
        updateGesture(IDLE_PULL_GESTURE);
        return;
      }
      const { next, shouldPreventDefault } = movePullGesture(current, {
        touchId: matched.identifier,
        clientX: matched.clientX,
        clientY: matched.clientY,
        scrollTop: element.scrollTop,
      });
      if (shouldPreventDefault && event.cancelable) {
        event.preventDefault();
      }
      updateGesture(next);
    };

    const handleEnd = (cancelled: boolean) => {
      const current = gestureRef.current;
      if (current.phase === "idle") return;
      const { next, shouldRefresh } = finishPullGesture(current, cancelled);
      updateGesture(next);
      if (shouldRefresh && !inFlightRef.current && !stateRef.current.refreshing && !stateRef.current.disabled) {
        inFlightRef.current = true;
        setLocalRefreshing(true);
        void Promise.resolve()
          .then(() => stateRef.current.onRefresh())
          .catch(() => {})
          .finally(() => {
            inFlightRef.current = false;
            if (mountedRef.current) setLocalRefreshing(false);
          });
      }
    };

    const onTouchEnd = () => handleEnd(false);
    const onTouchCancel = () => handleEnd(true);

    element.addEventListener("touchstart", handleTouchStart, { passive: true });
    element.addEventListener("touchmove", handleTouchMove, { passive: false });
    element.addEventListener("touchend", onTouchEnd, { passive: true });
    element.addEventListener("touchcancel", onTouchCancel, { passive: true });
    return () => {
      element.removeEventListener("touchstart", handleTouchStart);
      element.removeEventListener("touchmove", handleTouchMove);
      element.removeEventListener("touchend", onTouchEnd);
      element.removeEventListener("touchcancel", onTouchCancel);
      gestureRef.current = IDLE_PULL_GESTURE;
    };
  }, [container, containerRef]);

  return {
    pullDistance: gesture.distance,
    phase: gesture.phase,
    refreshing: refreshing || localRefreshing,
  };
}

/** Top pull-to-refresh spinner slot and optional inline retry error bar. */
export function PullToRefreshIndicator({
  pullDistance,
  phase,
  refreshing,
  error = null,
  onRetry,
  retryLabel,
  compact = false,
}: {
  pullDistance: number;
  phase: PullGesturePhase;
  refreshing: boolean;
  error?: string | null;
  onRetry?: () => void;
  retryLabel?: string;
  compact?: boolean;
}) {
  const pulling = phase === "pulling" || phase === "ready";
  const slotHeight = refreshing ? (compact ? 34 : 42) : pulling ? pullDistance : 0;
  const progress = pullProgress(pullDistance);
  const showSpinner = refreshing || pulling;

  return (
    <>
      <div
        className={`pull-to-refresh-slot${refreshing ? " is-refreshing" : ""}${phase === "ready" ? " is-ready" : ""}${compact ? " is-compact" : ""}`}
        style={{ height: `${slotHeight}px` }}
        aria-live="polite"
      >
        {showSpinner && (
          <div className="pull-to-refresh-badge" role="status" aria-label={t("main.refreshing")}>
            <Spinner
              size="xs"
              className={`pull-to-refresh-spinner${refreshing ? " is-spinning" : ""}`}
              style={refreshing ? undefined : { opacity: Math.max(0.25, progress), transform: `rotate(${Math.round(progress * 270)}deg)` }}
            />
          </div>
        )}
      </div>
      {error && onRetry && (
        <div className={`infinite-scroll-row is-error pull-to-refresh-error${compact ? " is-compact" : ""}`} role="alert">
          <AlertCircle size={compact ? 13 : 14} aria-hidden="true" />
          <span className="infinite-scroll-error-text">{error}</span>
          <button type="button" className="infinite-scroll-retry" onClick={onRetry}>
            <RotateCw size={12} strokeWidth={1.8} aria-hidden="true" />
            <span>{retryLabel || t("media.retry")}</span>
          </button>
        </div>
      )}
    </>
  );
}
