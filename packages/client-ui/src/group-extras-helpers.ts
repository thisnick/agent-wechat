import { NativeApiError, type NativeOperation, type NativeWeChatClient } from "@agent-wechat/shared";
import { formatLocale, t } from "./i18n.ts";
import { pause, readableError } from "./session.ts";

/** Maximum UTF-8 byte length accepted by WeChat for a private group remark. */
export const MAX_GROUP_REMARK_BYTES = 256;

/** Maximum Unicode scalar character count accepted by WeChat for a group announcement. */
export const MAX_GROUP_ANNOUNCEMENT_CHARS = 2000;

/** WeChat group invite QR codes rotate automatically every 7 days. */
export const GROUP_QR_VALID_DAYS = 7;
export const GROUP_QR_VALID_MS = GROUP_QR_VALID_DAYS * 24 * 60 * 60 * 1000;

const CONTROL_CHARS_RE = /[\u0000-\u001f\u007f-\u009f]/;
const ANNOUNCEMENT_CONTROL_CHARS_RE = /[\u0000-\u0009\u000b-\u001f\u007f-\u009f]/;

export type GroupRemarkValidation = {
  normalized: string;
  bytes: number;
  valid: boolean;
  reason: "too_long" | "control_chars" | null;
};

export type GroupAnnouncementValidation = {
  normalized: string;
  chars: number;
  valid: boolean;
  reason: "empty" | "too_long" | "control_chars" | null;
};

/** Trim outer whitespace on a group remark; empty string clears the remark. */
export function normalizeGroupRemark(input: string): string {
  return input.trim();
}

/** Validate a private group remark against WeChat's 256-byte UTF-8 and control-char rules. */
export function validateGroupRemark(input: string): GroupRemarkValidation {
  const normalized = normalizeGroupRemark(input);
  const bytes = new TextEncoder().encode(normalized).length;
  if (CONTROL_CHARS_RE.test(normalized)) {
    return { normalized, bytes, valid: false, reason: "control_chars" };
  }
  if (bytes > MAX_GROUP_REMARK_BYTES) {
    return { normalized, bytes, valid: false, reason: "too_long" };
  }
  return { normalized, bytes, valid: true, reason: null };
}

/** Normalize CRLF and trim outer ASCII spaces and line breaks, matching the native publisher. */
export function normalizeGroupAnnouncement(input: string): string {
  return input.replace(/\r\n/g, "\n").replace(/^[ \n\r]+|[ \n\r]+$/g, "");
}

/** Count Unicode scalar characters (matching Rust `str::chars().count()`). */
export function announcementCharCount(input: string): number {
  return [...normalizeGroupAnnouncement(input)].length;
}

/** Validate a group announcement draft against WeChat's 2,000-character text-only rules. */
export function validateGroupAnnouncement(input: string): GroupAnnouncementValidation {
  const normalized = normalizeGroupAnnouncement(input);
  const chars = [...normalized].length;
  if (!normalized) {
    return { normalized, chars, valid: false, reason: "empty" };
  }
  if (ANNOUNCEMENT_CONTROL_CHARS_RE.test(normalized)) {
    return { normalized, chars, valid: false, reason: "control_chars" };
  }
  if (chars > MAX_GROUP_ANNOUNCEMENT_CHARS) {
    return { normalized, chars, valid: false, reason: "too_long" };
  }
  return { normalized, chars, valid: true, reason: null };
}

/** Compute the expected 7-day expiry timestamp in milliseconds from fetch time. */
export function groupQrExpiresAt(fetchedAtMs: number): number {
  return fetchedAtMs + GROUP_QR_VALID_MS;
}

/** Format the dynamic expiry date shown alongside a freshly fetched group QR code. */
export function formatGroupQrExpiry(fetchedAtMs: number, locale: string | string[] = formatLocale()): string {
  return new Date(groupQrExpiresAt(fetchedAtMs)).toLocaleDateString(locale, {
    month: "short",
    day: "numeric",
    year: "numeric",
  });
}

/** Map a group QR response content-type to its file extension. */
export function groupQrExtension(contentType: string): "png" | "jpg" | "gif" {
  if (contentType.startsWith("image/jpeg")) return "jpg";
  if (contentType.startsWith("image/gif")) return "gif";
  return "png";
}

/** Build a safe download filename for a saved group QR image. */
export function groupQrFilename(groupName: string, contentType: string): string {
  const cleaned = groupName
    .trim()
    .replace(/[/\\:*?"<>|\u0000-\u001f\u007f]+/g, " ")
    .replace(/\s+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 48);
  const stem = cleaned || "group";
  return `${stem}-qr.${groupQrExtension(contentType)}`;
}

/** Map daemon error codes from `GET /groups/{id}/qr-code` to clear user copy. */
export function readableGroupQrError(error: unknown): string {
  if (error instanceof NativeApiError) {
    if (error.code === "group_qr_code_unavailable") return t("groupSettings.qrUnavailable");
    if (error.code === "ordinary_group_required" || error.code === "group_contact_unavailable") {
      return t("groupSettings.qrMembershipRequired");
    }
  }
  return readableError(error);
}

/** Map a non-succeeded repeatable setting operation (`remark` or `save_to_contacts`) to a user message. */
export function groupSettingOutcomeError(operation: NativeOperation, setting: "remark" | "save_to_contacts"): string | null {
  if (operation.state === "succeeded") return null;
  const result = operation.result as Record<string, unknown> | undefined;
  const retryable = operation.state === "failed" && result?.retryable === true;
  if (setting === "remark") {
    return retryable ? t("groupSettings.remarkChangeUnconfirmed") : t("groupSettings.remarkChangeFailed");
  }
  return retryable ? t("groupSettings.saveToContactsUnconfirmed") : t("groupSettings.saveToContactsFailed");
}

const TERMINAL_OPERATION_STATES = new Set(["succeeded", "failed", "needs_review", "cancelled", "rejected", "expired"]);

/** Wait for a repeatable group setting operation (remark / save to contacts) to settle. */
export async function waitGroupSettingOperation(
  client: Pick<NativeWeChatClient, "operation">,
  account: string,
  initial: NativeOperation,
  signal: AbortSignal,
  options: { timeoutMs?: number; pollMs?: number } = {},
): Promise<NativeOperation> {
  const timeoutMs = options.timeoutMs ?? 60_000;
  const pollMs = options.pollMs ?? 400;
  let current = initial;
  const deadline = Date.now() + timeoutMs;
  while (!TERMINAL_OPERATION_STATES.has(current.state)) {
    if (signal.aborted) throw signal.reason ?? new Error("Aborted");
    if (Date.now() >= deadline) throw new Error(t("groupSettings.settingUpdateTimedOut"));
    await pause(pollMs, signal);
    if (signal.aborted) throw signal.reason ?? new Error("Aborted");
    current = await client.operation(account, current.id, signal);
  }
  return current;
}
