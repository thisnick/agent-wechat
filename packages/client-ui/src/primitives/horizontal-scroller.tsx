import { ChevronRight } from "lucide-react";
import { type ReactNode, useCallback, useEffect, useRef, useState } from "react";
import "./horizontal-scroller.css";

export type HorizontalScrollerStep = number | ((viewportWidth: number) => number);

export interface HorizontalScrollerProps {
  /** Horizontally laid-out items (such as filter chips or pills). */
  children: ReactNode;
  /** Accessible `aria-label` for the scroll-left chevron button. */
  scrollLeftLabel: string;
  /** Accessible `aria-label` for the scroll-right chevron button. */
  scrollRightLabel: string;
  /** Optional extra class name(s) applied to the outer scroller track container. */
  className?: string;
  /**
   * Pixel step (or callback taking the viewport's `clientWidth`) scrolled per button click.
   * Defaults to the viewport's full `clientWidth`.
   */
  scrollStep?: HorizontalScrollerStep;
}

/**
 * Shared zero-dependency LTR horizontal overflow scroller for pill/filter rows.
 *
 * Tracks scroll edges (`data-can-scroll-left` / `data-can-scroll-right`) via `ResizeObserver`
 * and `onScroll`, renders left/right chevron buttons on pointer-fine devices (hidden on coarse
 * touch pointers while preserving native touch swiping), and keeps `.filter-scroller` on the
 * viewport so touch pull-to-refresh never hijacks horizontal drags.
 */
export function HorizontalScroller({ children, scrollLeftLabel, scrollRightLabel, className, scrollStep }: HorizontalScrollerProps) {
  const trackRef = useRef<HTMLDivElement | null>(null);
  const scrollerRef = useRef<HTMLDivElement | null>(null);
  const contentRef = useRef<HTMLDivElement | null>(null);
  const [overflow, setOverflow] = useState(false);
  const [edges, setEdges] = useState({ start: true, end: true });

  const updateEdges = useCallback(() => {
    const list = scrollerRef.current;
    if (!list) return;
    const scrollLeft = list.scrollLeft ?? 0;
    const scrollWidth = list.scrollWidth ?? 0;
    const clientWidth = list.clientWidth ?? 0;
    const start = scrollLeft < 1;
    const end = scrollWidth - clientWidth - scrollLeft < 1;
    setEdges((current) => (current.start === start && current.end === end ? current : { start, end }));
  }, []);

  const measure = useCallback(() => {
    const container = trackRef.current;
    const row = contentRef.current;
    const list = scrollerRef.current;
    if (!container || !row || !list) return;
    // Measure the content row against the full track so the scroll buttons cannot cause overflow.
    const rowWidth = row.offsetWidth ?? 0;
    const trackWidth = container.clientWidth ?? 0;
    const scrollWidth = list.scrollWidth ?? 0;
    const clientWidth = list.clientWidth ?? 0;
    const hasOverflow = rowWidth > 0 && trackWidth > 0 ? rowWidth > trackWidth : scrollWidth - clientWidth >= 1;
    setOverflow((current) => (current === hasOverflow ? current : hasOverflow));
    updateEdges();
  }, [updateEdges]);

  useEffect(() => {
    const container = trackRef.current;
    const row = contentRef.current;
    const list = scrollerRef.current;
    if (!container || !row || !list) return;
    measure();
    if (typeof ResizeObserver !== "function") return;
    const observer = new ResizeObserver(measure);
    observer.observe(container);
    observer.observe(row);
    observer.observe(list);
    return () => observer.disconnect();
  }, [measure]);

  const scrollByDirection = useCallback(
    (direction: -1 | 1) => {
      const list = scrollerRef.current;
      if (!list || typeof list.scrollBy !== "function") return;
      const viewportWidth = list.clientWidth ?? 0;
      const rawStep = typeof scrollStep === "function" ? scrollStep(viewportWidth) : scrollStep;
      const step = typeof rawStep === "number" && Number.isFinite(rawStep) && rawStep > 0 ? rawStep : viewportWidth;
      const reducedMotion =
        typeof window !== "undefined" && typeof window.matchMedia === "function" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
      list.scrollBy({
        left: direction * step,
        behavior: reducedMotion ? "auto" : "smooth",
      });
    },
    [scrollStep],
  );

  const trackClasses = ["ui-horizontal-scroller", className].filter(Boolean).join(" ");

  return (
    <div className={trackClasses} ref={trackRef}>
      {overflow && (
        <button
          type="button"
          className="ui-horizontal-scroller-btn filter-scroll previous"
          aria-label={scrollLeftLabel}
          disabled={edges.start}
          onClick={() => scrollByDirection(-1)}
        >
          <ChevronRight className="icon" aria-hidden="true" strokeWidth={1.7} />
        </button>
      )}
      <div
        className="ui-horizontal-scroller-viewport filter-scroller"
        data-can-scroll-left={!edges.start}
        data-can-scroll-right={!edges.end}
        ref={scrollerRef}
        onScroll={updateEdges}
      >
        <div className="ui-horizontal-scroller-content filter-chips" ref={contentRef}>
          {children}
        </div>
      </div>
      {overflow && (
        <button
          type="button"
          className="ui-horizontal-scroller-btn filter-scroll"
          aria-label={scrollRightLabel}
          disabled={edges.end}
          onClick={() => scrollByDirection(1)}
        >
          <ChevronRight className="icon" aria-hidden="true" strokeWidth={1.7} />
        </button>
      )}
    </div>
  );
}
