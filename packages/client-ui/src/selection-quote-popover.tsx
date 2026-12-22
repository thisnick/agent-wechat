import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { NativeMessage } from "@agent-wechat/shared";
import { subscribeLanguage, t } from "./i18n.ts";
import { useReply } from "./reply-context.ts";
import { useForward } from "./forward-context.ts";
import { canPartialQuoteMessage, computeSelectionPopoverCoords, resolveDomSelectionQuote, type DomSelectionQuote } from "./selection-quote.ts";
import { Icon } from "./ui.tsx";
import "./selection-quote-popover.css";

function sameDomSelection(a: DomSelectionQuote | null, b: DomSelectionQuote | null): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return (
    a.message.id === b.message.id &&
    a.message.serverId === b.message.serverId &&
    a.messageElement === b.messageElement &&
    a.partial?.text === b.partial?.text &&
    a.partial?.occurrence === b.partial?.occurrence &&
    a.partial?.truncatedBefore === b.partial?.truncatedBefore &&
    a.partial?.truncatedAfter === b.partial?.truncatedAfter &&
    a.clip.top === b.clip.top &&
    a.clip.bottom === b.clip.bottom &&
    a.clip.left === b.clip.left &&
    a.clip.right === b.clip.right &&
    a.rect.top === b.rect.top &&
    a.rect.bottom === b.rect.bottom &&
    a.rect.left === b.rect.left &&
    a.rect.right === b.rect.right &&
    a.rect.lastLeft === b.rect.lastLeft &&
    a.rect.lastRight === b.rect.lastRight &&
    a.rect.boundsLeft === b.rect.boundsLeft &&
    a.rect.boundsRight === b.rect.boundsRight
  );
}

/**
 * Floating hover pill anchored above (or below on coarse pointers / top edge) a single-message
 * text highlight, offering one-click partial-text quoting into the composer.
 */
export function SelectionQuotePopover({ messages, enabled }: { messages: readonly NativeMessage[]; enabled: boolean }) {
  const composer = useReply();
  const forward = useForward();
  const active = enabled && !!composer?.enabled && !forward?.selecting;
  const label = t("messageActions.quoteSelection");
  const [selection, setSelection] = useState<DomSelectionQuote | null>(null);
  const [coords, setCoords] = useState<{ left: number; top: number; placement: "above" | "below" } | null>(null);
  const pillRef = useRef<HTMLDivElement>(null);
  const messagesRef = useRef(messages);
  messagesRef.current = messages;
  const activeArticleRef = useRef<HTMLElement | null>(null);
  const dismissedRef = useRef(false);

  const clear = useCallback(() => {
    setSelection(null);
    setCoords(null);
  }, []);

  const refresh = useCallback(() => {
    if (!active || dismissedRef.current) {
      clear();
      return;
    }
    const next = resolveDomSelectionQuote(window.getSelection(), messagesRef.current);
    setSelection((prev) => (sameDomSelection(prev, next) ? prev : next));
    if (!next) setCoords(null);
  }, [active, clear]);

  useEffect(() => {
    if (!active) {
      dismissedRef.current = false;
      clear();
      return;
    }
    let frame = 0;
    const schedule = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(refresh);
    };
    const onSelectionChange = () => {
      dismissedRef.current = false;
      schedule();
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        dismissedRef.current = true;
        clear();
      }
    };
    const onKeyUp = (event: KeyboardEvent) => {
      if (event.key !== "Escape") schedule();
    };
    const visualViewport = window.visualViewport;
    const unsubscribeLanguage = subscribeLanguage(schedule);
    document.addEventListener("selectionchange", onSelectionChange);
    document.addEventListener("mouseup", schedule);
    document.addEventListener("keydown", onKeyDown);
    document.addEventListener("keyup", onKeyUp);
    window.addEventListener("resize", schedule);
    window.addEventListener("scroll", schedule, true);
    visualViewport?.addEventListener("resize", schedule);
    visualViewport?.addEventListener("scroll", schedule);
    return () => {
      cancelAnimationFrame(frame);
      unsubscribeLanguage();
      document.removeEventListener("selectionchange", onSelectionChange);
      document.removeEventListener("mouseup", schedule);
      document.removeEventListener("keydown", onKeyDown);
      document.removeEventListener("keyup", onKeyUp);
      window.removeEventListener("resize", schedule);
      window.removeEventListener("scroll", schedule, true);
      visualViewport?.removeEventListener("resize", schedule);
      visualViewport?.removeEventListener("scroll", schedule);
    };
  }, [active, clear, refresh]);

  // Suppress `.message-actions` on the message whose text is actively highlighted so the
  // selection pill and hover toolbar never visually collide.
  useEffect(() => {
    const nextEl = selection?.messageElement ?? null;
    if (activeArticleRef.current && activeArticleRef.current !== nextEl) {
      activeArticleRef.current.classList.remove("has-selection-quote");
    }
    if (nextEl) {
      nextEl.classList.add("has-selection-quote");
    }
    activeArticleRef.current = nextEl;
    return () => {
      if (activeArticleRef.current) {
        activeArticleRef.current.classList.remove("has-selection-quote");
        activeArticleRef.current = null;
      }
    };
  }, [selection]);

  // Clear stale selection if the highlighted message is recalled, removed, or changes server ID.
  useEffect(() => {
    if (!selection) return;
    const live = messages.find((item) => item.id === selection.message.id);
    if (!live || live.serverId !== selection.message.serverId || !canPartialQuoteMessage(live)) {
      clear();
    }
  }, [messages, selection, clear]);

  useLayoutEffect(() => {
    if (!selection) return;
    const pill = pillRef.current;
    const position = () => {
      const next = computeSelectionPopoverCoords(
        selection.rect,
        selection.clip,
        { width: pill?.offsetWidth ?? 88, height: pill?.offsetHeight ?? 34 },
        { width: document.documentElement.clientWidth || window.innerWidth, height: document.documentElement.clientHeight || window.innerHeight },
        typeof window.matchMedia === "function" && window.matchMedia("(pointer: coarse)").matches,
      );
      setCoords((prev) => (prev && prev.left === next.left && prev.top === next.top && prev.placement === next.placement ? prev : next));
    };
    position();
    if (!pill || typeof ResizeObserver !== "function") return;
    const observer = new ResizeObserver(position);
    observer.observe(pill);
    return () => observer.disconnect();
  }, [selection]);

  if (!active || !selection || !composer) return null;

  return (
    <div
      ref={pillRef}
      className={`selection-quote-popover${coords?.placement === "below" ? " is-below" : ""}`}
      role="toolbar"
      aria-label={label}
      style={coords ? { left: `${coords.left}px`, top: `${coords.top}px` } : { left: "-9999px", top: "-9999px" }}
    >
      <button
        type="button"
        className="selection-quote-btn"
        onMouseDown={(event) => event.preventDefault()}
        onClick={() => {
          const live = messagesRef.current.find((item) => item.id === selection.message.id);
          if (live && live.serverId === selection.message.serverId && canPartialQuoteMessage(live)) {
            composer.reply(live, selection.partial);
          }
          window.getSelection()?.removeAllRanges();
          clear();
        }}
      >
        <Icon name="quote" />
        <span>{label}</span>
      </button>
    </div>
  );
}
