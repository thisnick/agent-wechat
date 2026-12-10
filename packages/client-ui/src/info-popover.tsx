import { type ReactNode, useEffect, useId, useRef, useState } from "react";
import { Info } from "lucide-react";
import "./info-popover.css";

/**
 * Progressive-disclosure info button (`ⓘ`) that opens a concise popover on hover,
 * focus or click and dismisses cleanly on `Escape` or an outside click.
 */
export function InfoPopover({
  label,
  title,
  children,
  placement = "bottom",
  align = "end",
  className = "",
}: {
  label: string;
  title?: string;
  children: ReactNode;
  placement?: "top" | "bottom";
  align?: "start" | "center" | "end";
  className?: string;
}) {
  const [pinned, setPinned] = useState(false);
  const [hovered, setHovered] = useState(false);
  const [focused, setFocused] = useState(false);
  const open = pinned || hovered || focused;
  const wrapperRef = useRef<HTMLSpanElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const suppressFocusRef = useRef(false);
  const popoverId = useId();
  const titleId = useId();

  useEffect(() => {
    const wrapper = wrapperRef.current;
    if (!wrapper) return;
    const onEnter = () => setHovered(true);
    const onLeave = () => setHovered(false);
    const onFocusIn = () => {
      if (suppressFocusRef.current) {
        suppressFocusRef.current = false;
        return;
      }
      setFocused(true);
    };
    const onFocusOut = (event: FocusEvent) => {
      if (!wrapper.contains(event.relatedTarget as Node | null)) {
        setFocused(false);
      }
    };
    wrapper.addEventListener("pointerenter", onEnter);
    wrapper.addEventListener("pointerleave", onLeave);
    wrapper.addEventListener("focusin", onFocusIn);
    wrapper.addEventListener("focusout", onFocusOut);
    return () => {
      wrapper.removeEventListener("pointerenter", onEnter);
      wrapper.removeEventListener("pointerleave", onLeave);
      wrapper.removeEventListener("focusin", onFocusIn);
      wrapper.removeEventListener("focusout", onFocusOut);
    };
  }, []);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: PointerEvent) => {
      if (wrapperRef.current && !wrapperRef.current.contains(event.target as Node)) {
        setPinned(false);
        setHovered(false);
        setFocused(false);
      }
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.stopPropagation();
      const hadFocusInside = Boolean(wrapperRef.current?.contains(document.activeElement));
      setPinned(false);
      setHovered(false);
      setFocused(false);
      if (hadFocusInside && document.activeElement !== triggerRef.current) {
        suppressFocusRef.current = true;
        triggerRef.current?.focus();
      }
    };
    document.addEventListener("pointerdown", onPointerDown);
    document.addEventListener("keydown", onKeyDown, true);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown, true);
    };
  }, [open]);

  return (
    <span ref={wrapperRef} className={`info-popover ${className}`.trim()}>
      <button
        ref={triggerRef}
        type="button"
        className="info-popover-trigger"
        aria-label={label}
        aria-expanded={open}
        aria-controls={popoverId}
        onClick={(event) => {
          event.stopPropagation();
          setPinned((current) => {
            const next = !current;
            if (!next) {
              setHovered(false);
              setFocused(false);
            }
            return next;
          });
        }}
      >
        <Info size={14} strokeWidth={1.8} aria-hidden="true" />
      </button>
      {open && (
        <div
          id={popoverId}
          role="dialog"
          aria-labelledby={title ? titleId : undefined}
          aria-label={title ? undefined : label}
          className={`info-popover-panel placement-${placement} align-${align}`}
        >
          {title && (
            <strong id={titleId} className="info-popover-title">
              {title}
            </strong>
          )}
          <div className="info-popover-body">{children}</div>
        </div>
      )}
    </span>
  );
}
