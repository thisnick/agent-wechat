import { computePopoverPosition, type PopoverRect, type PopoverSize, type PopoverViewport } from "./info-popover-state.ts";

export type MessageMenuPositionOptions = {
  gap?: number;
  margin?: number;
  /** Bottom edge of the message scroll container above the composer; flips upward when crossing it if space above fits. */
  preferredBottom?: number;
};

export type ComputedMessageMenuPosition = {
  left: number;
  top: number;
  side: "top" | "bottom";
};

/**
 * Computes fixed viewport coordinates for a message overflow menu rendered in the top layer.
 * Opens below the trigger when it fits above the composer (or scroll container bottom), flips
 * upward when space above is sufficient, and otherwise picks the roomier viewport side and
 * clamps inside viewport margins so the menu stays fully visible above the composer even on
 * the last message or in a short window.
 */
export function computeMessageMenuPosition(
  anchor: PopoverRect,
  panel: PopoverSize,
  viewport: PopoverViewport,
  options: MessageMenuPositionOptions = {},
): ComputedMessageMenuPosition {
  const gap = options.gap ?? 5;
  const margin = options.margin ?? 8;

  const belowTop = anchor.top + anchor.height + gap;
  const aboveTop = anchor.top - panel.height - gap;
  const viewportBottomLimit = viewport.height - margin;
  const contentBottomLimit = options.preferredBottom !== undefined ? Math.min(viewportBottomLimit, options.preferredBottom) : viewportBottomLimit;

  const spaceBelowContent = contentBottomLimit - belowTop;
  const spaceBelowViewport = viewportBottomLimit - belowTop;
  const spaceAbove = anchor.top - gap - margin;

  if (panel.height <= spaceBelowContent) {
    return computePopoverPosition(anchor, panel, viewport, { side: "bottom", align: "end", gap, margin });
  }
  if (panel.height <= spaceAbove) {
    const rawLeft = anchor.left + anchor.width - panel.width;
    const maxLeft = Math.max(margin, viewport.width - margin - panel.width);
    const maxTop = Math.max(margin, viewport.height - margin - panel.height);
    return {
      left: Math.round(Math.min(Math.max(rawLeft, margin), maxLeft)),
      top: Math.round(Math.min(Math.max(aboveTop, margin), maxTop)),
      side: "top",
    };
  }
  if (panel.height <= spaceBelowViewport) {
    return computePopoverPosition(anchor, panel, viewport, { side: "bottom", align: "end", gap, margin });
  }
  return computePopoverPosition(anchor, panel, viewport, {
    side: spaceAbove > spaceBelowViewport ? "top" : "bottom",
    align: "end",
    gap,
    margin,
  });
}
