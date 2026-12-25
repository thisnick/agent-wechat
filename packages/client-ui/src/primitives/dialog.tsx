import { type DragEvent, type ReactNode, type Ref, type RefObject, useCallback, useEffect, useRef } from "react";
import { createPortal } from "react-dom";
import "./dialog.css";

export type DialogSize = "sm" | "md" | "lg" | "xl";

function isBackdropEvent(event: { target: EventTarget | null; currentTarget: HTMLDialogElement; clientX: number; clientY: number }): boolean {
  if (event.target !== event.currentTarget) return false;
  if (typeof event.currentTarget.getBoundingClientRect !== "function") return true;
  const rect = event.currentTarget.getBoundingClientRect();
  if (rect.width === 0 && rect.height === 0) return true;
  return event.clientX < rect.left || event.clientX > rect.right || event.clientY < rect.top || event.clientY > rect.bottom;
}

export interface DialogProps {
  /** Dialog body content (typically starting with `<ModalHeader>`). */
  children: ReactNode;
  /** Called when the user dismisses the dialog via Escape, backdrop click, or native close. */
  onClose: () => void;
  /**
   * Optional Escape (`cancel`) handler when Escape differs from `onClose`
   * (for example, stepping back through nested views before closing).
   */
  onEscape?: () => void;
  /** Accessible dialog label when no `labelledBy` heading id is provided. */
  label?: string;
  /** ID of the visible heading element (for example `<ModalHeader titleId={id} />`). */
  labelledBy?: string;
  /** Optional ID of the dialog's descriptive body text. */
  describedBy?: string;
  /** Exposes `aria-busy` on the dialog for assistive technologies. */
  busy?: boolean;
  /** Blocks Escape and backdrop dismissal while an in-flight action is running. */
  closeDisabled?: boolean;
  /** Closes on drag-release-safe backdrop clicks. Defaults to `true`. */
  closeOnBackdrop?: boolean;
  /** Width preset (`sm` 400px, `md` 460px, `lg` 600px, `xl` 760px). Defaults to `"md"`. */
  size?: DialogSize;
  /**
   * Applies default inset padding and vertical overflow scrolling. Pass `false` for
   * structured flex or full-bleed modals that manage their own header/body/footer bands.
   * Defaults to `true`.
   */
  padded?: boolean;
  /**
   * Yields the dialog surface and clears its backdrop so the page behind can be previewed live
   * (for example while dragging a display slider). Defaults to `false`.
   */
  peeking?: boolean;
  /** Optional element ref focused immediately after `showModal()` opens the dialog. */
  initialFocusRef?: RefObject<HTMLElement | null>;
  /** Restores focus to the previously active element on unmount. Defaults to `true`. */
  restoreFocus?: boolean;
  /** Optional ref forwarded to the underlying `<dialog>` element. */
  ref?: Ref<HTMLDialogElement>;
  /** Optional extra class name(s) appended to `ui-dialog`. */
  className?: string;
  /** Optional drag-over handler for drop-capable dialogs. */
  onDragOver?: (event: DragEvent<HTMLDialogElement>) => void;
  /** Optional drop handler for drop-capable dialogs. */
  onDrop?: (event: DragEvent<HTMLDialogElement>) => void;
}

/**
 * Shared native modal `<dialog>` shell. Portals to `document.body`, manages `showModal()` /
 * `close()` and focus restoration, prevents drag-release backdrop dismissals, isolates
 * wheel/key/touch portal events from underlying scrollers, and standardizes modal framing
 * and backdrop.
 */
