export type InfoPopoverState = {
  hovered: boolean;
  focused: boolean;
  pinned: boolean;
};

export type InfoPopoverEvent = "mouseEnter" | "mouseLeave" | "focus" | "blur" | "toggleClick" | "dismiss";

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
