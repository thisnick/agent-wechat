import type { PointerEvent as ReactPointerEvent, RefObject } from "react";
import { t } from "../i18n.ts";
import { clampSplitChatWidth, saveSplitWidth } from "./call-layout.ts";

/** The handle between the call stage and the chat beside it: drag it, or use the arrow keys, to resize the chat. */
export function CallSplitResizer({
  effectiveCallSplitWidth,
  setCallSplitWidth,
  resizingCallSplit,
  setResizingCallSplit,
  callSplitDragRef,
}: {
  effectiveCallSplitWidth: number;
  setCallSplitWidth: (width: number) => void;
  resizingCallSplit: boolean;
  setResizingCallSplit: (resizing: boolean) => void;
  callSplitDragRef: RefObject<{ id: number; startX: number; startWidth: number; latestWidth: number } | null>;
}) {
  const onSplitResizerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    event.currentTarget.setPointerCapture(event.pointerId);
    setResizingCallSplit(true);
    callSplitDragRef.current = {
      id: event.pointerId,
      startX: event.clientX,
      startWidth: effectiveCallSplitWidth,
      latestWidth: effectiveCallSplitWidth,
    };
  };
  const onSplitResizerMove = (event: ReactPointerEvent<HTMLDivElement>) => {
    const drag = callSplitDragRef.current;
    if (!drag || drag.id !== event.pointerId) return;
    const next = clampSplitChatWidth(drag.startWidth + (drag.startX - event.clientX), window.innerWidth);
    drag.latestWidth = next;
    setCallSplitWidth(next);
  };
  const endSplitResize = (event: ReactPointerEvent<HTMLDivElement>) => {
    const drag = callSplitDragRef.current;
    if (!drag || drag.id !== event.pointerId) return;
    callSplitDragRef.current = null;
    setResizingCallSplit(false);
    if (event.type === "pointerup") {
      saveSplitWidth(drag.latestWidth);
    }
  };
  return (
    <div
      className={`call-split-resizer ${resizingCallSplit ? "is-dragging" : ""}`}
      role="separator"
      aria-orientation="vertical"
      aria-label={t("calls.resizeChatPane")}
      tabIndex={0}
      onPointerDown={onSplitResizerDown}
      onPointerMove={onSplitResizerMove}
      onPointerUp={endSplitResize}
      onPointerCancel={endSplitResize}
      onLostPointerCapture={() => {
        callSplitDragRef.current = null;
        setResizingCallSplit(false);
      }}
      onKeyDown={(event) => {
        if (event.key === "ArrowLeft") {
          event.preventDefault();
          const next = clampSplitChatWidth(effectiveCallSplitWidth + 24, window.innerWidth);
          setCallSplitWidth(next);
          saveSplitWidth(next);
        } else if (event.key === "ArrowRight") {
          event.preventDefault();
          const next = clampSplitChatWidth(effectiveCallSplitWidth - 24, window.innerWidth);
          setCallSplitWidth(next);
          saveSplitWidth(next);
        }
      }}
    />
  );
}
