/** Pure layout & geometry helpers for the full-app call stage, split chat, and resizable pop-out card. */

export type CallCorner = "tl" | "tr" | "bl" | "br";

export type VideoDimensions = {
  width: number;
  height: number;
};

export type RectInsets = {
  top: number;
  right: number;
  bottom: number;
  left: number;
};

export type PipDimensions = {
  width: number;
  height: number;
  minWidth: number;
  maxWidth: number;
  isPortrait: boolean;
};

export type SelfViewDimensions = {
  width: number;
  height: number;
  isPortrait: boolean;
  isCompact: boolean;
};

export type PipGripPlacement = {
  horizontal: "left" | "right";
  vertical: "top" | "bottom";
  cursor: "nwse-resize" | "nesw-resize";
  rotationDeg: 0 | 90 | 180 | 270;
};

const MIN_ASPECT = 9 / 16;
const MAX_ASPECT = 16 / 9;
const FALLBACK_LANDSCAPE_ASPECT = 16 / 10;

export const DEFAULT_SPLIT_CHAT_WIDTH = 380;
export const MIN_SPLIT_CHAT_WIDTH = 300;
export const MAX_SPLIT_CHAT_WIDTH = 520;
export const MIN_STAGE_WITH_SPLIT_WIDTH = 340;

const SPLIT_WIDTH_STORAGE_KEY = "agentwechat-call-split-width";
const PIP_CORNER_STORAGE_KEY = "agentwechat-call-pip-corner";
const PIP_WIDTH_PORTRAIT_KEY = "agentwechat-call-pip-width-portrait";
const PIP_WIDTH_LANDSCAPE_KEY = "agentwechat-call-pip-width-landscape";
const SELF_CORNER_STORAGE_KEY = "agentwechat-call-self-corner";

/** Snap a floating item's center point to the nearest of the four bounding corners. */
export function snapToNearestCorner(
  centerX: number,
  centerY: number,
  boundsWidth: number,
  boundsHeight: number,
): CallCorner {
  const vertical = centerY >= boundsHeight / 2 ? "b" : "t";
  const horizontal = centerX >= boundsWidth / 2 ? "r" : "l";
  return `${vertical}${horizontal}` as CallCorner;
}

/** Resolve top/left pixel coordinates for a corner-snapped box within safe insets. */
export function cornerPosition(
  corner: CallCorner,
  itemWidth: number,
  itemHeight: number,
  boundsWidth: number,
  boundsHeight: number,
  insets: RectInsets,
): { left: number; top: number } {
  const maxLeft = Math.max(insets.left, boundsWidth - itemWidth - insets.right);
  const maxTop = Math.max(insets.top, boundsHeight - itemHeight - insets.bottom);
  const left = corner.endsWith("r") ? maxLeft : Math.min(insets.left, maxLeft);
  const top = corner.startsWith("b") ? maxTop : Math.min(insets.top, maxTop);
  return { left: Math.round(left), top: Math.round(top) };
}

/** Determine clamped aspect ratio and portrait orientation from decoded video dimensions. */
export function remoteVideoAspect(dims: VideoDimensions | null): {
  isPortrait: boolean;
  ratio: number;
  cssAspectRatio?: string;
} {
  if (
    !dims ||
    !Number.isFinite(dims.width) ||
    !Number.isFinite(dims.height) ||
    dims.width <= 0 ||
    dims.height <= 0
  ) {
    return { isPortrait: false, ratio: FALLBACK_LANDSCAPE_ASPECT };
  }
  const raw = dims.width / dims.height;
  const ratio = Math.max(MIN_ASPECT, Math.min(MAX_ASPECT, raw));
  return {
    isPortrait: dims.height > dims.width,
    ratio,
    cssAspectRatio: `${Math.round(ratio * 1000)} / 1000`,
  };
}

