import type { ContactRegion } from "@agent-wechat/shared";

/** Maximum contact label length in UTF-16 code units, matching the daemon and WeChat. */
export const MAX_CONTACT_LABEL_UTF16 = 36;

/** Punctuation characters WeChat forbids in contact label names. */
const FORBIDDEN_LABEL_CHARS = /[、，；,;\u0000-\u001f\u007f]/;

export type ContactLabelValidationError = "empty" | "too_long" | "invalid_character";

export type ContactLabelValidation = { ok: true; value: string } | { ok: false; code: ContactLabelValidationError };

/** Validate a contact label name before sending it to the daemon. */
export function validateContactLabelName(raw: string): ContactLabelValidation {
  const value = raw.trim();
  if (!value) return { ok: false, code: "empty" };
  if (value.length > MAX_CONTACT_LABEL_UTF16) return { ok: false, code: "too_long" };
  if (FORBIDDEN_LABEL_CHARS.test(value)) return { ok: false, code: "invalid_character" };
  return { ok: true, value };
}

/** Compare two label ID lists as unordered sets. */
export function sameLabelIds(a: readonly number[], b: readonly number[]): boolean {
  const left = new Set(a);
  const right = new Set(b);
  if (left.size !== right.size) return false;
  for (const id of left) if (!right.has(id)) return false;
  return true;
}

/** Format a contact's region parts into a compact location string, or `null` when empty. */
export function formatContactRegion(region: ContactRegion | null | undefined): string | null {
  if (!region) return null;
  const parts = [region.city, region.province, region.country].map((part) => part?.trim() ?? "").filter((part) => part.length > 0);
  return parts.length > 0 ? parts.join(", ") : null;
}

/** Format an RFC 3339 `addedAt` timestamp for profile display, or `null` when missing/invalid. */
export function formatContactAddedDate(addedAt: string | null | undefined, locale?: string | string[]): string | null {
  if (!addedAt) return null;
  const parsed = Date.parse(addedAt);
  if (!Number.isFinite(parsed)) return null;
  try {
    return new Intl.DateTimeFormat(locale || undefined, { dateStyle: "medium" }).format(new Date(parsed));
  } catch {
    return new Date(parsed).toISOString().slice(0, 10);
  }
}

/** Extract the created or reused label from a `create_label` operation result. */
export function parseCreatedLabelResult(result: unknown): { id: number; name: string; reused: boolean } | null {
  if (!result || typeof result !== "object") return null;
  const record = result as { label?: unknown; reused?: unknown };
  if (!record.label || typeof record.label !== "object") return null;
  const label = record.label as { id?: unknown; name?: unknown };
  if (typeof label.id !== "number" || typeof label.name !== "string") return null;
  return { id: label.id, name: label.name, reused: record.reused === true };
}
