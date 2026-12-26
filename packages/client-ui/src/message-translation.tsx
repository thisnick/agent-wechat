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
const MENU_GAP = 5;
const VIEWPORT_MARGIN = 8;

function computeLanguageMenuStyle(trigger: HTMLElement): CSSProperties | undefined {
  if (typeof trigger.getBoundingClientRect !== "function") return undefined;
  const vw = window.innerWidth || 0;
  const vh = window.innerHeight || 0;
  if (vw <= 0 || vh <= 0) return undefined;
  const rect = trigger.getBoundingClientRect();
  const width = Math.min(MENU_PREFERRED_WIDTH, Math.max(120, vw - VIEWPORT_MARGIN * 2));
  const left = Math.max(VIEWPORT_MARGIN, Math.min(rect.left, vw - width - VIEWPORT_MARGIN));
  const spaceBelow = vh - rect.bottom - MENU_GAP - VIEWPORT_MARGIN;
  const spaceAbove = rect.top - MENU_GAP - VIEWPORT_MARGIN;
  const openBelow = spaceBelow >= MENU_MAX_HEIGHT || spaceBelow >= spaceAbove;
  const maxHeight = Math.max(96, Math.min(MENU_MAX_HEIGHT, Math.floor(openBelow ? spaceBelow : spaceAbove)));
  return openBelow
    ? {
        position: "fixed",
        left: `${Math.round(left)}px`,
        top: `${Math.round(rect.bottom + MENU_GAP)}px`,
        bottom: "auto",
        width: `${width}px`,
        maxHeight: `${maxHeight}px`,
      }
    : {
        position: "fixed",
        left: `${Math.round(left)}px`,
        top: "auto",
        bottom: `${Math.round(vh - rect.top + MENU_GAP)}px`,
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
    if (!trigger) return;
    setMenuStyle(computeLanguageMenuStyle(trigger));
  }, [triggerRef]);

  useLayoutEffect(() => {
    if (!open) return;
    updatePosition();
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
    window.addEventListener("resize", updatePosition);
    document.addEventListener("scroll", onScroll, true);
    return () => {
      window.removeEventListener("resize", updatePosition);
      document.removeEventListener("scroll", onScroll, true);
    };
  }, [open, updatePosition]);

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
