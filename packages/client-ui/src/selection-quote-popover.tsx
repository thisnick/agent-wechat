import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { NativeMessage } from "@agent-wechat/shared";
import { t } from "./i18n.ts";
import { useReply } from "./reply-context.ts";
import { useForward } from "./forward-context.ts";
import { canPartialQuoteMessage, resolveDomSelectionQuote, type DomSelectionQuote } from "./selection-quote.ts";
import { Icon } from "./ui.tsx";
import "./selection-quote-popover.css";

const EDGE_MARGIN = 12;
const VERTICAL_GAP = 10;
const TOP_FLIP_THRESHOLD = 96;

/**
 * Floating hover pill anchored above (or below on coarse pointers / top edge) a single-message
 * text highlight, offering one-click partial-text quoting into the composer.
 */
export function SelectionQuotePopover({ messages, enabled }: { messages: readonly NativeMessage[]; enabled: boolean }) {
  const composer = useReply();
  const forward = useForward();
  const active = enabled && !!composer?.enabled && !forward?.selecting;
  const [selection, setSelection] = useState<DomSelectionQuote | null>(null);
  const [coords, setCoords] = useState<{ left: number; top: number; placement: "above" | "below" } | null>(null);
  const pillRef = useRef<HTMLDivElement>(null);
  const messagesRef = useRef(messages);
  messagesRef.current = messages;
  const activeArticleRef = useRef<HTMLElement | null>(null);

  const clear = useCallback(() => {
    setSelection(null);
    setCoords(null);
  }, []);

  const refresh = useCallback(() => {
    if (!active) {
      clear();
      return;
    }
    const next = resolveDomSelectionQuote(window.getSelection(), messagesRef.current);
    setSelection(next);
    if (!next) setCoords(null);
  }, [active, clear]);

  useEffect(() => {
    if (!active) {
      clear();
      return;
    }
    let frame = 0;
    const schedule = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(refresh);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        clear();
      } else {
        schedule();
      }
    };
    document.addEventListener("selectionchange", schedule);
    document.addEventListener("mouseup", schedule);
    document.addEventListener("keyup", onKeyDown);
    window.addEventListener("resize", clear);
    window.addEventListener("scroll", clear, true);
    return () => {
      cancelAnimationFrame(frame);
      document.removeEventListener("selectionchange", schedule);
      document.removeEventListener("mouseup", schedule);
      document.removeEventListener("keyup", onKeyDown);
      window.removeEventListener("resize", clear);
      window.removeEventListener("scroll", clear, true);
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
    const pillWidth = pill?.offsetWidth ?? 88;
    const pillHeight = pill?.offsetHeight ?? 34;
    const coarse = typeof window.matchMedia === "function" && window.matchMedia("(pointer: coarse)").matches;
    const preferBelow = coarse || selection.rect.top - pillHeight - VERTICAL_GAP < TOP_FLIP_THRESHOLD;
    const center = preferBelow ? (selection.rect.lastLeft + selection.rect.lastRight) / 2 : (selection.rect.left + selection.rect.right) / 2;
    const minLeft = EDGE_MARGIN + pillWidth / 2;
    const maxLeft = Math.max(minLeft, window.innerWidth - EDGE_MARGIN - pillWidth / 2);
    const left = Math.min(maxLeft, Math.max(minLeft, center));
    const rawTop = preferBelow ? selection.rect.bottom + VERTICAL_GAP : selection.rect.top - pillHeight - VERTICAL_GAP;
    const maxTop = Math.max(EDGE_MARGIN, window.innerHeight - pillHeight - EDGE_MARGIN);
    const top = Math.min(maxTop, Math.max(EDGE_MARGIN, rawTop));
    setCoords({ left, top, placement: preferBelow ? "below" : "above" });
  }, [selection]);

  if (!active || !selection || !composer) return null;

  return (
    <div
      ref={pillRef}
      className={`selection-quote-popover${coords?.placement === "below" ? " is-below" : ""}`}
      role="toolbar"
      aria-label={t("messageActions.quoteSelection")}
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
        <span>{t("messageActions.quoteSelection")}</span>
      </button>
    </div>
  );
}
