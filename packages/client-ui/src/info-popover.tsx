import { useEffect, useId, useRef, useState, type FocusEvent, type ReactNode } from "react";
import { INITIAL_INFO_POPOVER_STATE, isInfoPopoverOpen, reduceInfoPopoverState, type InfoPopoverState } from "./info-popover-state.ts";
import { Icon } from "./ui.tsx";
import "./info-popover.css";

export type InfoPopoverProps = {
  /** Accessible label for the info trigger button. */
  label: string;
  /** Optional short bold heading shown above the body copy. */
  title?: string;
  /** Concise explanation shown inside the popover. */
  children: ReactNode;
  /** Horizontal alignment relative to the trigger button. Defaults to `"end"`. */
  align?: "start" | "center" | "end";
  /** Vertical placement relative to the trigger button. Defaults to `"bottom"`. */
  side?: "top" | "bottom";
  /** Optional extra class name on the wrapper element. */
  className?: string;
};

/**
 * Reusable progressive-disclosure `ⓘ` button. Opens on hover, keyboard focus,
 * or click/tap; dismisses on Escape (before parent dialogs) or outside pointer press.
 */
export function InfoPopover({ label, title, children, align = "end", side = "bottom", className }: InfoPopoverProps) {
  const id = useId();
  const rootRef = useRef<HTMLSpanElement>(null);
  const [state, setState] = useState<InfoPopoverState>(INITIAL_INFO_POPOVER_STATE);
  const open = isInfoPopoverOpen(state);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: PointerEvent) => {
      if (rootRef.current && !rootRef.current.contains(event.target as Node | null)) {
        setState((current) => reduceInfoPopoverState(current, "dismiss"));
      }
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      // Close only the open popover first so a parent modal <dialog> stays open.
      event.preventDefault();
      event.stopPropagation();
      setState((current) => reduceInfoPopoverState(current, "dismiss"));
    };
    document.addEventListener("pointerdown", onPointerDown, true);
    document.addEventListener("keydown", onKeyDown, true);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown, true);
      document.removeEventListener("keydown", onKeyDown, true);
    };
  }, [open]);

  const handleBlur = (event: FocusEvent<HTMLSpanElement>) => {
    if (rootRef.current?.contains(event.relatedTarget as Node | null)) return;
    setState((current) => reduceInfoPopoverState(current, "blur"));
  };

  return (
    <span
      ref={rootRef}
      className={className ? `info-popover ${className}` : "info-popover"}
      onMouseEnter={() => setState((current) => reduceInfoPopoverState(current, "mouseEnter"))}
      onMouseLeave={() => setState((current) => reduceInfoPopoverState(current, "mouseLeave"))}
      onBlur={handleBlur}
    >
      <button
        type="button"
        className={`info-popover-trigger${open ? " is-open" : ""}`}
        aria-label={label}
        aria-expanded={open}
        aria-describedby={open ? id : undefined}
        onFocus={() => setState((current) => reduceInfoPopoverState(current, "focus"))}
        onClick={(event) => {
          event.stopPropagation();
          setState((current) => reduceInfoPopoverState(current, "toggleClick"));
        }}
      >
        <Icon name="info" />
      </button>
      {open && (
        <span id={id} className={`info-popover-panel info-popover-${side} info-popover-align-${align}`} role="tooltip">
          {title && <strong className="info-popover-title">{title}</strong>}
          <span className="info-popover-body">{children}</span>
        </span>
      )}
    </span>
  );
}
