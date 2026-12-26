import { useLayoutEffect, useRef, type RefObject } from "react";

function isElementNode(node: unknown): node is Element {
  return Boolean(node && typeof node === "object" && "nodeType" in node && (node as Node).nodeType === 1);
}

function elementChildren(el: Element): Element[] {
  if (el.children) return [...el.children];
  if (!el.childNodes) return [];
  return [...el.childNodes].filter((node): node is Element => node.nodeType === 1);
}

export type MessageAnchorTrackingOptions = {
  /** Trigger element inside the message list that the floating panel anchors to. */
  anchorRef: RefObject<HTMLElement | null>;
  /** Floating panel element. Scroll events inside it are ignored, and it is observed for resizes when `observePanel` is true. */
  panelRef: RefObject<HTMLElement | null>;
  /** Called whenever scroll, viewport resize, `.messages` content resize/mutation, or media load may have moved the anchor. */
  onChange: () => void;
  /** Also observe `panelRef.current` with `ResizeObserver` (when panel size changes affect placement, e.g. `MessageMenu`). */
  observePanel?: boolean;
};

/**
 * Tracks scroll, viewport resize, and `.messages` layout shifts while a message-attached
 * floating menu is open so the menu follows its anchor (or dismisses when it moves out of
 * `.messages`) even when content above loads or resizes without firing a `scroll` event.
 */
export function useMessageAnchorTracking(open: boolean, options: MessageAnchorTrackingOptions): void {
  const onChangeRef = useRef(options.onChange);
  onChangeRef.current = options.onChange;
  const { anchorRef, panelRef, observePanel = false } = options;

  useLayoutEffect(() => {
    if (!open) return;
    const handleChange = () => onChangeRef.current();
    const onScroll = (event: Event) => {
      if (event.target instanceof Node && panelRef.current?.contains(event.target)) return;
      handleChange();
    };
    const anchor = anchorRef.current;
    const panel = panelRef.current;
    const scroller = anchor && typeof anchor.closest === "function" ? anchor.closest(".messages") : null;
    const scrollerElement = isElementNode(scroller) ? scroller : null;
    const visualViewport = window.visualViewport;

    let resizeObserver: ResizeObserver | undefined;
    const observed = new Set<Element>();
    const observeElement = (el: Element | null | undefined) => {
      if (!resizeObserver || !isElementNode(el) || observed.has(el)) return;
      observed.add(el);
      resizeObserver.observe(el);
    };
    if (typeof ResizeObserver === "function") {
      resizeObserver = new ResizeObserver(handleChange);
      observeElement(anchor);
      if (observePanel) observeElement(panel);
      if (scrollerElement) {
        observeElement(scrollerElement);
        for (const child of elementChildren(scrollerElement)) observeElement(child);
      } else {
        observeElement(anchor?.parentElement);
      }
    }

    let mutationObserver: MutationObserver | undefined;
    if (scrollerElement && typeof MutationObserver === "function") {
      mutationObserver = new MutationObserver(() => {
        for (const child of elementChildren(scrollerElement)) observeElement(child);
        handleChange();
      });
      mutationObserver.observe(scrollerElement, { childList: true });
    }

    window.addEventListener("resize", handleChange);
    document.addEventListener("scroll", onScroll, true);
    visualViewport?.addEventListener("resize", handleChange);
    visualViewport?.addEventListener("scroll", handleChange);
    if (scroller && typeof scroller.addEventListener === "function") {
      scroller.addEventListener("load", handleChange, true);
    }

    return () => {
      resizeObserver?.disconnect();
      mutationObserver?.disconnect();
      window.removeEventListener("resize", handleChange);
      document.removeEventListener("scroll", onScroll, true);
      visualViewport?.removeEventListener("resize", handleChange);
      visualViewport?.removeEventListener("scroll", handleChange);
      if (scroller && typeof scroller.removeEventListener === "function") {
        scroller.removeEventListener("load", handleChange, true);
      }
    };
  }, [open, anchorRef, panelRef, observePanel]);
}