/** Default popped-out card width for the current viewport and remote video orientation. */
export function defaultPipWidth(isPortrait: boolean, viewportWidth: number): number {
  if (viewportWidth <= 720) {
    return isPortrait
      ? Math.max(136, Math.min(156, Math.round(viewportWidth * 0.38)))
      : Math.max(168, Math.min(204, Math.round(viewportWidth * 0.5)));
  }
  return isPortrait ? 186 : 272;
}

/** Compute bounded popped-out card dimensions preserving video orientation and viewport clearance. */
export function computePipDimensions(
  preferredWidth: number | null,
  dims: VideoDimensions | null,
  viewportWidth: number,
  viewportHeight: number,
): PipDimensions {
  const { isPortrait, ratio } = remoteVideoAspect(dims);
  const narrow = viewportWidth <= 720;
  const minWidth = isPortrait ? (narrow ? 132 : 148) : narrow ? 160 : 210;
  const maxByViewportWidth = Math.max(minWidth, Math.floor(viewportWidth * (isPortrait ? 0.44 : 0.5)));
  const maxByHeight = Math.max(
    minWidth,
    Math.floor(Math.max(140, viewportHeight - (narrow ? 140 : 168)) * ratio),
  );
  const absMax = isPortrait ? 300 : 440;
  const maxWidth = Math.max(minWidth, Math.min(absMax, maxByViewportWidth, maxByHeight));
  const target =
    preferredWidth !== null && Number.isFinite(preferredWidth)
      ? preferredWidth
      : defaultPipWidth(isPortrait, viewportWidth);
  const width = Math.round(Math.max(minWidth, Math.min(maxWidth, target)));
  const height = Math.max(100, Math.round(width / ratio));
  return { width, height, minWidth, maxWidth, isPortrait };
}

/** Compute exact pixel dimensions for the corner self-view so CSS rendering and corner math agree. */
export function computeSelfViewSize(
  stageWidth: number,
  stageHeight: number,
  dims: VideoDimensions | null,
): SelfViewDimensions {
  const hasDims = Boolean(
    dims && Number.isFinite(dims.width) && Number.isFinite(dims.height) && dims.width > 0 && dims.height > 0,
  );
  const rawRatio = hasDims ? dims!.width / dims!.height : 4 / 3;
  const ratio = Math.max(MIN_ASPECT, Math.min(MAX_ASPECT, rawRatio));
  const isPortrait = ratio < 1;
  const isCompact = stageHeight <= 360;
  const isNarrow = stageWidth <= 520;
  const maxH = Math.max(48, stageHeight - (isCompact ? 132 : 156));
  const maxW = Math.max(56, Math.floor(stageWidth * (isCompact ? 0.32 : 0.36)));

  let width: number;
  let height: number;
  if (isPortrait) {
    height = Math.min(isCompact ? 84 : isNarrow ? 132 : 168, maxH);
    width = Math.round(height * ratio);
    if (width > maxW) {
      width = maxW;
      height = Math.round(width / ratio);
    }
  } else {
    width = Math.min(isCompact ? 84 : isNarrow ? 112 : 164, maxW);
    height = Math.round(width / ratio);
    if (height > maxH) {
      height = maxH;
      width = Math.round(height * ratio);
    }
  }
  return {
    width: Math.max(48, Math.round(width)),
    height: Math.max(44, Math.round(height)),
    isPortrait,
    isCompact,
  };
}

/** Compute exact contained (width, height) for a portrait remote video card inside the stage. */
export function computePortraitStageFrame(
  stageWidth: number,
  stageHeight: number,
  ratio: number,
  padding: number,
): VideoDimensions {
  const safeRatio = Math.max(MIN_ASPECT, Math.min(1, Number.isFinite(ratio) ? ratio : 9 / 16));
  const availW = Math.max(120, stageWidth - padding * 2);
  const availH = Math.max(120, stageHeight - padding * 2);
  if (availW / availH >= safeRatio) {
    const height = Math.round(availH);
    return { width: Math.round(height * safeRatio), height };
  }
  const width = Math.round(availW);
  return { width, height: Math.round(width / safeRatio) };
}

