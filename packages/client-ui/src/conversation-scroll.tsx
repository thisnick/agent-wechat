import { useEffect, useRef, useState, type ReactNode } from "react";
import { MessageScroller, useMessageScroller, useMessageScrollerVisibility, useMessageScrollerScrollable } from "@shadcn/react/message-scroller";
import type { BrowserCache } from "./browser-cache.ts";
import { t } from "./i18n.ts";
import { Icon } from "./ui.tsx";
import { ScrollToQuotedMessage } from "./conversation-navigation.tsx";
import { HistoryPaging, HISTORY_SCROLL_EDGE, type HistoryPage } from "./history-paging.ts";

export const ConversationItem = MessageScroller.Item;

export function ConversationScroll({
  children,
  searching,
  history,
  leading,
  position,
  resolveAnchorId,
}: {
  children: ReactNode;
  searching: boolean;
  history: HistoryPage;
  leading?: ReactNode;
  position?: { cache: BrowserCache; account: string; thread: string };
  resolveAnchorId?: (id: string) => string;
}) {
  const showedHistory = useRef(false);
  showedHistory.current ||= history.hasMore;
  if (searching)
    return (
      <div className="messages" role="region" aria-label={t("conversationScroll.searchResults")}>
        {children}
      </div>
    );
  return (
    <MessageScroller.Provider autoScroll defaultScrollPosition="end">
      <ScrollToQuotedMessage resolveAnchorId={resolveAnchorId} />
      {position && <CachedScroll position={position} loading={history.loading} resolveAnchorId={resolveAnchorId} />}
      <ConversationViewport history={history} showedHistory={showedHistory.current} leading={leading}>
        {children}
      </ConversationViewport>
    </MessageScroller.Provider>
  );
}

const SCROLL_EDGE_THRESHOLD = 8;
const UPWARD_SCROLL_EPSILON = 0.5;

function distanceFromEnd(element: HTMLDivElement): number {
  return element.scrollHeight - element.scrollTop - element.clientHeight;
}

function isStuckAutoscrollingAwayFromEnd(element: HTMLDivElement): boolean {
  if (!element.hasAttribute("data-autoscrolling")) return false;
  if (distanceFromEnd(element) <= SCROLL_EDGE_THRESHOLD) return false;
  const scrollable = element.getAttribute("data-scrollable") ?? "";
  return !scrollable.split(" ").includes("end");
}

