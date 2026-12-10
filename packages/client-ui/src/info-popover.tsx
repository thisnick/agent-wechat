import { useCallback, useEffect, useId, useImperativeHandle, useLayoutEffect, useRef, useState, type FocusEvent, type ReactNode, type Ref } from "react";
import { createPortal } from "react-dom";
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
import { Icon } from "./ui.tsx";
import { getCloseWatcherConstructor } from "./use-dismissable-layer.ts";
import "./info-popover.css";

export type InfoPopoverHandle = {
  open: () => void;
  close: () => void;
  toggle: () => void;
  contains: (node: Node | null) => boolean;
};

export type InfoPopoverProps = {
  /** Accessible name for the info trigger button. */
  label: string;
  /** Optional imperative handle to open, close, or toggle this popover from an adjacent disabled control. */
  popoverRef?: Ref<InfoPopoverHandle>;
  /** Optional adjacent element whose clicks toggle the popover without triggering outside-dismiss first. */
  ignoreOutsideRef?: React.RefObject<HTMLElement | null>;
  /** True when the popover contains interactive controls (uses `role="dialog"` and manages keyboard focus). */
  interactive?: boolean;
  /** Optional short bold heading shown above the body copy. */
  title?: string;
  /** Concise explanation shown inside the popover. */
  children?: ReactNode;
  /** Alternative plain-text body when not passing `children`. */
  description?: string;
  /** Preferred horizontal alignment relative to the trigger button. Defaults to `"end"`. */
  align?: InfoPopoverAlign;
  /** Preferred vertical placement relative to the trigger button. Defaults to `"bottom"`. */
  side?: InfoPopoverSide;
  /** Alias for `side` kept for compatibility across callers. */
  placement?: InfoPopoverSide;
  /** Optional extra class name on the wrapper element. */
  className?: string;
};

const HOVER_CLOSE_MS = 120;
const VIEWPORT_MARGIN = 12;
const POPOVER_GAP = 8;

function currentViewport(): PopoverViewport {
  return {
    width: document.documentElement.clientWidth || window.innerWidth,
    height: document.documentElement.clientHeight || window.innerHeight,
  };
}

function isAnchorVisible(element: HTMLElement, viewport: PopoverViewport): boolean {
  const rect = element.getBoundingClientRect();
  if (rect.width <= 0 || rect.height <= 0) return false;
  if (rect.bottom <= 0 || rect.top >= viewport.height || rect.right <= 0 || rect.left >= viewport.width) {
    return false;
  }
  let parent = element.parentElement;
  while (parent && parent !== document.body && parent !== document.documentElement) {
    const style = getComputedStyle(parent);
    const clipsX = style.overflowX === "auto" || style.overflowX === "scroll" || style.overflowX === "hidden" || style.overflowX === "clip";
    const clipsY = style.overflowY === "auto" || style.overflowY === "scroll" || style.overflowY === "hidden" || style.overflowY === "clip";
    if (clipsX || clipsY) {
      const parentRect = parent.getBoundingClientRect();
      if (clipsY && (rect.bottom <= parentRect.top || rect.top >= parentRect.bottom)) return false;
      if (clipsX && (rect.right <= parentRect.left || rect.left >= parentRect.right)) return false;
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
        restore?.focus();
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
    const visualViewport = window.visualViewport;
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
    window.addEventListener("popstate", dismissOnce);
    document.addEventListener("scroll", repositionOrDismiss, true);
    window.addEventListener("resize", repositionOrDismiss);
    visualViewport?.addEventListener("resize", repositionOrDismiss);
    visualViewport?.addEventListener("scroll", repositionOrDismiss);
    return () => {
      watcher?.destroy();
      document.removeEventListener("pointerdown", onPointerDown, true);
      document.removeEventListener("keydown", onKeyDown, true);
      document.removeEventListener("fullscreenchange", dismissOnce);
      window.removeEventListener("popstate", dismissOnce);
      document.removeEventListener("scroll", repositionOrDismiss, true);
      window.removeEventListener("resize", repositionOrDismiss);
      visualViewport?.removeEventListener("resize", repositionOrDismiss);
      visualViewport?.removeEventListener("scroll", repositionOrDismiss);
    };
  }, [open, rootRef, triggerRef, panelRef, ignoreOutsideRef, returnFocusRef, suppressFocusRef, dismiss, positionPanel]);
}

/**
 * Reusable progressive-disclosure `ⓘ` button. Opens on mouse hover, keyboard focus,
 * or click/tap; portals to the enclosing `<dialog>` or `document.body` and promotes to the
 * browser top layer (`popover="manual"`) so scrollable sidebars and dialogs never clip it.
 */