/** Place the pop-out resize handle on the inward-facing corner opposite the snapped screen edges. */
export function pipGripPlacement(corner: CallCorner): PipGripPlacement {
  const isRight = corner.endsWith("r");
  const isBottom = corner.startsWith("b");
  const horizontal = isRight ? "left" : "right";
  const vertical = isBottom ? "top" : "bottom";
  const cursor = isRight === isBottom ? "nwse-resize" : "nesw-resize";
  const rotationDeg =
    isRight && isBottom ? 0 : !isRight && isBottom ? 90 : !isRight && !isBottom ? 180 : 270;
  return { horizontal, vertical, cursor, rotationDeg };
}

/** Clamp Split Chat pane width so both the live video stage and conversation stay comfortable. */
export function clampSplitChatWidth(width: number, viewportWidth: number): number {
  const maxAllowed = Math.max(
    MIN_SPLIT_CHAT_WIDTH,
    Math.min(MAX_SPLIT_CHAT_WIDTH, Math.floor(viewportWidth - MIN_STAGE_WITH_SPLIT_WIDTH)),
  );
  if (!Number.isFinite(width)) return Math.min(DEFAULT_SPLIT_CHAT_WIDTH, maxAllowed);
  return Math.round(Math.max(MIN_SPLIT_CHAT_WIDTH, Math.min(maxAllowed, width)));
}

/** Compute balanced row/column geometry for 1..9 conference tiles given the stage box. */
export function conferenceGridColumns(count: number, stageWidth: number): number {
  const safeCount = Math.max(1, Math.min(9, count));
  if (safeCount === 1) return 1;
  if (stageWidth < 460) {
    return safeCount === 2 ? 1 : 2;
  }
  if (safeCount <= 4) return 2;
  return 3;
}

function isCallCorner(value: string | null): value is CallCorner {
  return value === "tl" || value === "tr" || value === "bl" || value === "br";
}

export function readSavedCorner(kind: "pip" | "self", fallback: CallCorner = "br"): CallCorner {
  try {
    const raw = globalThis.localStorage?.getItem(
      kind === "pip" ? PIP_CORNER_STORAGE_KEY : SELF_CORNER_STORAGE_KEY,
    );
    return isCallCorner(raw) ? raw : fallback;
  } catch {
    return fallback;
  }
}

export function saveCorner(kind: "pip" | "self", corner: CallCorner): void {
  try {
    globalThis.localStorage?.setItem(
      kind === "pip" ? PIP_CORNER_STORAGE_KEY : SELF_CORNER_STORAGE_KEY,
      corner,
    );
  } catch {}
}

export function readSavedPipWidth(isPortrait: boolean): number | null {
  try {
    const raw = globalThis.localStorage?.getItem(
      isPortrait ? PIP_WIDTH_PORTRAIT_KEY : PIP_WIDTH_LANDSCAPE_KEY,
    );
    if (!raw) return null;
    const parsed = Number(raw);
    return Number.isFinite(parsed) && parsed > 0 ? parsed : null;
  } catch {
    return null;
  }
}

export function savePipWidth(isPortrait: boolean, width: number): void {
  try {
    globalThis.localStorage?.setItem(
      isPortrait ? PIP_WIDTH_PORTRAIT_KEY : PIP_WIDTH_LANDSCAPE_KEY,
      String(Math.round(width)),
    );
  } catch {}
}

export function readSavedSplitWidth(): number {
  try {
    const raw = globalThis.localStorage?.getItem(SPLIT_WIDTH_STORAGE_KEY);
    if (!raw) return DEFAULT_SPLIT_CHAT_WIDTH;
    const parsed = Number(raw);
    return Number.isFinite(parsed) && parsed > 0 ? parsed : DEFAULT_SPLIT_CHAT_WIDTH;
  } catch {
    return DEFAULT_SPLIT_CHAT_WIDTH;
  }
}

export function saveSplitWidth(width: number): void {
  try {
    globalThis.localStorage?.setItem(SPLIT_WIDTH_STORAGE_KEY, String(Math.round(width)));
  } catch {}
}
