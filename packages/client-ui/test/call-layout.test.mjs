import test from "node:test";
import assert from "node:assert/strict";
import {
  DEFAULT_SPLIT_CHAT_WIDTH,
  MIN_SPLIT_CHAT_WIDTH,
  clampSplitChatWidth,
  computePipDimensions,
  computePortraitStageFrame,
  computeSelfViewSize,
  conferenceGridColumns,
  cornerPosition,
  pipGripPlacement,
  readSavedCorner,
  readSavedPipWidth,
  readSavedSplitWidth,
  remoteVideoAspect,
  saveCorner,
  savePipWidth,
  saveSplitWidth,
  snapToNearestCorner,
} from "../src/calls/call-layout.ts";

test("snapToNearestCorner maps quadrant centers to the four corners", () => {
  assert.equal(snapToNearestCorner(100, 80, 1000, 800), "tl");
  assert.equal(snapToNearestCorner(700, 80, 1000, 800), "tr");
  assert.equal(snapToNearestCorner(100, 600, 1000, 800), "bl");
  assert.equal(snapToNearestCorner(700, 600, 1000, 800), "br");
});

test("cornerPosition honors safe insets and clamps on compact viewports", () => {
  const insets = { top: 70, right: 18, bottom: 82, left: 88 };
  assert.deepEqual(cornerPosition("br", 180, 260, 1280, 800, insets), {
    left: 1082,
    top: 458,
  });
  assert.deepEqual(cornerPosition("tl", 180, 260, 1280, 800, insets), {
    left: 88,
    top: 70,
  });
  // Narrow viewport never places the item outside the left/top inset floor.
  assert.deepEqual(cornerPosition("br", 240, 200, 320, 300, { top: 60, right: 12, bottom: 60, left: 12 }), {
    left: 68,
    top: 60,
  });
});

test("remoteVideoAspect and computePipDimensions preserve portrait and landscape video bounds", () => {
  const fallback = remoteVideoAspect(null);
  assert.equal(fallback.isPortrait, false);
  assert.equal(fallback.cssAspectRatio, undefined);

  const portrait = remoteVideoAspect({ width: 540, height: 960 });
  assert.equal(portrait.isPortrait, true);
  assert.equal(portrait.cssAspectRatio, "563 / 1000");

  const portraitPip = computePipDimensions(null, { width: 540, height: 960 }, 1280, 800);
  assert.equal(portraitPip.isPortrait, true);
  assert.ok(portraitPip.height > portraitPip.width, "portrait PiP should stay taller than wide");

  const landscapePip = computePipDimensions(null, { width: 640, height: 360 }, 1280, 800);
  assert.equal(landscapePip.isPortrait, false);
  assert.ok(landscapePip.width > landscapePip.height, "landscape PiP should stay wider than tall");

  // Clamps extreme resize attempts safely within min/max bounds.
  const hugePortrait = computePipDimensions(999, { width: 540, height: 960 }, 1280, 800);
  assert.ok(hugePortrait.width <= 300);
  const tinyLandscape = computePipDimensions(40, { width: 640, height: 360 }, 1280, 800);
  assert.equal(tinyLandscape.width, 210);
});

test("pipGripPlacement places the resize handle on the inward corner opposite snapped edges", () => {
  assert.deepEqual(pipGripPlacement("br"), {
    horizontal: "left",
    vertical: "top",
    cursor: "nwse-resize",
    rotationDeg: 0,
  });
  assert.deepEqual(pipGripPlacement("bl"), {
    horizontal: "right",
    vertical: "top",
    cursor: "nesw-resize",
    rotationDeg: 90,
  });
  assert.deepEqual(pipGripPlacement("tl"), {
    horizontal: "right",
    vertical: "bottom",
    cursor: "nwse-resize",
    rotationDeg: 180,
  });
  assert.deepEqual(pipGripPlacement("tr"), {
    horizontal: "left",
    vertical: "bottom",
    cursor: "nesw-resize",
    rotationDeg: 270,
  });
});

test("clampSplitChatWidth keeps both the stage and split conversation comfortable", () => {
  assert.equal(clampSplitChatWidth(DEFAULT_SPLIT_CHAT_WIDTH, 1280), 380);
  assert.equal(clampSplitChatWidth(120, 1280), MIN_SPLIT_CHAT_WIDTH);
  assert.equal(clampSplitChatWidth(900, 1280), 520);
  // Narrower desktop window caps split pane to preserve stage minimum width.
  assert.equal(clampSplitChatWidth(500, 760), 420);
  assert.equal(clampSplitChatWidth(Number.NaN, 1280), 380);
});

