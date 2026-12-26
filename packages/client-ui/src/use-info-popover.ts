import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type FocusEvent,
  type MouseEvent,
  type PointerEvent as ReactPointerEvent,
} from "react";
import {
  computePopoverPosition,
  INITIAL_INFO_POPOVER_STATE,
  isInfoPopoverOpen,
  reduceInfoPopoverState,
  type InfoPopoverAlign,
  type InfoPopoverSide,
  type InfoPopoverState,
  type PopoverViewport,
} from "./info-popover-state.ts";
import { getCloseWatcherConstructor } from "./use-dismissable-layer.ts";

const HOVER_CLOSE_MS = 120;
const VIEWPORT_MARGIN = 12;
const POPOVER_GAP = 8;

export type UseInfoPopoverOptions = {
  /** Whether the popover can open. Setting to `false` dismisses any open panel immediately. */
  enabled?: boolean;
  /** True when the popover contains interactive controls (uses `role="dialog"` and manages focus). */
  interactive?: boolean;
  /** Preferred horizontal alignment relative to the trigger. Defaults to `"end"`. */
  align?: InfoPopoverAlign;
  /** Preferred vertical placement relative to the trigger. Defaults to `"bottom"`. */
  side?: InfoPopoverSide;
  /** Optional adjacent element whose clicks toggle the popover without triggering outside-dismiss first. */
  ignoreOutsideRef?: React.RefObject<HTMLElement | null>;
};

function currentViewport(): PopoverViewport {
  return {
    width: document.documentElement?.clientWidth || window.innerWidth || 0,
    height: document.documentElement?.clientHeight || window.innerHeight || 0,
  };
}

function isAnchorVisible(element: HTMLElement, viewport: PopoverViewport): boolean {
  if (typeof element.getBoundingClientRect !== "function") return true;
  const rect = element.getBoundingClientRect();
  if (rect.width <= 0 || rect.height <= 0) return false;
  if (rect.bottom <= 0 || rect.top >= viewport.height || rect.right <= 0 || rect.left >= viewport.width) {
    return false;
  }
  let parent = element.parentElement;
  while (parent && parent !== document.body && parent !== document.documentElement) {
    if (typeof getComputedStyle === "function") {
      const style = getComputedStyle(parent);
      const clipsX = style.overflowX === "auto" || style.overflowX === "scroll" || style.overflowX === "hidden" || style.overflowX === "clip";
      const clipsY = style.overflowY === "auto" || style.overflowY === "scroll" || style.overflowY === "hidden" || style.overflowY === "clip";
      if (clipsX || clipsY) {
        const parentRect = parent.getBoundingClientRect();
        if (clipsY && (rect.bottom <= parentRect.top || rect.top >= parentRect.bottom)) return false;
        if (clipsX && (rect.right <= parentRect.left || rect.left >= parentRect.right)) return false;
      }
    }
    parent = parent.parentElement;
  }
  return true;
}

function showTopLayer(panel: HTMLElement) {
  if (typeof panel.showPopover !== "function") return;
  try {
    if (!panel.matches(":popover-open")) panel.showPopover();
  } catch {
    // Fall back to fixed portal positioning when Popover API is unavailable or blocked.
  }
}

function hideTopLayer(panel: HTMLElement) {
  if (typeof panel.hidePopover !== "function") return;
  try {
    if (panel.matches(":popover-open")) panel.hidePopover();
  } catch {
    // Ignore when already closed or detached.
  }
}

