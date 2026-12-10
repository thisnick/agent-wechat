import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Icon } from "./ui.tsx";

/**
 * Accessible progressive-disclosure `ⓘ` popover. Opens on hover, keyboard focus, or click/tap,
 * dismisses on Escape or outside interaction, and portals to `document.body` so scrollable sidebars
 * never clip it.
 */
export function InfoPopover({ label, title, description, className = "" }: { label: string; title?: string; description: string; className?: string }) {
  const [hovered, setHovered] = useState(false);
  const [focused, setFocused] = useState(false);
  const [pinned, setPinned] = useState(false);
  const open = hovered || focused || pinned;
  const trigger = useRef<HTMLButtonElement>(null);
  const card = useRef<HTMLDivElement>(null);
  const closeTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const popoverId = useId();

  const clearTimer = () => {
    clearTimeout(closeTimer.current);
  };
  const scheduleHoverClose = () => {
    clearTimer();
    closeTimer.current = setTimeout(() => setHovered(false), 120);
  };

  useEffect(() => () => clearTimeout(closeTimer.current), []);

  useLayoutEffect(() => {
    if (!open || !trigger.current || !card.current) return;
    const anchor = trigger.current.getBoundingClientRect();
    const { width, height } = card.current.getBoundingClientRect();
    const margin = 8;
    const below = anchor.bottom + 8;
    const fitsBelow = below + height <= innerHeight - margin;
    const top = fitsBelow ? below : Math.max(margin, anchor.top - height - 8);
    const preferredLeft = anchor.left + anchor.width / 2 - width / 2;
    const left = Math.max(margin, Math.min(preferredLeft, innerWidth - width - margin));
    card.current.style.left = `${left}px`;
    card.current.style.top = `${top}px`;
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const dismiss = () => {
      clearTimeout(closeTimer.current);
      setHovered(false);
      setFocused(false);
      setPinned(false);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        dismiss();
      }
    };
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node;
      if (!trigger.current?.contains(target) && !card.current?.contains(target)) dismiss();
    };
    document.addEventListener("keydown", onKeyDown, true);
    document.addEventListener("pointerdown", onPointerDown);
    document.addEventListener("scroll", dismiss, true);
    window.addEventListener("resize", dismiss);
    return () => {
      document.removeEventListener("keydown", onKeyDown, true);
      document.removeEventListener("pointerdown", onPointerDown);
      document.removeEventListener("scroll", dismiss, true);
      window.removeEventListener("resize", dismiss);
    };
  }, [open]);

  return (
    <span className={`info-popover ${className}`}>
      <button
        ref={trigger}
        type="button"
        className="info-popover-trigger"
        aria-label={label}
        aria-expanded={open}
        aria-describedby={open ? popoverId : undefined}
        onPointerEnter={(event) => {
          if (event.pointerType === "mouse") {
            clearTimer();
            setHovered(true);
          }
        }}
        onPointerLeave={(event) => {
          if (event.pointerType === "mouse") scheduleHoverClose();
        }}
        onFocus={() => setFocused(true)}
        onBlur={(event) => {
          if (!card.current?.contains(event.relatedTarget as Node | null)) setFocused(false);
        }}
        onClick={(event) => {
          event.stopPropagation();
          clearTimer();
          setPinned((current) => !current);
        }}
      >
        <Icon name="info" />
      </button>
      {open &&
        createPortal(
          <div
            ref={card}
            id={popoverId}
            role="tooltip"
            className="info-popover-card"
            onPointerEnter={() => clearTimer()}
            onPointerLeave={(event) => {
              if (event.pointerType === "mouse") scheduleHoverClose();
            }}
          >
            {title && <strong className="info-popover-title">{title}</strong>}
            <p className="info-popover-body">{description}</p>
          </div>,
          document.body,
        )}
    </span>
  );
}