function ConversationViewport({
  children,
  history,
  showedHistory,
  leading,
}: {
  children: ReactNode;
  history: HistoryPage;
  showedHistory: boolean;
  leading?: ReactNode;
}) {
  const { scrollToEnd } = useMessageScroller();
  const [paging] = useState(() => new HistoryPaging());
  const viewportRef = useRef<HTMLDivElement>(null);
  const upward = useRef(false);
  const scrollbarIntent = useRef(false);
  const tabFocusPending = useRef(false);
  const tabStartTop = useRef<number | null>(null);
  const releasingFollow = useRef(false);
  const previousTop = useRef<number | null>(null);
  const touchY = useRef<number | null>(null);

  useEffect(() => {
    let frame1: number | null = null;
    let frame2: number | null = null;
    const clearTabFocus = () => {
      if (frame1 !== null) {
        cancelAnimationFrame(frame1);
        frame1 = null;
      }
      if (frame2 !== null) {
        cancelAnimationFrame(frame2);
        frame2 = null;
      }
      tabFocusPending.current = false;
      tabStartTop.current = null;
    };
    const clearScrollbarIntent = () => {
      scrollbarIntent.current = false;
    };
    const onDocumentKeyDown = (event: KeyboardEvent) => {
      scrollbarIntent.current = false;
      if (event.key === "Tab" && !event.ctrlKey && !event.metaKey && !event.altKey) {
        clearTabFocus();
        tabFocusPending.current = true;
        tabStartTop.current = viewportRef.current?.scrollTop ?? null;
        if (typeof requestAnimationFrame === "function") {
          frame1 = requestAnimationFrame(() => {
            frame1 = null;
            frame2 = requestAnimationFrame(() => {
              frame2 = null;
              tabFocusPending.current = false;
              tabStartTop.current = null;
            });
          });
        }
      } else {
        clearTabFocus();
      }
    };
    const onWindowPointerMove = (event: PointerEvent) => {
      if (scrollbarIntent.current && event.buttons === 0) scrollbarIntent.current = false;
    };
    document.addEventListener("keydown", onDocumentKeyDown, true);
    window.addEventListener("pointerup", clearScrollbarIntent);
    window.addEventListener("pointercancel", clearScrollbarIntent);
    window.addEventListener("pointermove", onWindowPointerMove);
    window.addEventListener("blur", clearScrollbarIntent);
    return () => {
      clearTabFocus();
      document.removeEventListener("keydown", onDocumentKeyDown, true);
      window.removeEventListener("pointerup", clearScrollbarIntent);
      window.removeEventListener("pointercancel", clearScrollbarIntent);
      window.removeEventListener("pointermove", onWindowPointerMove);
      window.removeEventListener("blur", clearScrollbarIntent);
    };
  }, []);

  // HubSession reports page errors. Automatic paging waits for another visit
  // to the edge after an error; the button always permits an intentional retry.
  const load = (automatic: boolean) => void paging.request(history, automatic).catch(() => {});
  function olderNearStart(element: HTMLDivElement) {
    if (element.scrollTop <= HISTORY_SCROLL_EDGE) load(true);
  }
  function followIfAtEnd(element: HTMLDivElement) {
    if (distanceFromEnd(element) <= SCROLL_EDGE_THRESHOLD) scrollToEnd({ behavior: "instant" });
  }
  // MessageScroller only registers userScrollIntent on wheel, touchmove and
  // navigation keys. If the reader drags the scrollbar or moves focus upward
  // with Tab during the 180 ms autoscrolling window, MessageScroller ignores
  // the upward scroll and stays stuck in following-bottom mode. Signal user
  // intent through its wheel handler and re-sync scrollable state immediately.
  function releaseAutoScroll(element: HTMLDivElement) {
    if (releasingFollow.current) return;
    releasingFollow.current = true;
    try {
      const wheelEvent =
        typeof WheelEvent === "function"
          ? new WheelEvent("wheel", { bubbles: true, cancelable: true })
          : new Event("wheel", { bubbles: true, cancelable: true });
      element.dispatchEvent(wheelEvent);
      element.dispatchEvent(new Event("scroll"));
    } finally {
      releasingFollow.current = false;
    }
  }
  return (
    <MessageScroller.Root className="message-scroller">
      <MessageScroller.Viewport
        ref={viewportRef}
        className="messages"
        onScroll={(event) => {
          if (releasingFollow.current) return;
          const element = event.currentTarget,
            top = element.scrollTop;
          const scrolledUpByScrollbar = scrollbarIntent.current && previousTop.current !== null && top < previousTop.current - UPWARD_SCROLL_EPSILON;
          const scrolledUpByTab =
            tabFocusPending.current &&
            tabStartTop.current !== null &&
            top < tabStartTop.current - UPWARD_SCROLL_EPSILON &&
            element.contains(document.activeElement);
          if ((scrolledUpByScrollbar || scrolledUpByTab) && isStuckAutoscrollingAwayFromEnd(element)) {
            if (scrolledUpByTab) {
              tabFocusPending.current = false;
              tabStartTop.current = null;
            }
            releaseAutoScroll(element);
          }
          paging.observe(top);
          if (upward.current && previousTop.current !== null && top < previousTop.current) olderNearStart(element);
          previousTop.current = top;
        }}
        onFocus={(event) => {
          if (!tabFocusPending.current || tabStartTop.current === null) return;
          const element = event.currentTarget;
          if (!element.contains(event.target as Node)) return;
          if (element.scrollTop < tabStartTop.current - UPWARD_SCROLL_EPSILON && isStuckAutoscrollingAwayFromEnd(element)) {
            tabFocusPending.current = false;
            tabStartTop.current = null;
            releaseAutoScroll(element);
          }
        }}
        onWheel={(event) => {
          if (releasingFollow.current) {
            event.stopPropagation();
            return;
          }
          scrollbarIntent.current = false;
          tabFocusPending.current = false;
          tabStartTop.current = null;
          if (event.defaultPrevented || event.ctrlKey) return;
          upward.current = event.deltaY < 0;
          if (upward.current) olderNearStart(event.currentTarget);
          // The library releases following on every wheel event, including
          // a downward wheel at the bottom that produces no scroll event.
          else followIfAtEnd(event.currentTarget);
        }}
        onPointerDown={(event) => {
          // Ignore portal interactions outside the viewport's DOM subtree.
          if (!event.currentTarget.contains(event.target as Node)) return;
          tabFocusPending.current = false;
          tabStartTop.current = null;
          // Scrollbar dragging counts as user scrolling; clicking a quote
          // or restoring a cached position must not fetch older pages.
          const primaryButton = event.button === undefined || event.button === 0;
          const direct = primaryButton && event.target === event.currentTarget;
          upward.current = direct;
          scrollbarIntent.current = direct;
          previousTop.current = event.currentTarget.scrollTop;
        }}
        onKeyDown={(event) => {
          scrollbarIntent.current = false;
          if (event.defaultPrevented || event.ctrlKey || event.metaKey || event.altKey || (event.key === " " && event.target !== event.currentTarget)) return;
          upward.current = ["ArrowUp", "PageUp", "Home"].includes(event.key) || (event.key === " " && event.shiftKey);
          if (upward.current) olderNearStart(event.currentTarget);
          else if (["ArrowDown", "PageDown", "End", " "].includes(event.key)) followIfAtEnd(event.currentTarget);
        }}
        onTouchStart={(event) => {
          upward.current = false;
          scrollbarIntent.current = false;
          tabFocusPending.current = false;
          tabStartTop.current = null;
          touchY.current = event.touches.length === 1 ? event.touches[0].clientY : null;
        }}
        onTouchMove={(event) => {
          const next = event.touches.length === 1 ? event.touches[0].clientY : null;
          upward.current = next !== null && touchY.current !== null && next > touchY.current;
          touchY.current = next;
          if (upward.current) olderNearStart(event.currentTarget);
        }}
        onTouchEnd={(event) => {
          touchY.current = null;
          followIfAtEnd(event.currentTarget);
        }}
      >
        {showedHistory ? (
          <button className="load-history" disabled={history.loading || !history.hasMore} onClick={() => load(false)}>
            {!history.hasMore
              ? t("conversationScroll.beginningConversation")
              : history.loading
                ? t("conversationScroll.loadingOlderMessages")
                : t("conversationScroll.loadOlderMessages")}
          </button>
        ) : history.loading ? (
          <p className="date-label">{t("conversationScroll.loadingMessages")}</p>
        ) : null}
        {/* A prepended page must not remove a date prefix from an existing message row. */}
        {leading}
        <MessageScroller.Content>{children}</MessageScroller.Content>
      </MessageScroller.Viewport>
      <MessageScroller.Button className="jump-to-latest" aria-label={t("conversationScroll.jumpLatestMessage")}>
        <Icon name="down" /> {t("conversationScroll.latestMessages")}
      </MessageScroller.Button>
    </MessageScroller.Root>
  );
}