export function Dialog({
  children,
  onClose,
  onEscape,
  label,
  labelledBy,
  describedBy,
  busy = false,
  closeDisabled = false,
  closeOnBackdrop = true,
  size = "md",
  padded = true,
  peeking = false,
  initialFocusRef,
  restoreFocus = true,
  ref,
  className,
  onDragOver,
  onDrop,
}: DialogProps) {
  const dialogRef = useRef<HTMLDialogElement | null>(null);
  const backdropDownRef = useRef(false);
  const closingInCleanupRef = useRef(false);
  const reopenFrameRef = useRef<number | null>(null);
  const latestRef = useRef({
    onClose,
    onEscape,
    closeDisabled,
    initialFocusRef,
    restoreFocus,
  });
  latestRef.current = {
    onClose,
    onEscape,
    closeDisabled,
    initialFocusRef,
    restoreFocus,
  };

  const setDialogNode = useCallback(
    (node: HTMLDialogElement | null) => {
      dialogRef.current = node;
      if (typeof ref === "function") ref(node);
      else if (ref) ref.current = node;
    },
    [ref],
  );

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    closingInCleanupRef.current = false;
    const previousFocus = document.activeElement;
    if (!dialog.open && typeof dialog.showModal === "function") {
      dialog.showModal();
    }
    const targetFocus = latestRef.current.initialFocusRef?.current;
    if (targetFocus && targetFocus.isConnected !== false) {
      targetFocus.focus();
    }
    return () => {
      closingInCleanupRef.current = true;
      if (reopenFrameRef.current !== null && typeof cancelAnimationFrame === "function") {
        cancelAnimationFrame(reopenFrameRef.current);
        reopenFrameRef.current = null;
      }
      if (dialog.open && typeof dialog.close === "function") {
        dialog.close();
      }
      if (latestRef.current.restoreFocus && previousFocus instanceof HTMLElement && previousFocus.isConnected) {
        previousFocus.focus();
      }
    };
  }, []);

  const classes = `ui-dialog ui-dialog--${size}${padded ? "" : " ui-dialog--flush"}${peeking ? " ui-dialog--peeking" : ""}${className ? ` ${className}` : ""}`;

  return createPortal(
    <dialog
      ref={setDialogNode}
      className={classes}
      aria-label={label}
      aria-labelledby={labelledBy}
      aria-describedby={describedBy}
      aria-busy={busy || undefined}
      onCancel={(event) => {
        if (event.target !== event.currentTarget) return;
        event.preventDefault();
        event.stopPropagation();
        if (latestRef.current.closeDisabled) return;
        (latestRef.current.onEscape ?? latestRef.current.onClose)();
      }}
      onClose={(event) => {
        if (event.target !== event.currentTarget) return;
        event.stopPropagation();
        if (closingInCleanupRef.current || dialogRef.current?.open) return;
        if (latestRef.current.closeDisabled) {
          const target = dialogRef.current;
          if (target?.isConnected && !target.open && typeof target.showModal === "function") {
            try {
              target.showModal();
            } catch {
              latestRef.current.onClose();
            }
          }
          return;
        }
        latestRef.current.onClose();
        // If the parent intentionally kept the dialog mounted (e.g. showing a discard prompt
        // after a non-cancelable CloseWatcher double-Escape), re-open on the next frame so
        // the mounted dialog is never stranded hidden by `dialog:not([open])`.
        if (reopenFrameRef.current !== null && typeof cancelAnimationFrame === "function") {
          cancelAnimationFrame(reopenFrameRef.current);
          reopenFrameRef.current = null;
        }
        if (typeof requestAnimationFrame === "function") {
          reopenFrameRef.current = requestAnimationFrame(() => {
            reopenFrameRef.current = null;
            const target = dialogRef.current;
            if (!closingInCleanupRef.current && target?.isConnected && !target.open && typeof target.showModal === "function") {
              try {
                target.showModal();
              } catch {
                // Ignore if detached before the frame ran.
              }
            }
          });
        }
      }}
      onWheel={(event) => event.stopPropagation()}
      onKeyDown={(event) => event.stopPropagation()}
      onPointerDown={(event) => {
        backdropDownRef.current = isBackdropEvent(event);
      }}
      onPointerCancel={() => {
        backdropDownRef.current = false;
      }}
      onClick={(event) => {
        const hitBackdrop = backdropDownRef.current && isBackdropEvent(event);
        backdropDownRef.current = false;
        if (hitBackdrop && closeOnBackdrop && !closeDisabled) {
          onClose();
        }
      }}
      onTouchStart={(event) => event.stopPropagation()}
      onTouchMove={(event) => event.stopPropagation()}
      onTouchEnd={(event) => event.stopPropagation()}
      onDragOver={onDragOver}
      onDrop={onDrop}
    >
      {children}
    </dialog>,
    document.body,
  );
}
