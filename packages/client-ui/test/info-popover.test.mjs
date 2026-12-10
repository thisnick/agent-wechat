import test from "node:test";
import assert from "node:assert/strict";
import { computePopoverPosition, INITIAL_INFO_POPOVER_STATE, isInfoPopoverOpen, reduceInfoPopoverState } from "../src/info-popover-state.ts";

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

test("computePopoverPosition keeps a right-edge side-panel trigger inside landscape-phone bounds and flips vertically", () => {
  // Landscape phone (844x390): 260px side panel on the right edge (x = 584..844),
  // "Minimize group ⓘ" near the lower-right of the panel.
  const pos = computePopoverPosition(
    { top: 286, left: 724, width: 36, height: 36 },
    { width: 268, height: 96 },
    { width: 844, height: 390 },
    { side: "bottom", align: "end", gap: 8, margin: 12 },
  );

  assert.equal(pos.side, "top", "flips above trigger when below overflows landscape phone height");
  assert.equal(pos.top, 182);
  assert.equal(pos.left, 492, "aligns end to trigger even when it extends past the 260px side panel left border");
  assert.ok(pos.left >= 12 && pos.left + 268 <= 844 - 12);
  assert.ok(pos.top >= 12 && pos.top + 96 <= 390 - 12);
});

test("computePopoverPosition shifts horizontally to stay inside narrow and compact viewports on both edges", () => {
  // Trigger near left edge with align="end" would go negative without clamping.
  const leftEdge = computePopoverPosition(
    { top: 120, left: 20, width: 36, height: 36 },
    { width: 268, height: 90 },
    { width: 320, height: 700 },
    { side: "bottom", align: "end", gap: 8, margin: 12 },
  );
  assert.equal(leftEdge.side, "bottom");
  assert.equal(leftEdge.left, 12);
  assert.ok(leftEdge.left + 268 <= 320 - 12);

  // Trigger near right edge with align="start" would overflow right without shifting.
  const rightEdge = computePopoverPosition(
    { top: 120, left: 276, width: 36, height: 36 },
    { width: 268, height: 90 },
    { width: 320, height: 700 },
    { side: "bottom", align: "start", gap: 8, margin: 12 },
  );
  assert.equal(rightEdge.side, "bottom");
  assert.equal(rightEdge.left, 40);
  assert.equal(rightEdge.left + 268, 320 - 12);
});

test("computePopoverPosition flips from top to bottom near the top viewport edge and supports center alignment", () => {
  const pos = computePopoverPosition(
    { top: 24, left: 180, width: 28, height: 28 },
    { width: 240, height: 100 },
    { width: 390, height: 844 },
    { side: "top", align: "center", gap: 8, margin: 12 },
  );
  assert.equal(pos.side, "bottom", "flips below trigger when top edge lacks space");
  assert.equal(pos.top, 60);
  assert.equal(pos.left, 74);
  assert.ok(pos.left >= 12 && pos.left + 240 <= 390 - 12);
});

test("computePopoverPosition clamps safely when neither side fully fits a very short viewport", () => {
  const pos = computePopoverPosition(
    { top: 100, left: 100, width: 28, height: 28 },
    { width: 260, height: 180 },
    { width: 390, height: 220 },
    { side: "bottom", align: "start", gap: 8, margin: 12 },
  );
  assert.ok(pos.top >= 12);
  assert.ok(pos.top + 180 <= 220 - 12);
});
