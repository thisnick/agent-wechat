import type { LocationCoordinateSystem, LocationSendRequest } from "@agent-wechat/shared";
import { shouldResetContactCardSendKey } from "./contact-card-helpers.ts";
import { t } from "./i18n.ts";

/** Maximum UTF-8 byte length accepted by WeChat's static location pin XML for name or address. */
export const MAX_LOCATION_TEXT_BYTES = 4096;

const DECIMAL_RE = /^[+-]?(?:\d+(?:\.\d*)?|\.\d+)$/;
const TEXT_ENCODER = new TextEncoder();

/** Draft inputs held in the Send Location form. */
export type LocationFormDraft = {
  name: string;
  address: string;
  latitude: string;
  longitude: string;
  coordinateSystem: LocationCoordinateSystem;
};

/** Validated pin payload ready to combine with `kind: "location"` and `threadId`. */
export type ValidatedLocationPin = Omit<LocationSendRequest, "kind" | "threadId">;

/** Whether a string contains control or XML non-characters rejected by the location pin encoder. */
export function hasDisallowedLocationChars(text: string): boolean {
  for (let i = 0; i < text.length; i += 1) {
    const code = text.charCodeAt(i);
    if (code <= 0x1f || (code >= 0x7f && code <= 0x9f) || code === 0xfffe || code === 0xffff) {
      return true;
    }
  }
  return false;
}

/** UTF-8 byte length of a string. */
export function utf8ByteLength(text: string): number {
  return TEXT_ENCODER.encode(text).byteLength;
}

/** Parse one decimal coordinate strictly within `[min, max]`, returning null when invalid. */
export function parseCoordinate(raw: string, min: number, max: number): number | null {
  const trimmed = raw.trim();
  if (!trimmed || !DECIMAL_RE.test(trimmed)) return null;
  const parsed = Number(trimmed);
  if (!Number.isFinite(parsed) || parsed < min || parsed > max) return null;
  // Normalize -0 to 0 so serialized coordinates and fingerprints stay canonical.
  return Object.is(parsed, -0) ? 0 : parsed;
}

/** Validate the Send Location form fields against the backend's location send constraints. */
export function validateLocationDraft(draft: LocationFormDraft): { ok: true; value: ValidatedLocationPin } | { ok: false; error: string } {
  const name = draft.name.trim();
  if (!name) {
    return { ok: false, error: t("sendLocation.errorNameRequired") };
  }
  if (hasDisallowedLocationChars(name) || utf8ByteLength(name) > MAX_LOCATION_TEXT_BYTES) {
    return { ok: false, error: t("sendLocation.errorTextInvalid") };
  }
  const address = draft.address.trim();
  if (address && (hasDisallowedLocationChars(address) || utf8ByteLength(address) > MAX_LOCATION_TEXT_BYTES)) {
    return { ok: false, error: t("sendLocation.errorTextInvalid") };
  }
  const latitude = parseCoordinate(draft.latitude, -90, 90);
  const longitude = parseCoordinate(draft.longitude, -180, 180);
  if (latitude === null || longitude === null) {
    return { ok: false, error: t("sendLocation.errorCoordsInvalid") };
  }
  return {
    ok: true,
    value: {
      name,
      ...(address ? { address } : {}),
      latitude,
      longitude,
      coordinateSystem: draft.coordinateSystem,
    },
  };
}

/** Whether retrying a failed location send should keep the current idempotency key and check status. */
export function isUncertainLocationSendError(error: unknown, hadSendId: boolean): boolean {
  if (error instanceof DOMException && error.name === "AbortError") return false;
  return !shouldResetContactCardSendKey(error, hadSendId);
}
