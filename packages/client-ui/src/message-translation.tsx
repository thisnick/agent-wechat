import type { NativeMessage } from "@agent-wechat/shared";
import {
  type CSSProperties,
  type KeyboardEvent as ReactKeyboardEvent,
  type RefObject,
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { createPortal } from "react-dom";
import type { Connection } from "./connection.ts";
import { emojiText } from "./emoji-text.ts";
import { t } from "./i18n.ts";
import { isMessageAnchorVisible } from "./message-menu-position.ts";
import {
  canTranslateMessage,
  EMPTY_READING_ENTRY,
  effectiveTranscript,
  effectiveTranslation,
  normalizeTranslationLanguage,
  TRANSLATION_LANGUAGES,
  translationLanguageLabel,
  type TranslationLanguageCode,
} from "./message-reading.ts";
import { Spinner } from "./primitives/spinner.tsx";
import { Icon } from "./ui.tsx";
import { useDismissableLayer } from "./use-dismissable-layer.ts";

const NOOP_SUBSCRIBE = () => () => {};
const EMPTY_SNAPSHOT = () => EMPTY_READING_ENTRY;
const MENU_PREFERRED_WIDTH = 184;
const MENU_MAX_HEIGHT = 220;
const MENU_MIN_HEIGHT = 96;
const MENU_GAP = 5;
const VIEWPORT_MARGIN = 8;

function elementChildren(el: Element): Element[] {
  if (el.children) return [...el.children];
  return [...el.childNodes].filter((node): node is Element => node.nodeType === 1);
}

function sameMenuStyle(a: CSSProperties | undefined, b: CSSProperties | undefined): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return a.left === b.left && a.top === b.top && a.bottom === b.bottom && a.width === b.width && a.maxHeight === b.maxHeight;
}

function computeLanguageMenuStyle(trigger: HTMLElement): CSSProperties | undefined {
  if (typeof trigger.getBoundingClientRect !== "function") return undefined;
  const vw = document.documentElement.clientWidth || window.innerWidth || 0;
  const vh = document.documentElement.clientHeight || window.innerHeight || 0;
  if (vw <= 0 || vh <= 0) return undefined;
  const rect = trigger.getBoundingClientRect();
  const rectBottom = rect.bottom ?? rect.top + rect.height;
  const scroller = typeof trigger.closest === "function" ? trigger.closest(".messages") : null;
  const container = scroller && typeof scroller.getBoundingClientRect === "function" ? scroller.getBoundingClientRect() : null;
  const containerBottom = container ? (container.bottom ?? container.top + container.height) : vh;
  const containerRight = container ? (container.right ?? container.left + container.width) : vw;

  const boundsTop = container ? Math.max(VIEWPORT_MARGIN, Math.ceil(container.top)) : VIEWPORT_MARGIN;
  const boundsBottom = container ? Math.min(vh - VIEWPORT_MARGIN, Math.floor(containerBottom)) : vh - VIEWPORT_MARGIN;
  const availHeight = Math.max(0, Math.floor(boundsBottom - boundsTop));
  if (availHeight <= 0) return undefined;

  const leftMin = container ? Math.max(VIEWPORT_MARGIN, Math.ceil(container.left)) : VIEWPORT_MARGIN;
  const rightMax = container ? Math.min(vw - VIEWPORT_MARGIN, Math.floor(containerRight)) : vw - VIEWPORT_MARGIN;
  const horizontalMin = rightMax - leftMin >= 120 ? leftMin : VIEWPORT_MARGIN;
  const horizontalMax = rightMax - leftMin >= 120 ? rightMax : vw - VIEWPORT_MARGIN;
  const width = Math.min(MENU_PREFERRED_WIDTH, Math.max(120, horizontalMax - horizontalMin));
  const left = Math.max(horizontalMin, Math.min(rect.left, horizontalMax - width));

  const spaceBelow = boundsBottom - (rectBottom + MENU_GAP);
  const spaceAbove = rect.top - MENU_GAP - boundsTop;
  const openBelow = spaceBelow >= MENU_MAX_HEIGHT || spaceBelow >= spaceAbove;
  const preferredSpace = openBelow ? spaceBelow : spaceAbove;
  const maxHeight = Math.min(MENU_MAX_HEIGHT, Math.min(availHeight, Math.max(Math.min(MENU_MIN_HEIGHT, availHeight), Math.floor(preferredSpace))));

  if (openBelow) {
    const top = Math.max(boundsTop, Math.min(Math.round(rectBottom + MENU_GAP), boundsBottom - maxHeight));
    return {
      position: "fixed",
      left: `${Math.round(left)}px`,
      top: `${top}px`,
      bottom: "auto",
      width: `${width}px`,
      maxHeight: `${maxHeight}px`,
    };
  }
  const bottomEdge = Math.min(boundsBottom, Math.max(Math.round(rect.top - MENU_GAP), boundsTop + maxHeight));
  return {
    position: "fixed",
    left: `${Math.round(left)}px`,
    top: "auto",
    bottom: `${Math.round(vh - bottomEdge)}px`,
    width: `${width}px`,
    maxHeight: `${maxHeight}px`,
  };
}