export function InfoPopover({
  label,
  popoverRef,
  ignoreOutsideRef,
  interactive = false,
  title,
  children,
  description,
  align = "end",
  side,
  placement,
  className,
}: InfoPopoverProps) {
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
  const open = isInfoPopoverOpen(state);
  const preferredSide = side ?? placement ?? "bottom";
  const body = children ?? description;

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

  const togglePopover = useCallback(() => {
    clearTimeout(hoverTimerRef.current);
    const willPinOpen = !stateRef.current.pinned;
    if (willPinOpen) captureOpenerFocus();
    setState((current) => reduceInfoPopoverState(current, "toggleClick"));
  }, [captureOpenerFocus]);

  useImperativeHandle(
    popoverRef,
    () => ({
      open: () => {
        clearTimeout(hoverTimerRef.current);
        captureOpenerFocus();
        setState({ hovered: false, focused: false, pinned: true });
      },
      close: dismiss,
      toggle: togglePopover,
      contains: (node: Node | null) => Boolean(rootRef.current?.contains(node) || panelRef.current?.contains(node)),
    }),
    [captureOpenerFocus, dismiss, togglePopover],
  );

  const positionPanel = useCallback(() => {
    const trigger = triggerRef.current;
    const panel = panelRef.current;
    if (!trigger || !panel) return;
    const anchor = trigger.getBoundingClientRect();
    const measured = panel.getBoundingClientRect();
    const next = computePopoverPosition(
      { top: anchor.top, left: anchor.left, width: anchor.width, height: anchor.height },
      { width: measured.width, height: measured.height },
      currentViewport(),
      { side: preferredSide, align, gap: POPOVER_GAP, margin: VIEWPORT_MARGIN },
    );
    panel.style.left = `${next.left}px`;
    panel.style.top = `${next.top}px`;
    panel.dataset.side = next.side;
  }, [align, preferredSide]);

  useEffect(
    () => () => {
      clearTimeout(hoverTimerRef.current);
      clearTimeout(pointerTimerRef.current);
      if (pointerReleaseRef.current) {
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
    panelRef.current?.focus({ preventScroll: true });
  }, [interactive, open, state.pinned]);

  useOpenPopoverListeners(open, rootRef, triggerRef, panelRef, ignoreOutsideRef, returnFocusRef, suppressFocusRef, dismiss, positionPanel);

  const handleBlur = (event: FocusEvent<HTMLElement>) => {
    const nextTarget = event.relatedTarget as Node | null;
    if (rootRef.current?.contains(nextTarget) || panelRef.current?.contains(nextTarget) || ignoreOutsideRef?.current?.contains(nextTarget)) {
      return;
    }
    setState((current) => reduceInfoPopoverState(current, "blur"));
  };

  const portalContainer = open && typeof document !== "undefined" ? (triggerRef.current?.closest("dialog") ?? document.body) : null;

  return (
    <span ref={rootRef} className={className ? `info-popover ${className}` : "info-popover"}>
      <button
        ref={triggerRef}
        type="button"
        className={`info-popover-trigger${open ? " is-open" : ""}`}
        aria-label={label}
        aria-expanded={open}
        aria-describedby={!interactive && open ? id : undefined}
        aria-controls={interactive && open ? id : undefined}
        aria-haspopup={interactive ? "dialog" : undefined}
        onBlur={handleBlur}
        onPointerEnter={(event) => {
          if (event.pointerType !== "mouse") return;
          clearHoverTimer();
          setState((current) => reduceInfoPopoverState(current, "mouseEnter"));
        }}
        onPointerLeave={(event) => {
          if (event.pointerType !== "mouse") return;
          scheduleHoverClose();
        }}
        onPointerDown={() => {
          pointerDownRef.current = true;
          clearTimeout(pointerTimerRef.current);
          if (pointerReleaseRef.current) {
            window.removeEventListener("pointerup", pointerReleaseRef.current);
            window.removeEventListener("pointercancel", pointerReleaseRef.current);
          }
          const release = () => {
            window.removeEventListener("pointerup", release);
            window.removeEventListener("pointercancel", release);
            pointerReleaseRef.current = null;
            pointerTimerRef.current = setTimeout(() => {
              pointerDownRef.current = false;
            }, 0);
          };
          pointerReleaseRef.current = release;
          window.addEventListener("pointerup", release);
          window.addEventListener("pointercancel", release);
        }}
        onFocus={() => {
          if (suppressFocusRef.current) {
            suppressFocusRef.current = false;
            return;
          }
          if (pointerDownRef.current) return;
          setState((current) => reduceInfoPopoverState(current, "focus"));
        }}
        onClick={(event) => {
          event.preventDefault();
          event.stopPropagation();
          togglePopover();
        }}
      >
        <Icon name="info" />
      </button>
      {portalContainer &&
        createPortal(
          interactive ? (
            <div
              ref={panelRef}
              id={id}
              popover="manual"
              role="dialog"
              aria-label={label}
              tabIndex={-1}
              className="info-popover-panel"
              onPointerEnter={(event) => {
                if (event.pointerType === "mouse") clearHoverTimer();
              }}
              onPointerLeave={(event) => {
                if (event.pointerType === "mouse") scheduleHoverClose();
              }}
              onBlur={handleBlur}
            >
              {title && <strong className="info-popover-title">{title}</strong>}
              <span className="info-popover-body">{body}</span>
            </div>
          ) : (
            <div
              ref={panelRef}
              id={id}
              popover="manual"
              role="tooltip"
              tabIndex={-1}
              className="info-popover-panel"
              onPointerEnter={(event) => {
                if (event.pointerType === "mouse") clearHoverTimer();
              }}
              onPointerLeave={(event) => {
                if (event.pointerType === "mouse") scheduleHoverClose();
              }}
              onBlur={handleBlur}
            >
              {title && <strong className="info-popover-title">{title}</strong>}
              <span className="info-popover-body">{body}</span>
            </div>
          ),
          portalContainer,
        )}
    </span>
  );
}