function useOpenPopoverListeners(
  open: boolean,
  rootRef: React.RefObject<HTMLSpanElement | null>,
  triggerRef: React.RefObject<HTMLButtonElement | null>,
  panelRef: React.RefObject<HTMLDivElement | null>,
  ignoreOutsideRef: React.RefObject<HTMLElement | null> | undefined,
  returnFocusRef: React.RefObject<HTMLElement | null>,
  suppressFocusRef: React.RefObject<boolean>,
  dismiss: () => void,
  positionPanel: () => void,
) {
  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node | null;
      if (!rootRef.current?.contains(target) && !panelRef.current?.contains(target) && !ignoreOutsideRef?.current?.contains(target)) {
        dismiss();
      }
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      // Close only the open popover first so a parent modal <dialog> stays open.
      event.preventDefault();
      event.stopPropagation();
      const focusInsidePanel = Boolean(panelRef.current?.contains(document.activeElement));
      dismiss();
      if (focusInsidePanel) {
        const restore = returnFocusRef.current?.isConnected ? returnFocusRef.current : triggerRef.current;
        if (restore === triggerRef.current) suppressFocusRef.current = true;
        restore?.focus?.();
      }
    };
    const repositionOrDismiss = (event?: Event) => {
      const target = event?.target as Node | null;
      if (target && panelRef.current?.contains(target)) return;
      const trigger = triggerRef.current;
      if (!trigger || !isAnchorVisible(trigger, currentViewport())) {
        dismiss();
        return;
      }
      positionPanel();
    };
    const visualViewport = typeof window !== "undefined" ? window.visualViewport : undefined;
    const hasWindowEvents = typeof window !== "undefined" && typeof window.addEventListener === "function";
    let closed = false;
    const dismissOnce = () => {
      if (closed) return;
      closed = true;
      dismiss();
    };
    let watcher: { addEventListener: (type: "close" | "cancel", listener: (event: Event) => void) => void; destroy: () => void } | null = null;
    const CloseWatcherCtor = getCloseWatcherConstructor();
    if (CloseWatcherCtor) {
      try {
        watcher = new CloseWatcherCtor();
        watcher.addEventListener("close", dismissOnce);
      } catch {
        watcher = null;
      }
    }
    document.addEventListener("pointerdown", onPointerDown, true);
    document.addEventListener("keydown", onKeyDown, true);
    document.addEventListener("fullscreenchange", dismissOnce);
    document.addEventListener("scroll", repositionOrDismiss, true);
    if (hasWindowEvents) {
      window.addEventListener("popstate", dismissOnce);
      window.addEventListener("resize", repositionOrDismiss);
    }
    visualViewport?.addEventListener("resize", repositionOrDismiss);
    visualViewport?.addEventListener("scroll", repositionOrDismiss);
    return () => {
      watcher?.destroy();
      document.removeEventListener("pointerdown", onPointerDown, true);
      document.removeEventListener("keydown", onKeyDown, true);
      document.removeEventListener("fullscreenchange", dismissOnce);
      document.removeEventListener("scroll", repositionOrDismiss, true);
      if (hasWindowEvents) {
        window.removeEventListener("popstate", dismissOnce);
        window.removeEventListener("resize", repositionOrDismiss);
      }
      visualViewport?.removeEventListener("resize", repositionOrDismiss);
      visualViewport?.removeEventListener("scroll", repositionOrDismiss);
    };
  }, [open, rootRef, triggerRef, panelRef, ignoreOutsideRef, returnFocusRef, suppressFocusRef, dismiss, positionPanel]);
}

/**
 * Shared state, top-layer positioning, and pointer/keyboard/dismiss lifecycle for
 * `InfoPopover` and disabled-action tooltips.
 */
