import { type CSSProperties, useCallback, useEffect, useId, useRef } from "react";
import {
  CHAT_FONT_SIZES,
  CHAT_FONT_SIZE_PX,
  DEFAULT_CHAT_FONT_SIZE,
  chatFontSizeAt,
  chatFontSizeIndex,
  useChatFontSize,
  type ChatFontSize,
} from "./chat-font-size.ts";
import { t } from "./i18n.ts";
import "./font-size-setting.css";

const PULSE_PEEK_MS = 1100;

function fullSizeLabel(size: ChatFontSize): string {
  switch (size) {
    case "small":
      return t("settings.chatFontSizeSmall");
    case "default":
      return t("settings.chatFontSizeDefault");
    case "medium":
      return t("settings.chatFontSizeMedium");
    case "large":
      return t("settings.chatFontSizeLarge");
    case "xlarge":
      return t("settings.chatFontSizeXLarge");
    case "xxlarge":
      return t("settings.chatFontSizeLargest");
  }
}

function stopLabel(size: ChatFontSize): string {
  return size === "xlarge" ? t("settings.chatFontSizeXLargeShort") : fullSizeLabel(size);
}

/**
 * Stepped chat font size control under Settings -> General -> Display.
 * When a live conversation is visible behind Settings (`canPeekChat`), dragging or
 * adjusting the slider temporarily yields the dialog chrome so the user previews
 * real messages resizing in place; otherwise shows a single compact sample bubble.
 */
export function FontSizeSetting({ canPeekChat = false, onPeekingChange }: { canPeekChat?: boolean; onPeekingChange?: (peeking: boolean) => void }) {
  const sliderId = useId();
  const groupRef = useRef<HTMLDivElement | null>(null);
  const sliderRef = useRef<HTMLInputElement | null>(null);
  const [fontSize, setFontSize] = useChatFontSize();
  const draggingRef = useRef(false);
  const pulseTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const onPeekingChangeRef = useRef(onPeekingChange);
  onPeekingChangeRef.current = onPeekingChange;

  const clearPulseTimer = useCallback(() => {
    if (pulseTimerRef.current !== null) {
      clearTimeout(pulseTimerRef.current);
      pulseTimerRef.current = null;
    }
  }, []);

  const endDrag = useCallback((event?: Event) => {
    if (event && "isPrimary" in event && (event as PointerEvent).isPrimary === false) return;
    if (!draggingRef.current) return;
    draggingRef.current = false;
    onPeekingChangeRef.current?.(false);
  }, []);

  const triggerPulsePeek = useCallback(() => {
    if (!canPeekChat || draggingRef.current) return;
    clearPulseTimer();
    onPeekingChangeRef.current?.(true);
    pulseTimerRef.current = setTimeout(() => {
      pulseTimerRef.current = null;
      if (!draggingRef.current) onPeekingChangeRef.current?.(false);
    }, PULSE_PEEK_MS);
  }, [canPeekChat, clearPulseTimer]);

  useEffect(() => {
    if (!canPeekChat) {
      clearPulseTimer();
      draggingRef.current = false;
      onPeekingChangeRef.current?.(false);
    }
  }, [canPeekChat, clearPulseTimer]);

  useEffect(() => {
    if (typeof globalThis.addEventListener !== "function") return;
    globalThis.addEventListener("pointerup", endDrag);
    globalThis.addEventListener("pointercancel", endDrag);
    globalThis.addEventListener("blur", endDrag);
    return () => {
      globalThis.removeEventListener("pointerup", endDrag);
      globalThis.removeEventListener("pointercancel", endDrag);
      globalThis.removeEventListener("blur", endDrag);
      clearPulseTimer();
      draggingRef.current = false;
      onPeekingChangeRef.current?.(false);
    };
  }, [endDrag, clearPulseTimer]);

  const activeIndex = chatFontSizeIndex(fontSize);
  const maxIndex = CHAT_FONT_SIZES.length - 1;
  const stepRatio = maxIndex > 0 ? activeIndex / maxIndex : 0;
  const activePx = CHAT_FONT_SIZE_PX[fontSize];
  const activeLabel = fullSizeLabel(fontSize);

  function selectLevel(next: ChatFontSize, pulse = false) {
    setFontSize(next);
    if (pulse) triggerPulsePeek();
  }

  function handleControlBlur(event: { relatedTarget: EventTarget | null }) {
    if (draggingRef.current) return;
    const next = event.relatedTarget as Node | null;
    if (next && groupRef.current?.contains?.(next)) return;
    clearPulseTimer();
    onPeekingChangeRef.current?.(false);
  }

  return (
    <div ref={groupRef} className="setting font-size-setting">
      <div className="font-size-head">
        <label htmlFor={sliderId}>
          <strong>{t("settings.chatFontSize")}</strong>
        </label>
        <div className="font-size-meta">
          <span className="font-size-pill">{t("settings.chatFontSizeReadout", { label: activeLabel, size: activePx })}</span>
          {fontSize !== DEFAULT_CHAT_FONT_SIZE && (
            <button
              type="button"
              className="font-size-reset"
              onBlur={handleControlBlur}
              onClick={() => {
                selectLevel(DEFAULT_CHAT_FONT_SIZE, true);
                sliderRef.current?.focus();
              }}
            >
              {t("settings.chatFontSizeReset")}
            </button>
          )}
        </div>
      </div>

      <div className="font-size-slider-row">
        <span className="font-size-glyph-sm" aria-hidden="true">
          A
        </span>
        <div className="font-size-slider-wrap">
          <input
            ref={sliderRef}
            id={sliderId}
            type="range"
            className="font-size-range"
            min={0}
            max={maxIndex}
            step={1}
            value={activeIndex}
            style={{ "--step-ratio": String(stepRatio) } as CSSProperties}
            aria-valuetext={t("settings.chatFontSizeValueText", { label: activeLabel, size: activePx })}
            onBlur={handleControlBlur}
            onPointerDown={(event) => {
              if (!canPeekChat || event.isPrimary === false || (event.pointerType === "mouse" && event.button !== 0)) return;
              clearPulseTimer();
              draggingRef.current = true;
              onPeekingChangeRef.current?.(true);
            }}
            onChange={(event) => {
              const next = chatFontSizeAt(Number(event.currentTarget.value));
              selectLevel(next, !draggingRef.current);
            }}
          />
          <div className="font-size-stops">
            {CHAT_FONT_SIZES.map((level, index) => {
              const selected = level === fontSize;
              const isDefault = level === DEFAULT_CHAT_FONT_SIZE;
              const full = fullSizeLabel(level);
              return (
                <button
                  key={level}
                  type="button"
                  className={`font-size-stop${isDefault ? " is-default" : ""}${selected ? " is-selected" : ""}`}
                  style={{ "--at": String(maxIndex > 0 ? index / maxIndex : 0) } as CSSProperties}
                  aria-label={t("settings.chatFontSizeValueText", { label: full, size: CHAT_FONT_SIZE_PX[level] })}
                  aria-pressed={selected}
                  onBlur={handleControlBlur}
                  onClick={() => selectLevel(level, true)}
                >
                  <span className="font-size-stop-tick" aria-hidden="true" />
                  <span aria-hidden="true">{stopLabel(level)}</span>
                </button>
              );
            })}
          </div>
        </div>
        <span className="font-size-glyph-lg" aria-hidden="true">
          A
        </span>
      </div>

      {!canPeekChat && (
        <div className="font-size-fallback-preview" aria-hidden="true">
          <div className="bubble">
            <p>{t("settings.chatFontSizeSample")}</p>
          </div>
        </div>
      )}
    </div>
  );
}
