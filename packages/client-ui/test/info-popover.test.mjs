import test from "node:test";
import assert from "node:assert/strict";
import { INITIAL_INFO_POPOVER_STATE, isInfoPopoverOpen, reduceInfoPopoverState } from "../src/info-popover-state.ts";

test("InfoPopover opens on hover and closes when pointer leaves unless pinned", () => {
  let state = INITIAL_INFO_POPOVER_STATE;
  assert.equal(isInfoPopoverOpen(state), false);

  state = reduceInfoPopoverState(state, "mouseEnter");
  assert.equal(isInfoPopoverOpen(state), true);

  state = reduceInfoPopoverState(state, "mouseLeave");
  assert.equal(isInfoPopoverOpen(state), false);

  state = reduceInfoPopoverState(state, "mouseEnter");
  state = reduceInfoPopoverState(state, "toggleClick");
  state = reduceInfoPopoverState(state, "mouseLeave");
  assert.equal(isInfoPopoverOpen(state), true, "click-pinned popover stays open after pointer leaves");
});

test("InfoPopover opens on focus, toggles on repeated clicks, and closes on blur or dismiss", () => {
  let state = INITIAL_INFO_POPOVER_STATE;

  state = reduceInfoPopoverState(state, "focus");
  assert.equal(isInfoPopoverOpen(state), true);

  state = reduceInfoPopoverState(state, "blur");
  assert.equal(isInfoPopoverOpen(state), false);

  // Hover + focus + click pins; clicking again closes immediately even while hovered/focused.
  state = reduceInfoPopoverState(state, "mouseEnter");
  state = reduceInfoPopoverState(state, "focus");
  state = reduceInfoPopoverState(state, "toggleClick");
  assert.equal(isInfoPopoverOpen(state), true);

  state = reduceInfoPopoverState(state, "toggleClick");
  assert.equal(isInfoPopoverOpen(state), false);

  // Escape / outside click dismisses regardless of active hover/focus/pin flags.
  state = reduceInfoPopoverState(state, "mouseEnter");
  state = reduceInfoPopoverState(state, "focus");
  state = reduceInfoPopoverState(state, "toggleClick");
  state = reduceInfoPopoverState(state, "dismiss");
  assert.equal(isInfoPopoverOpen(state), false);
});
