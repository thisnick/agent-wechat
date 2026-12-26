import { useImperativeHandle, type ReactNode, type Ref } from "react";
import { createPortal } from "react-dom";
import type { InfoPopoverAlign, InfoPopoverSide } from "./info-popover-state.ts";
import { Icon } from "./ui.tsx";
import { useInfoPopover } from "./use-info-popover.ts";
import "./info-popover.css";

export type InfoPopoverHandle = {
  open: () => void;
  close: () => void;
  toggle: () => void;
  contains: (node: Node | null) => boolean;
};

export type InfoPopoverProps = {
  /** Accessible name for the info trigger button. */
  label: string;
  /** Optional imperative handle to open, close, or toggle this popover from an adjacent disabled control. */
  popoverRef?: Ref<InfoPopoverHandle>;
  /** Optional adjacent element whose clicks toggle the popover without triggering outside-dismiss first. */
  ignoreOutsideRef?: React.RefObject<HTMLElement | null>;
  /** True when the popover contains interactive controls (uses `role="dialog"` and manages keyboard focus). */
  interactive?: boolean;
  /** Optional short bold heading shown above the body copy. */
  title?: string;
  /** Concise explanation shown inside the popover. */
  children?: ReactNode;
  /** Alternative plain-text body when not passing `children`. */
  description?: string;
  /** Preferred horizontal alignment relative to the trigger button. Defaults to `"end"`. */
  align?: InfoPopoverAlign;
  /** Preferred vertical placement relative to the trigger button. Defaults to `"bottom"`. */
  side?: InfoPopoverSide;
  /** Alias for `side` kept for compatibility across callers. */
  placement?: InfoPopoverSide;
  /** Optional extra class name on the wrapper element. */
  className?: string;
};

/**
 * Reusable progressive-disclosure `ⓘ` button. Opens on mouse hover, keyboard focus,
 * or click/tap; portals to the enclosing `<dialog>` or `document.body` and promotes to the
 * browser top layer (`popover="manual"`) so scrollable sidebars and dialogs never clip it.
 */
export function InfoPopover({
  label,
  popoverRef,
  ignoreOutsideRef,
  interactive = false,
  title,
  children,
  description,
  align = "end",
  side,
  placement,
  className,
}: InfoPopoverProps) {
  const { id, open, rootRef, triggerRef, panelRef, portalContainer, openPinned, dismiss, togglePopover, contains, triggerProps, panelProps } = useInfoPopover({
    interactive,
    align,
    side: side ?? placement ?? "bottom",
    ignoreOutsideRef,
  });
  const body = children ?? description;

  useImperativeHandle(
    popoverRef,
    () => ({
      open: openPinned,
      close: dismiss,
      toggle: togglePopover,
      contains,
    }),
    [contains, dismiss, openPinned, togglePopover],
  );

  return (
    <span ref={rootRef} className={className ? `info-popover ${className}` : "info-popover"}>
      <button
        ref={triggerRef}
        type="button"
        className={`info-popover-trigger${open ? " is-open" : ""}`}
        aria-label={label}
        aria-expanded={open}
        aria-describedby={!interactive && open ? id : undefined}
        aria-controls={interactive && open ? id : undefined}
        aria-haspopup={interactive ? "dialog" : undefined}
        {...triggerProps}
      >
        <Icon name="info" />
      </button>
      {portalContainer &&
        createPortal(
          interactive ? (
            <div ref={panelRef} id={id} popover="manual" role="dialog" aria-label={label} tabIndex={-1} className="info-popover-panel" {...panelProps}>
              {title && <strong className="info-popover-title">{title}</strong>}
              <span className="info-popover-body">{body}</span>
            </div>
          ) : (
            <div ref={panelRef} id={id} popover="manual" role="tooltip" tabIndex={-1} className="info-popover-panel" {...panelProps}>
              {title && <strong className="info-popover-title">{title}</strong>}
              <span className="info-popover-body">{body}</span>
            </div>
          ),
          portalContainer,
        )}
    </span>
  );
}
