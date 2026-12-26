import type { MiniProgramRelease, NativeMessage } from "@agent-wechat/shared";
import { desktop, saveDesktopFile } from "./desktop.ts";
import { fileSize } from "./file-size.ts";

const APP_ID_RE = /^wx[0-9a-f]{16}$/;
const DEFAULT_REVOKE_DELAY_MS = 30_000;

/** Result of inspecting a single-message response (`#1515`) for a public Mini Program AppID. */
export type MiniProgramAppIdResolution = { status: "found"; appId: string } | { status: "missing_app_id" } | { status: "hub_update_required" };

/** Whether `value` is a valid public Mini Program AppID (`wx` + 16 lowercase hex digits). */
export function isValidMiniProgramAppId(value: string | null | undefined): value is string {
  return typeof value === "string" && APP_ID_RE.test(value);
}

/**
 * Resolve a validated public Mini Program AppID from a single-message read (`#1515`).
 * Distinguishes an older hub (no `miniProgram` object returned at all) from a current hub
 * that parsed the card and found no public AppID.
 */
export function resolveMiniProgramAppId(message: Pick<NativeMessage, "miniProgram">): MiniProgramAppIdResolution {
  if (message.miniProgram === undefined) return { status: "hub_update_required" };
  return isValidMiniProgramAppId(message.miniProgram.appId) ? { status: "found", appId: message.miniProgram.appId } : { status: "missing_app_id" };
}

/** Suggested download filename for a Mini Program whole package archive. */
export function miniProgramFilename(appId: string, version: number): string {
  return `${appId}-${version}.wxapkg`;
}

/** Human-readable release version string combining numeric version and optional developer label. */
export function formatMiniProgramVersion(release: Pick<MiniProgramRelease, "version" | "label">): string {
  const label = release.label?.trim();
  return label ? `${release.version} (${label})` : String(release.version);
}

/** Human-readable package archive summary combining filename and optional byte size. */
export function formatMiniProgramArchive(release: Pick<MiniProgramRelease, "sizeBytes">): string {
  return release.sizeBytes != null ? `whole.wxapkg (${fileSize(release.sizeBytes)})` : "whole.wxapkg";
}

/**
 * Save raw `.wxapkg` bytes through the native desktop Save dialog when running in Tauri,
 * or trigger a browser download on the web. Returns `false` if the user cancels the desktop Save dialog.
 */
export async function saveMiniProgramPackage(
  bytes: Uint8Array,
  filename: string,
  deps: {
    useDesktop?: boolean;
    saveDesktopFileFn?: (blob: Blob, name: string) => Promise<boolean>;
    createObjectURL?: (blob: Blob) => string;
    revokeObjectURL?: (url: string) => void;
    revokeDelayMs?: number;
    doc?: Document;
  } = {},
): Promise<boolean> {
  const copy = new Uint8Array(bytes.byteLength);
  copy.set(bytes);
  const blob = new Blob([copy], { type: "application/octet-stream" });

  const useDesktop = deps.useDesktop ?? desktop;
  if (useDesktop) {
    const saveFn = deps.saveDesktopFileFn ?? saveDesktopFile;
    return await saveFn(blob, filename);
  }

  const createObjectURL = deps.createObjectURL ?? ((b: Blob) => URL.createObjectURL(b));
  const revokeObjectURL = deps.revokeObjectURL ?? ((u: string) => URL.revokeObjectURL(u));
  const revokeDelayMs = deps.revokeDelayMs ?? DEFAULT_REVOKE_DELAY_MS;
  const doc = deps.doc ?? document;
  const url = createObjectURL(blob);
  try {
    const link = doc.createElement("a");
    link.href = url;
    link.download = filename;
    link.rel = "noopener";
    doc.body.appendChild(link);
    link.click();
    link.remove();
  } finally {
    setTimeout(() => revokeObjectURL(url), revokeDelayMs);
  }
  return true;
}
