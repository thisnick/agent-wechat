import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { Info } from "lucide-react";

/**
 * Accessible inline `ⓘ` popover that explains a non-obvious WeChat setting without
 * repeating constant helper copy across the card. Opens on hover, keyboard focus,
 * or click; dismisses on `Escape` (without closing an enclosing dialog) or outside click.
 */
export function InfoPopover({
  label,
  triggerText,
  align = "start",
  className = "",
  children,
}: {
  /** Accessible name for the trigger button (e.g. "About Chats only"). */
  label: string;
  /** Optional inline text shown beside the `ⓘ` icon inside the trigger button. */
  triggerText?: string;
  align?: "start" | "end" | "center";
  className?: string;
  children: ReactNode;
}) {
  const id = useId();
  const rootRef = useRef<HTMLSpanElement>(null);
  const [pinned, setPinned] = useState(false);
  const [hovered, setHovered] = useState(false);
  const [focused, setFocused] = useState(false);
  const open = pinned || hovered || focused;

  useEffect(() => {
    const root = rootRef.current;
    if (!root) return;
    const enter = () => setHovered(true);
    const leave = () => setHovered(false);
    const focusOut = (event: FocusEvent) => {
      if (!root.contains(event.relatedTarget as Node | null)) {
        setFocused(false);
        setPinned(false);
      }
    };
    root.addEventListener("mouseenter", enter);
    root.addEventListener("mouseleave", leave);
    root.addEventListener("focusout", focusOut);
    return () => {
      root.removeEventListener("mouseenter", enter);
      root.removeEventListener("mouseleave", leave);
      root.removeEventListener("focusout", focusOut);
    };
  }, []);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: PointerEvent) => {
      if (rootRef.current && !rootRef.current.contains(event.target as Node)) {
        setPinned(false);
        setHovered(false);
        setFocused(false);
      }
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      setPinned(false);
      setHovered(false);
      setFocused(false);
    };
    document.addEventListener("pointerdown", onPointerDown);
    document.addEventListener("keydown", onKeyDown, true);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown, true);
    };
  }, [open]);

  return (
    <span ref={rootRef} className={`info-popover-wrap${className ? ` ${className}` : ""}`}>
      <button
        type="button"
        className={`info-popover-trigger${triggerText ? " info-popover-trigger-labeled" : ""}`}
        aria-label={triggerText ? undefined : label}
        aria-expanded={open}
        aria-controls={id}
        onFocus={() => setFocused(true)}
        onClick={(event) => {
          event.preventDefault();
          event.stopPropagation();
          setPinned((current) => !current);
        }}
      >
        {triggerText && <span>{triggerText}</span>}
        <Info className="info-popover-icon" size={14} strokeWidth={1.9} aria-hidden="true" />
      </button>
      {open && (
        <div id={id} role="tooltip" className={`info-popover-panel info-popover-${align}`}>
          {children}
        </div>
      )}
    </span>
  );
}
