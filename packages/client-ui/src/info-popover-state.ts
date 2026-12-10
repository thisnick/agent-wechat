export type InfoPopoverSide = "top" | "bottom";
export type InfoPopoverAlign = "start" | "center" | "end";

export type InfoPopoverState = {
  hovered: boolean;
  focused: boolean;
  pinned: boolean;
};

export type InfoPopoverEvent = "mouseEnter" | "mouseLeave" | "focus" | "blur" | "toggleClick" | "dismiss";

export type PopoverRect = {
  top: number;
  left: number;
  width: number;
  height: number;
};

export type PopoverSize = {
  width: number;
  height: number;
};

export type PopoverViewport = {
  width: number;
  height: number;
};

export type PopoverPositionOptions = {
  side?: InfoPopoverSide;
  align?: InfoPopoverAlign;
  gap?: number;
  margin?: number;
};

export type ComputedPopoverPosition = {
  left: number;
  top: number;
  side: InfoPopoverSide;
};

export const INITIAL_INFO_POPOVER_STATE: InfoPopoverState = {
  hovered: false,
  focused: false,
  pinned: false,
};

/** Pure visibility state transition for `InfoPopover` across pointer, keyboard and dismiss events. */
export function reduceInfoPopoverState(state: InfoPopoverState, event: InfoPopoverEvent): InfoPopoverState {
  switch (event) {
    case "mouseEnter":
      return state.hovered ? state : { ...state, hovered: true };
    case "mouseLeave":
      return state.hovered ? { ...state, hovered: false } : state;
    case "focus":
      return state.focused ? state : { ...state, focused: true };
    case "blur":
      return state.focused || state.pinned ? { ...state, focused: false, pinned: false } : state;
    case "toggleClick":
      return state.pinned ? INITIAL_INFO_POPOVER_STATE : { ...state, pinned: true };
    case "dismiss":
      return state.hovered || state.focused || state.pinned ? INITIAL_INFO_POPOVER_STATE : state;
  }
}

export function isInfoPopoverOpen(state: InfoPopoverState): boolean {
  return state.pinned || state.hovered || state.focused;
}

/**
 * Computes fixed viewport coordinates for a portaled / top-layer popover.
 * Flips vertically between `bottom` and `top` when the preferred side lacks space,
 * then shifts and clamps along both axes so the panel stays within the viewport margin.
 */
export function computePopoverPosition(
  anchor: PopoverRect,
  panel: PopoverSize,
  viewport: PopoverViewport,
  options: PopoverPositionOptions = {},
): ComputedPopoverPosition {
  const preferredSide = options.side ?? "bottom";
  const align = options.align ?? "end";
  const gap = options.gap ?? 8;
  const margin = options.margin ?? 12;

  const anchorBottom = anchor.top + anchor.height;
  const anchorRight = anchor.left + anchor.width;
  const belowTop = anchorBottom + gap;
  const aboveTop = anchor.top - panel.height - gap;
  const spaceBelow = viewport.height - margin - belowTop;
  const spaceAbove = anchor.top - gap - margin;

  let side: InfoPopoverSide = preferredSide;
  let rawTop = preferredSide === "bottom" ? belowTop : aboveTop;

  if (preferredSide === "bottom") {
    if (panel.height > spaceBelow && (panel.height <= spaceAbove || spaceAbove > spaceBelow)) {
      side = "top";
      rawTop = aboveTop;
    }
  } else if (panel.height > spaceAbove && (panel.height <= spaceBelow || spaceBelow > spaceAbove)) {
    side = "bottom";
    rawTop = belowTop;
  }

  let rawLeft: number;
  if (align === "start") {
    rawLeft = anchor.left;
  } else if (align === "center") {
    rawLeft = anchor.left + anchor.width / 2 - panel.width / 2;
  } else {
    rawLeft = anchorRight - panel.width;
  }

  const maxLeft = Math.max(margin, viewport.width - margin - panel.width);
  const maxTop = Math.max(margin, viewport.height - margin - panel.height);
  const left = Math.round(Math.min(Math.max(rawLeft, margin), maxLeft));
  const top = Math.round(Math.min(Math.max(rawTop, margin), maxTop));

  return { left, top, side };
}
