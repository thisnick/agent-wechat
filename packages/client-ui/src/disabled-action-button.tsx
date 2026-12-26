import { useId, type ReactNode } from "react";
import { createPortal } from "react-dom";
import type { InfoPopoverAlign, InfoPopoverSide } from "./info-popover-state.ts";
import { useInfoPopover } from "./use-info-popover.ts";
import "./info-popover.css";

export type DisabledActionButtonProps = {
  /** Explanation shown in the tooltip on hover, keyboard focus, or click/tap. */
  reason: string;
  /** Button label and optional icon. */
  children: ReactNode;
  /** Optional class name forwarded to the `<button>` element. */
  className?: string;
  /** Preferred horizontal alignment relative to the button. Defaults to `"end"`. */
  align?: InfoPopoverAlign;
  /** Preferred vertical placement relative to the button. Defaults to `"top"`. */
  side?: InfoPopoverSide;
};

/**
 * Renders an `aria-disabled="true"` button that stays hoverable, focusable, and tappable
 * so users can reveal why the action is unavailable without taking up inline bar space.
 * Screen readers always receive `reason` via `aria-describedby`.
 */
export function DisabledActionButton({ reason, children, className, align = "end", side = "top" }: DisabledActionButtonProps) {
  const srId = useId();
  const { id, open, rootRef, triggerRef, panelRef, portalContainer, triggerProps, panelProps } = useInfoPopover({
    align,
    side,
  });

  return (
    <span ref={rootRef} className="info-popover">
      <button ref={triggerRef} type="button" className={className} aria-disabled="true" aria-describedby={open ? id : srId} {...triggerProps}>
        {children}
      </button>
      {!open && (
        <span id={srId} className="sr-only">
          {reason}
        </span>
      )}
      {portalContainer &&
        createPortal(
          <div ref={panelRef} id={id} popover="manual" role="tooltip" tabIndex={-1} className="info-popover-panel" {...panelProps}>
            <span className="info-popover-body">{reason}</span>
          </div>,
          portalContainer,
        )}
    </span>
  );
}
