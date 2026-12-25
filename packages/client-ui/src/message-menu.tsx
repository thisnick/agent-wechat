import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { t } from "./i18n.ts";
import { computeMessageMenuPosition } from "./message-menu-position.ts";
import { Icon } from "./ui.tsx";
import { useDismissableLayer } from "./use-dismissable-layer.ts";
import "./message-menu.css";

function showTopLayer(panel: HTMLElement) {
  if (typeof panel.showPopover !== "function") return;
  try {
    if (!panel.matches(":popover-open")) panel.showPopover();
  } catch {
    // Fall back to fixed z-index positioning when Popover API is unavailable.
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

function currentViewport() {
  return {
    width: document.documentElement.clientWidth || window.innerWidth,
    height: document.documentElement.clientHeight || window.innerHeight,
  };
}

function isSummaryVisible(summary: HTMLElement): boolean {
  const rect = summary.getBoundingClientRect();
  if (rect.width <= 0 || rect.height <= 0) return false;
  const scroller = summary.closest(".messages");
  if (!scroller) return true;
  const box = scroller.getBoundingClientRect();
  return rect.bottom > box.top && rect.top < box.bottom;
}

/**
 * Overflow actions menu attached to a message toolbar.
 * Keeps `<details class="message-menu"><summary>` semantics while promoting the menu
 * panel into the browser top layer (`popover="manual"`) and positioning it relative
 * to the viewport so it opens upward or shifts when space is tight and always draws
 * above the composer without being clipped by the message scroll container.
 */
export function MessageMenu({ children }: { children: (close: () => void) => ReactNode }) {
  const [open, setOpen] = useState(false);
  const detailsRef = useRef<HTMLDetailsElement>(null);
  const summaryRef = useRef<HTMLElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);

  const close = useCallback((restoreFocus = false) => {
    if (detailsRef.current) detailsRef.current.open = false;
    setOpen(false);
    if (restoreFocus) summaryRef.current?.focus();
  }, []);

  useDismissableLayer(open, {
    isInside: (target) => Boolean(detailsRef.current?.contains(target)),
    onDismiss: () => close(false),
    onEscapeDismiss: () => close(true),
  });

  const positionPanel = useCallback(() => {
    const summary = summaryRef.current;
    const panel = panelRef.current;
    if (!summary || !panel) return;
    const anchor = summary.getBoundingClientRect();
    const measured = panel.getBoundingClientRect();
    const scroller = summary.closest(".messages");
    const preferredBottom = scroller ? scroller.getBoundingClientRect().bottom : undefined;
    const next = computeMessageMenuPosition(
      { top: anchor.top, left: anchor.left, width: anchor.width, height: anchor.height },
      { width: measured.width, height: measured.height },
      currentViewport(),
      { preferredBottom },
    );
    panel.style.left = `${next.left}px`;
    panel.style.top = `${next.top}px`;
    panel.dataset.side = next.side;
  }, []);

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
    if (!open) return;
    const repositionOrDismiss = (event?: Event) => {
      const target = event?.target as Node | null;
      if (target && panelRef.current?.contains(target)) return;
      const summary = summaryRef.current;
      if (!summary || !isSummaryVisible(summary)) {
        close(false);
        return;
      }
      positionPanel();
    };
    const visualViewport = window.visualViewport;
    document.addEventListener("scroll", repositionOrDismiss, true);
    window.addEventListener("resize", repositionOrDismiss);
    visualViewport?.addEventListener("resize", repositionOrDismiss);
    visualViewport?.addEventListener("scroll", repositionOrDismiss);
    return () => {
      document.removeEventListener("scroll", repositionOrDismiss, true);
      window.removeEventListener("resize", repositionOrDismiss);
      visualViewport?.removeEventListener("resize", repositionOrDismiss);
      visualViewport?.removeEventListener("scroll", repositionOrDismiss);
    };
  }, [open, close, positionPanel]);

  return (
    <details
      className="message-menu"
      ref={detailsRef}
      onToggle={(event) => setOpen(event.currentTarget.open)}
      onKeyDown={(event) => {
        if (event.key === "Escape") {
          close(true);
          event.stopPropagation();
        }
      }}
    >
      <summary ref={summaryRef} aria-label={t("messageActions.moreMessageActions")} title={t("messageActions.more")}>
        <Icon name="more" />
      </summary>
      {open && (
        <div ref={panelRef} popover="manual" role="menu" aria-label={t("messageActions.moreMessageActions")} className="message-menu-items">
          {children(() => close(false))}
        </div>
      )}
    </details>
  );
}