test("conferenceGridColumns picks balanced column counts across widths", () => {
  assert.equal(conferenceGridColumns(1, 1200), 1);
  assert.equal(conferenceGridColumns(2, 1200), 2);
  assert.equal(conferenceGridColumns(2, 390), 1);
  assert.equal(conferenceGridColumns(4, 1200), 2);
  assert.equal(conferenceGridColumns(4, 390), 2);
  assert.equal(conferenceGridColumns(6, 1200), 3);
  assert.equal(conferenceGridColumns(6, 390), 2);
});

test("computeSelfViewSize keeps corner math aligned with Split Chat, narrow, and portrait cameras", () => {
  const desktopSplit = computeSelfViewSize(494, 700, { width: 1280, height: 720 });
  assert.equal(desktopSplit.isPortrait, false);
  assert.equal(desktopSplit.isCompact, false);
  assert.equal(desktopSplit.width, 112);
  assert.equal(desktopSplit.height, 63);
  const snapped = cornerPosition("br", desktopSplit.width, desktopSplit.height, 494, 700, {
    top: 62,
    right: 16,
    bottom: 82,
    left: 16,
  });
  assert.ok(snapped.left + desktopSplit.width <= 494 - 16);
  assert.ok(snapped.top + desktopSplit.height <= 700 - 82);

  const mobileSplitPortrait = computeSelfViewSize(390, 320, { width: 720, height: 1280 });
  assert.equal(mobileSplitPortrait.isPortrait, true);
  assert.equal(mobileSplitPortrait.isCompact, true);
  assert.ok(mobileSplitPortrait.height <= 84);
  assert.ok(mobileSplitPortrait.width < mobileSplitPortrait.height);
});

test("computePortraitStageFrame fits portrait remote video tightly without interior letterboxing", () => {
  // Wide desktop stage is height-bound
  const wide = computePortraitStageFrame(1280, 800, 9 / 16, 18);
  assert.equal(wide.height, 764);
  assert.equal(wide.width, Math.round(764 * (9 / 16)));

  // Narrow phone stage (390x844, ratio 0.46 < 9/16) is width-bound so card height shrinks to match
  const narrow = computePortraitStageFrame(390, 844, 9 / 16, 10);
  assert.equal(narrow.width, 370);
  assert.equal(narrow.height, Math.round(370 / (9 / 16)));
  assert.ok(narrow.height < 824);
});

test("storage helpers round-trip valid values and degrade cleanly on malformed or throwing storage", () => {
  const prev = globalThis.localStorage;
  const store = new Map();
  globalThis.localStorage = {
    getItem: (k) => (store.has(k) ? store.get(k) : null),
    setItem: (k, v) => {
      store.set(k, String(v));
    },
  };
  try {
    assert.equal(readSavedCorner("pip", "br"), "br");
    saveCorner("pip", "tl");
    assert.equal(readSavedCorner("pip", "br"), "tl");
    store.set("agentwechat-call-self-corner", "invalid");
    assert.equal(readSavedCorner("self", "tr"), "tr");

    assert.equal(readSavedPipWidth(true), null);
    savePipWidth(true, 186.4);
    assert.equal(readSavedPipWidth(true), 186);
    store.set("agentwechat-call-pip-width-landscape", "-10");
    assert.equal(readSavedPipWidth(false), null);

    assert.equal(readSavedSplitWidth(), DEFAULT_SPLIT_CHAT_WIDTH);
    saveSplitWidth(420.2);
    assert.equal(readSavedSplitWidth(), 420);
    store.set("agentwechat-call-split-width", "NaN");
    assert.equal(readSavedSplitWidth(), DEFAULT_SPLIT_CHAT_WIDTH);

    globalThis.localStorage = {
      getItem: () => {
        throw new Error("blocked");
      },
      setItem: () => {
        throw new Error("blocked");
      },
    };
    assert.doesNotThrow(() => saveCorner("pip", "br"));
    assert.doesNotThrow(() => savePipWidth(false, 260));
    assert.doesNotThrow(() => saveSplitWidth(400));
    assert.equal(readSavedCorner("pip", "bl"), "bl");
    assert.equal(readSavedPipWidth(false), null);
    assert.equal(readSavedSplitWidth(), DEFAULT_SPLIT_CHAT_WIDTH);
  } finally {
    if (prev === undefined) delete globalThis.localStorage;
    else globalThis.localStorage = prev;
  }
});