function CachedScroll({
  position,
  loading,
  resolveAnchorId,
}: {
  position: { cache: BrowserCache; account: string; thread: string };
  loading: boolean;
  resolveAnchorId?: (id: string) => string;
}) {
  const { cache, account, thread } = position;
  const key = `scroll:${JSON.stringify([account, thread])}`;
  const { scrollToMessage } = useMessageScroller();
  const { currentAnchorId } = useMessageScrollerVisibility();
  const { end } = useMessageScrollerScrollable();
  const [ready, setReady] = useState(false);
  const restoring = useRef(false);
  const latest = useRef<{ anchor: string | null; atEnd: boolean } | undefined>(undefined);
  const resolveRef = useRef(resolveAnchorId);
  resolveRef.current = resolveAnchorId;
  useEffect(() => {
    if (loading || ready || restoring.current) return;
    restoring.current = true;
    const saved = cache.preference<{ anchor?: string; atEnd?: boolean }>(key);
    let second = 0;
    const frame = requestAnimationFrame(() => {
      // Only restore anchors in the retained pages; never fetch history to restore a position.
      if (saved?.atEnd === false && typeof saved.anchor === "string") {
        const anchor = resolveRef.current ? resolveRef.current(saved.anchor) : saved.anchor;
        scrollToMessage(anchor, { align: "start", behavior: "instant" });
      }
      second = requestAnimationFrame(() => setReady(true));
    });
    return () => {
      cancelAnimationFrame(frame);
      cancelAnimationFrame(second);
      restoring.current = false;
    };
  }, [loading, ready, cache, key, scrollToMessage]);
  useEffect(() => {
    if (!ready || !currentAnchorId) return;
    latest.current = { anchor: currentAnchorId, atEnd: !end };
    const timer = setTimeout(() => cache.setPreference(key, latest.current), 150);
    return () => clearTimeout(timer);
  }, [ready, currentAnchorId, end, cache, key]);
  useEffect(
    () => () => {
      if (latest.current) cache.setPreference(key, latest.current);
    },
    [cache, key],
  );
  return null;
}