function focusElement(el: HTMLElement | null | undefined): void {
  if (el && typeof el.focus === "function") el.focus();
}

function canRestorePickerFocus(originTrigger: HTMLButtonElement | null): boolean {
  if (typeof document === "undefined") return false;
  const active = document.activeElement;
  if (active == null || active === document.body || active === document.documentElement) return true;
  return originTrigger != null && active === originTrigger;
}

function TranslationLanguagePicker({
  activeCode,
  label,
  disabled,
  triggerRef: externalTriggerRef,
  onSelect,
}: {
  activeCode: TranslationLanguageCode | null;
  label: string;
  disabled?: boolean;
  triggerRef?: RefObject<HTMLButtonElement | null>;
  onSelect: (code: TranslationLanguageCode) => void;
}) {
  const [open, setOpen] = useState(false);
  const [menuStyle, setMenuStyle] = useState<CSSProperties | undefined>(undefined);
  const wrapRef = useRef<HTMLSpanElement>(null);
  const localTriggerRef = useRef<HTMLButtonElement>(null);
  const triggerRef = externalTriggerRef ?? localTriggerRef;
  const menuRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (disabled) setOpen(false);
  }, [disabled]);

  const updatePosition = useCallback(() => {
    const trigger = triggerRef.current;
    if (!trigger || !isMessageAnchorVisible(trigger)) {
      setOpen(false);
      return false;
    }
    const next = computeLanguageMenuStyle(trigger);
    const menuEl = menuRef.current;
    if (menuEl && next) {
      menuEl.style.left = String(next.left ?? "");
      menuEl.style.top = String(next.top ?? "");
      menuEl.style.bottom = String(next.bottom ?? "");
      menuEl.style.width = String(next.width ?? "");
      menuEl.style.maxHeight = String(next.maxHeight ?? "");
    }
    setMenuStyle((prev) => (sameMenuStyle(prev, next) ? prev : next));
    return true;
  }, [triggerRef]);

  useLayoutEffect(() => {
    if (!open) return;
    if (!updatePosition()) return;
    const menuEl = menuRef.current;
    if (menuEl && typeof menuEl.querySelector === "function") {
      const initial =
        menuEl.querySelector<HTMLButtonElement>('[role="menuitemradio"][aria-checked="true"]') ??
        menuEl.querySelector<HTMLButtonElement>('[role="menuitemradio"]');
      focusElement(initial);
    }
    const onScroll = (event: Event) => {
      if (event.target instanceof Node && menuRef.current?.contains(event.target)) return;
      updatePosition();
    };
    const trigger = triggerRef.current;
    const scroller = trigger && typeof trigger.closest === "function" ? trigger.closest(".messages") : null;
    const visualViewport = window.visualViewport;
    let resizeObserver: ResizeObserver | undefined;
    const observed = new Set<Element>();
    const observeElement = (el: Element | null | undefined) => {
      if (!resizeObserver || !el || observed.has(el)) return;
      observed.add(el);
      resizeObserver.observe(el);
    };
    if (typeof ResizeObserver === "function") {
      resizeObserver = new ResizeObserver(() => updatePosition());
      observeElement(trigger);
      if (scroller) {
        observeElement(scroller);
        for (const child of elementChildren(scroller)) observeElement(child);
      } else {
        observeElement(trigger?.parentElement);
      }
    }
    let mutationObserver: MutationObserver | undefined;
    if (scroller && typeof MutationObserver === "function") {
      mutationObserver = new MutationObserver(() => {
        for (const child of elementChildren(scroller)) observeElement(child);
        updatePosition();
      });
      mutationObserver.observe(scroller, { childList: true });
    }
    window.addEventListener("resize", updatePosition);
    document.addEventListener("scroll", onScroll, true);
    visualViewport?.addEventListener("resize", updatePosition);
    visualViewport?.addEventListener("scroll", updatePosition);
    scroller?.addEventListener("load", updatePosition, true);
    return () => {
      resizeObserver?.disconnect();
      mutationObserver?.disconnect();
      window.removeEventListener("resize", updatePosition);
      document.removeEventListener("scroll", onScroll, true);
      visualViewport?.removeEventListener("resize", updatePosition);
      visualViewport?.removeEventListener("scroll", updatePosition);
      scroller?.removeEventListener("load", updatePosition, true);
    };
  }, [open, triggerRef, updatePosition]);

  useDismissableLayer(open, {
    isInside: (target) => Boolean(wrapRef.current?.contains(target) || menuRef.current?.contains(target)),
    onDismiss: () => setOpen(false),
    onEscapeDismiss: () => {
      setOpen(false);
      focusElement(triggerRef.current);
    },
  });

  const handleMenuKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    const items = [...event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="menuitemradio"]')];
    if (!items.length) return;
    const index = items.indexOf(document.activeElement as HTMLButtonElement);
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const delta = event.key === "ArrowDown" ? 1 : -1;
      const next = index < 0 ? (delta > 0 ? 0 : items.length - 1) : (index + delta + items.length) % items.length;
      focusElement(items[next]);
    } else if (event.key === "Home") {
      event.preventDefault();
      focusElement(items[0]);
    } else if (event.key === "End") {
      event.preventDefault();
      focusElement(items[items.length - 1]);
    } else if (event.key === "Escape" || event.key === "Tab") {
      event.preventDefault();
      setOpen(false);
      focusElement(triggerRef.current);
    }
  };

  const menu = open ? (
    <div
      ref={menuRef}
      className="translation-lang-menu"
      style={menuStyle}
      role="menu"
      tabIndex={-1}
      aria-label={t("messageTranslation.languages")}
      onKeyDown={handleMenuKeyDown}
    >
      {TRANSLATION_LANGUAGES.map((entry) => {
        const selected = activeCode === entry.code;
        return (
          <button
            key={entry.code}
            type="button"
            role="menuitemradio"
            aria-checked={selected}
            className={selected ? "is-selected" : undefined}
            onClick={() => {
              setOpen(false);
              focusElement(triggerRef.current);
              onSelect(entry.code);
            }}
          >
            <span>{entry.label}</span>
            {selected && <Icon name="check" />}
          </button>
        );
      })}
    </div>
  ) : null;

  const canPortal = typeof document !== "undefined" && Boolean(document.body) && typeof window !== "undefined" && typeof window.getComputedStyle === "function";

  return (
    <span className="translation-lang-wrap" ref={wrapRef}>
      <button
        ref={triggerRef}
        type="button"
        className="translation-lang-btn"
        aria-haspopup="menu"
        aria-expanded={open}
        aria-disabled={disabled || undefined}
        aria-label={t("messageTranslation.changeLanguage", { language: label })}
        onClick={() => {
          if (disabled) return;
          setOpen((value) => !value);
        }}
        onKeyDown={(event) => {
          if (disabled) return;
          if (!open && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
            event.preventDefault();
            setOpen(true);
          }
        }}
      >
        <Icon name="languages" />
        <span>{label}</span>
        <Icon name="down" />
      </button>
      {menu && (canPortal ? createPortal(menu, document.body) : menu)}
    </span>
  );
}