export function useInfoPopover({ enabled = true, interactive = false, align = "end", side = "bottom", ignoreOutsideRef }: UseInfoPopoverOptions = {}) {
  const id = useId();
  const rootRef = useRef<HTMLSpanElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const returnFocusRef = useRef<HTMLElement | null>(null);
  const focusPanelOnOpenRef = useRef(false);
  const hoverTimerRef = useRef<ReturnType<typeof setTimeout>>(undefined);
  const pointerTimerRef = useRef<ReturnType<typeof setTimeout>>(undefined);
  const pointerReleaseRef = useRef<(() => void) | null>(null);
  const pointerDownRef = useRef(false);
  const suppressFocusRef = useRef(false);
  const [state, setState] = useState<InfoPopoverState>(INITIAL_INFO_POPOVER_STATE);
  const stateRef = useRef(state);
  stateRef.current = state;
  const open = enabled && isInfoPopoverOpen(state);

  const clearHoverTimer = useCallback(() => {
    clearTimeout(hoverTimerRef.current);
  }, []);

  const scheduleHoverClose = useCallback(() => {
    clearTimeout(hoverTimerRef.current);
    hoverTimerRef.current = setTimeout(() => {
      setState((current) => reduceInfoPopoverState(current, "mouseLeave"));
    }, HOVER_CLOSE_MS);
  }, []);

  const dismiss = useCallback(() => {
    clearTimeout(hoverTimerRef.current);
    focusPanelOnOpenRef.current = false;
    setState((current) => reduceInfoPopoverState(current, "dismiss"));
  }, []);

  const captureOpenerFocus = useCallback(() => {
    if (!interactive) return;
    const active = typeof document !== "undefined" ? document.activeElement : null;
    returnFocusRef.current = active instanceof HTMLElement ? active : triggerRef.current;
    focusPanelOnOpenRef.current = true;
  }, [interactive]);

  const openPinned = useCallback(() => {
    if (!enabled) return;
    clearTimeout(hoverTimerRef.current);
    captureOpenerFocus();
    setState({ hovered: false, focused: false, pinned: true });
  }, [captureOpenerFocus, enabled]);

  const togglePopover = useCallback(() => {
    if (!enabled) return;
    clearTimeout(hoverTimerRef.current);
    const willPinOpen = !stateRef.current.pinned;
    if (willPinOpen) captureOpenerFocus();
    setState((current) => reduceInfoPopoverState(current, "toggleClick"));
  }, [captureOpenerFocus, enabled]);

  const contains = useCallback((node: Node | null) => Boolean(rootRef.current?.contains(node) || panelRef.current?.contains(node)), []);

  const positionPanel = useCallback(() => {
    const trigger = triggerRef.current;
    const panel = panelRef.current;
    if (!trigger || !panel || typeof trigger.getBoundingClientRect !== "function" || typeof panel.getBoundingClientRect !== "function") return;
    const anchor = trigger.getBoundingClientRect();
    const measured = panel.getBoundingClientRect();
    const next = computePopoverPosition(
      { top: anchor.top, left: anchor.left, width: anchor.width, height: anchor.height },
      { width: measured.width, height: measured.height },
      currentViewport(),
      { side, align, gap: POPOVER_GAP, margin: VIEWPORT_MARGIN },
    );
    panel.style.left = `${next.left}px`;
    panel.style.top = `${next.top}px`;
    if (panel.dataset) panel.dataset.side = next.side;
  }, [align, side]);

  useEffect(() => {
    if (!enabled) dismiss();
  }, [dismiss, enabled]);

  useEffect(
    () => () => {
      clearTimeout(hoverTimerRef.current);
      clearTimeout(pointerTimerRef.current);
      if (pointerReleaseRef.current && typeof window !== "undefined" && typeof window.removeEventListener === "function") {
        window.removeEventListener("pointerup", pointerReleaseRef.current);
        window.removeEventListener("pointercancel", pointerReleaseRef.current);
      }
    },
    [],
  );

  useLayoutEffect(() => {
    if (!open) return;
    const panel = panelRef.current;
    if (!panel) return;
    showTopLayer(panel);
    positionPanel();
    let observer: ResizeObserver | undefined;
    if (typeof ResizeObserver === "function") {
      observer = new ResizeObserver(() => positionPanel());
      observer.observe(panel);
    }
    return () => {
      observer?.disconnect();
      hideTopLayer(panel);
    };
  }, [open, positionPanel]);

  useEffect(() => {
    if (!interactive || !open || !state.pinned || !focusPanelOnOpenRef.current) return;
    focusPanelOnOpenRef.current = false;
    panelRef.current?.focus?.({ preventScroll: true });
  }, [interactive, open, state.pinned]);

  useOpenPopoverListeners(open, rootRef, triggerRef, panelRef, ignoreOutsideRef, returnFocusRef, suppressFocusRef, dismiss, positionPanel);

  const handleBlur = (event: FocusEvent<HTMLElement>) => {
    const nextTarget = event.relatedTarget as Node | null;
    if (rootRef.current?.contains(nextTarget) || panelRef.current?.contains(nextTarget) || ignoreOutsideRef?.current?.contains(nextTarget)) {
      return;
    }
    setState((current) => reduceInfoPopoverState(current, "blur"));
  };

  const portalContainer = open && typeof document !== "undefined" ? (triggerRef.current?.closest?.("dialog") ?? document.body) : null;

  const triggerProps = {
    onBlur: handleBlur,
    onPointerEnter: (event: ReactPointerEvent<HTMLButtonElement>) => {
      if (!enabled || event.pointerType !== "mouse") return;
      clearHoverTimer();
      setState((current) => reduceInfoPopoverState(current, "mouseEnter"));
    },
    onPointerLeave: (event: ReactPointerEvent<HTMLButtonElement>) => {
      if (event.pointerType !== "mouse") return;
      scheduleHoverClose();
    },
    onPointerDown: () => {
      pointerDownRef.current = true;
      clearTimeout(pointerTimerRef.current);
      const hasWindowEvents = typeof window !== "undefined" && typeof window.addEventListener === "function";
      if (pointerReleaseRef.current && hasWindowEvents) {
        window.removeEventListener("pointerup", pointerReleaseRef.current);
        window.removeEventListener("pointercancel", pointerReleaseRef.current);
      }
      const release = () => {
        if (hasWindowEvents) {
          window.removeEventListener("pointerup", release);
          window.removeEventListener("pointercancel", release);
        }
        pointerReleaseRef.current = null;
        pointerTimerRef.current = setTimeout(() => {
          pointerDownRef.current = false;
        }, 0);
      };
      pointerReleaseRef.current = release;
      if (hasWindowEvents) {
        window.addEventListener("pointerup", release);
        window.addEventListener("pointercancel", release);
      } else {
        release();
      }
    },
    onFocus: () => {
      if (suppressFocusRef.current) {
        suppressFocusRef.current = false;
        return;
      }
      if (!enabled || pointerDownRef.current) return;
      setState((current) => reduceInfoPopoverState(current, "focus"));
    },
    onClick: (event: MouseEvent<HTMLButtonElement>) => {
      event.preventDefault();
      event.stopPropagation();
      togglePopover();
    },
  };

  const panelProps = {
    onPointerEnter: (event: ReactPointerEvent<HTMLDivElement>) => {
      if (event.pointerType === "mouse") clearHoverTimer();
    },
    onPointerLeave: (event: ReactPointerEvent<HTMLDivElement>) => {
      if (event.pointerType === "mouse") scheduleHoverClose();
    },
    onBlur: handleBlur,
  };

  return {
    id,
    open,
    rootRef,
    triggerRef,
    panelRef,
    portalContainer,
    openPinned,
    dismiss,
    togglePopover,
    contains,
    triggerProps,
    panelProps,
  };
}