/** Inline translation block rendered inside a text, quoted-reply, or voice message bubble. */
export function MessageTranslationPanel({ message, connection }: { message: NativeMessage; connection: Connection }) {
  const store = connection.messageReading;
  const entry = useSyncExternalStore(
    store ? store.subscribe : NOOP_SUBSCRIBE,
    store ? () => store.entry(message.accountId, message.id) : EMPTY_SNAPSHOT,
    EMPTY_SNAPSHOT,
  );
  const footerPickerRef = useRef<HTMLButtonElement>(null);
  const noticePickerRef = useRef<HTMLButtonElement>(null);
  const restorePickerOriginRef = useRef<HTMLButtonElement | null>(null);
  useEffect(() => {
    store?.reconcileMessage(message);
  }, [store, message]);

  const eligible = Boolean(store && canTranslateMessage(message));
  const transcript = eligible ? effectiveTranscript(message, entry) : undefined;
  const translation = eligible ? effectiveTranslation(message, entry) : undefined;
  const hasTranslation = Boolean(translation?.text);
  const pendingVoiceTarget = transcript?.status === "done" && transcript.text.trim() ? null : entry.needsTranscriptForTranslation;
  const translationNotice = entry.translationNotice;

  useEffect(() => {
    if (!entry.translatingTo || !restorePickerOriginRef.current || typeof document === "undefined") return;
    const onFocusIn = (event: FocusEvent) => {
      const target = event.target;
      if (target !== restorePickerOriginRef.current && target !== footerPickerRef.current && target !== noticePickerRef.current) {
        restorePickerOriginRef.current = null;
      }
    };
    document.addEventListener("focusin", onFocusIn);
    return () => document.removeEventListener("focusin", onFocusIn);
  }, [entry.translatingTo]);

  useEffect(() => {
    if (entry.translatingTo) return;
    const origin = restorePickerOriginRef.current;
    if (!origin) return;
    restorePickerOriginRef.current = null;
    if (!eligible || !canRestorePickerFocus(origin)) return;
    if (hasTranslation) {
      focusElement(footerPickerRef.current);
    } else if (translationNotice?.kind === "not_needed") {
      focusElement(noticePickerRef.current);
    }
  }, [eligible, entry.translatingTo, hasTranslation, translationNotice?.kind]);

  if (!store || !eligible) return null;

  const hasContent = Boolean(entry.translatingTo || pendingVoiceTarget || translationNotice || hasTranslation);
  if (!hasContent) return null;

  const activeCode = normalizeTranslationLanguage(translation?.to);
  const activeLabel = translationLanguageLabel(translation?.to);

  return (
    <div className="translation-block">
      {pendingVoiceTarget && !entry.translatingTo && (
        <div className="translation-hint-row" role="status">
          <span>{t("messageTranslation.voiceNeedsTranscript")}</span>
          <span className="translation-inline-actions">
            <button
              type="button"
              className="translation-cta-btn"
              disabled={entry.transcribing}
              onClick={() => void store.transcribeAndTranslate(message, pendingVoiceTarget)}
            >
              {t("messageTranslation.transcribeAndTranslate")}
            </button>
            <button type="button" className="translation-clear-btn" onClick={() => store.dismissTranslationNotice(message)}>
              {t("messageTranslation.dismiss")}
            </button>
          </span>
        </div>
      )}

      {entry.translatingTo && (
        <div className="translation-loading" role="status">
          <Spinner size="xs" tone="accent" />
          <span>{t("messageTranslation.translatingTo", { language: translationLanguageLabel(entry.translatingTo) })}</span>
        </div>
      )}

      {translationNotice && !entry.translatingTo && (
        <div
          className={translationNotice.kind === "error" ? "translation-alert" : "translation-notice"}
          role={translationNotice.kind === "error" ? "alert" : "status"}
        >
          <span>{translationNotice.text}</span>
          <span className="translation-inline-actions">
            {translationNotice.kind === "not_needed" && !hasTranslation && (
              <TranslationLanguagePicker
                activeCode={translationNotice.targetLang}
                label={translationLanguageLabel(translationNotice.targetLang)}
                triggerRef={noticePickerRef}
                onSelect={(code) => {
                  restorePickerOriginRef.current = noticePickerRef.current;
                  void store.translate(message, code, true);
                }}
              />
            )}
            {translationNotice.retryable && (
              <button
                type="button"
                className="translation-clear-btn is-error-action"
                onClick={() => void store.translate(message, translationNotice.targetLang, false)}
              >
                {t("messageTranslation.retry")}
              </button>
            )}
            <button type="button" className="translation-clear-btn" onClick={() => store.dismissTranslationNotice(message)}>
              {t("messageTranslation.dismiss")}
            </button>
          </span>
        </div>
      )}

      {hasTranslation && translation && (
        <>
          <p className="translation-text">{emojiText(translation.text)}</p>
          <div className="translation-foot">
            <TranslationLanguagePicker
              activeCode={activeCode}
              label={activeLabel}
              disabled={Boolean(entry.translatingTo || entry.clearingTranslation)}
              triggerRef={footerPickerRef}
              onSelect={(code) => void store.translate(message, code, true)}
            />
            <button
              type="button"
              className="translation-clear-btn"
              disabled={Boolean(entry.translatingTo || entry.clearingTranslation)}
              onClick={() => void store.clearTranslation(message)}
            >
              {entry.clearingTranslation ? t("messageTranslation.clearing") : t("messageTranslation.clear")}
            </button>
          </div>
        </>
      )}
    </div>
  );
}
