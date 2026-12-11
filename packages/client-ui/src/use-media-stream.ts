import { NATIVE_MAX_SOURCE_BYTES, NativeApiError, type MomentMediaVariant, type NativeWeChatClient } from "@agent-wechat/shared";
import { useCallback, useEffect, useRef, useState } from "react";
import { desktop, tryDesktopMediaStreamUrl } from "./desktop.ts";
import { readableError } from "./session.ts";

export type MediaTicketInput =
  | { kind: "asset"; assetId: string; representation?: "original" | "preview" }
  | { kind: "moment"; postId: string; index: number; variant?: MomentMediaVariant }
  | { kind: "favorite_channels"; favoriteId: number; variant?: MomentMediaVariant };

export type MediaTicketResponse = {
  ticket: string;
  url: string;
  expiresAt: string;
};

/**
 * Structural client interface so UI builds cleanly both before and after
 * `createMediaTicket` is exported by `@agent-wechat/shared`, while still
 * hitting `POST /v1/accounts/{a}/media-tickets` through `NativeTransport.request`
 * when available on the daemon.
 */
export type MediaTicketCapableClient = {
  createMediaTicket?: (accountId: string, input: MediaTicketInput, signal?: AbortSignal) => Promise<MediaTicketResponse>;
  request?: <T>(path: string, init?: RequestInit, timeoutMs?: number) => Promise<T>;
  baseUrl?: URL;
  mediaContent?: NativeWeChatClient["mediaContent"];
  momentMediaContent?: NativeWeChatClient["momentMediaContent"];
  favoriteChannelsMediaContent?: (
    accountId: string,
    favoriteId: number,
    variant?: MomentMediaVariant,
    signal?: AbortSignal,
  ) => Promise<{ bytes: Uint8Array; contentType: string | null }>;
};

export type MediaStreamConnection = {
  desktopId?: string;
  desktopMediaStreamBaseUrl?: string;
  endpoint?: string;
  mediaStreamUrl?: (relativePath: string) => string;
  session: {
    client: MediaTicketCapableClient;
  };
};

const DOMAIN_NOT_FOUND_CODES = new Set([
  "account_not_found",
  "favorite_item_not_found",
  "favorite_not_found",
  "media_asset_not_found",
  "message_not_found",
  "moment_media_unavailable",
  "moment_not_found",
]);

/** Build the hub-relative `/v1/accounts/{account}/.../content` path for an asset, Moment, or Favorites Channels media item. */
export function mediaContentPath(accountId: string, target: MediaTicketInput): string {
  const account = encodeURIComponent(accountId);
  if (target.kind === "asset") {
    const base = `/v1/accounts/${account}/media/${encodeURIComponent(target.assetId)}/content`;
    return target.representation ? `${base}?representation=${encodeURIComponent(target.representation)}` : base;
  }
  if (target.kind === "favorite_channels") {
    if (!Number.isInteger(target.favoriteId) || target.favoriteId <= 0) {
      throw new Error("Invalid Favorites Channels ID");
    }
    const base = `/v1/accounts/${account}/favorites/${target.favoriteId}/channels/content`;
    return target.variant ? `${base}?variant=${encodeURIComponent(target.variant)}` : base;
  }
  if (!Number.isInteger(target.index) || target.index < 0) {
    throw new Error("Invalid Moments media index");
  }
  const base = `/v1/accounts/${account}/moments/${encodeURIComponent(target.postId)}/media/${target.index}/content`;
  return target.variant ? `${base}?variant=${encodeURIComponent(target.variant)}` : base;
}

/** Append or replace a query parameter on a relative path or absolute URL. */
export function appendQueryParam(urlOrPath: string, key: string, value: string): string {
  if (urlOrPath.startsWith("/")) {
    const parsed = new URL(urlOrPath, "http://placeholder.invalid");
    parsed.searchParams.set(key, value);
    return `${parsed.pathname}${parsed.search}`;
  }
  const parsed = new URL(urlOrPath);
  parsed.searchParams.set(key, value);
  return parsed.toString();
}

/**
 * Resolve a hub-relative media URL (for example `/v1/accounts/{a}/.../content?ticket=...`)
 * into a browser-addressable URL, preserving multi-hub preview proxy prefixes when active.
 */
export function resolveBrowserMediaUrl(connection: MediaStreamConnection, relativePath: string): string {
  const normalized = relativePath.startsWith("v1/") ? `/${relativePath}` : relativePath;
  if (!normalized.startsWith("/v1/") || normalized.startsWith("//") || normalized.includes("://")) {
    throw new Error("Invalid media stream URL");
  }
  if (connection.mediaStreamUrl) {
    return connection.mediaStreamUrl(normalized);
  }
  const base = connection.session.client.baseUrl ?? (connection.endpoint ? new URL(connection.endpoint) : undefined);
  if (!base) {
    return normalized;
  }
  const baseHref = base.toString();
  return new URL(normalized.slice(1), baseHref.endsWith("/") ? baseHref : `${baseHref}/`).toString();
}

/**
 * True only when the daemon itself does not implement `POST /media-tickets` (404/405 route miss),
 * NOT when a real resource lookup returns a domain 404 code like `moment_not_found`.
 */
export function isTicketEndpointUnsupported(error: unknown): boolean {
  if (!(error instanceof NativeApiError)) return false;
  if (error.status === 405) return true;
  return error.status === 404 && !DOMAIN_NOT_FOUND_CODES.has(error.code);
}

/** Mint a short-lived media ticket through the SDK method when present, else `POST /v1/accounts/{a}/media-tickets`. */
export async function requestMediaTicket(
  client: MediaTicketCapableClient,
  accountId: string,
  input: MediaTicketInput,
  signal?: AbortSignal,
): Promise<MediaTicketResponse> {
  if (typeof client.createMediaTicket === "function") {
    return client.createMediaTicket(accountId, input, signal);
  }
  if (typeof client.request === "function") {
    return client.request<MediaTicketResponse>(`v1/accounts/${encodeURIComponent(accountId)}/media-tickets`, {
      method: "POST",
      body: JSON.stringify(input),
      signal,
    });
  }
  throw new NativeApiError(404, "not_found");
}

export function targetCacheKey(target: MediaTicketInput | null): string {
  if (!target) return "";
  if (target.kind === "asset") {
    return `asset:${target.assetId}:${target.representation ?? ""}`;
  }
  if (target.kind === "favorite_channels") {
    return `favorite_channels:${target.favoriteId}:${target.variant ?? ""}`;
  }
  return `moment:${target.postId}:${target.index}:${target.variant ?? ""}`;
}

export const DEFAULT_TICKET_RENEW_LEAD_MS = 120_000;
const MIN_TICKET_RENEW_DELAY_MS = 1_000;
const MAX_TIMEOUT_MS = 2_147_483_647;

/**
 * Compute how long to wait before proactively renewing a short-lived media ticket.
 * Returns `null` when `expiresAt` is absent, unparseable, already past `nowMs`, or within
 * `leadMs` of `nowMs` (preventing tight proactive renewal loops under client clock skew;
 * reactive `onError` auto-recovery still handles genuine 401 expirations).
 */
export function computeTicketRenewalDelayMs(expiresAt: string | null | undefined, nowMs = Date.now(), leadMs = DEFAULT_TICKET_RENEW_LEAD_MS): number | null {
  if (!expiresAt) return null;
  const expiryMs = Date.parse(expiresAt);
  if (!Number.isFinite(expiryMs) || expiryMs <= nowMs) return null;
  const delay = expiryMs - nowMs - Math.max(0, leadMs);
  if (delay < MIN_TICKET_RENEW_DELAY_MS) return null;
  return Math.min(MAX_TIMEOUT_MS, delay);
}

export type ResolvedMediaStream = {
  url: string;
  expiresAt?: string;
  isTicketed?: boolean;
  revoke?: () => void;
};

export type ResolveMediaStreamOptions = {
  signal?: AbortSignal;
  isDesktop?: boolean;
  createObjectURL?: (blob: Blob) => string;
  revokeObjectURL?: (url: string) => void;
};

/**
 * Resolve a Range-streamable `<video>` URL:
 * - Tauri desktop: authenticated loopback HTTP proxy (`http://127.0.0.1:<port>/<token><path>?connectionId=...`)
 * - Browser / Tailscale / Simulator: mints a media ticket and resolves through `connection.mediaStreamUrl`
 * - Legacy daemon fallback (404/405 only): bounded blob fetch (`NATIVE_MAX_SOURCE_BYTES`).
 */
export async function resolveMediaStreamUrl(
  connection: MediaStreamConnection,
  accountId: string,
  target: MediaTicketInput,
  options: ResolveMediaStreamOptions = {},
): Promise<ResolvedMediaStream> {
  const useDesktop = options.isDesktop ?? desktop;
  if (useDesktop && connection.desktopId && connection.desktopMediaStreamBaseUrl) {
    const desktopUrl = tryDesktopMediaStreamUrl(connection.desktopId, mediaContentPath(accountId, target), connection.desktopMediaStreamBaseUrl);
    if (desktopUrl) {
      return { url: desktopUrl };
    }
  }

  const client = connection.session.client;
  try {
    const ticket = await requestMediaTicket(client, accountId, target, options.signal);
    return {
      url: resolveBrowserMediaUrl(connection, ticket.url),
      expiresAt: ticket.expiresAt,
      isTicketed: true,
    };
  } catch (error) {
    if (!isTicketEndpointUnsupported(error)) {
      throw error;
    }
    const createUrl = options.createObjectURL ?? ((blob: Blob) => URL.createObjectURL(blob));
    const revokeUrl = options.revokeObjectURL ?? ((url: string) => URL.revokeObjectURL(url));
    const content =
      target.kind === "asset"
        ? await client.mediaContent?.(accountId, target.assetId, {
            representation: target.representation,
            maxBytes: NATIVE_MAX_SOURCE_BYTES,
            signal: options.signal,
          })
        : target.kind === "favorite_channels"
          ? await client.favoriteChannelsMediaContent?.(accountId, target.favoriteId, target.variant, options.signal)
          : await client.momentMediaContent?.(accountId, target.postId, target.index, {
              variant: target.variant,
              maxBytes: NATIVE_MAX_SOURCE_BYTES,
              signal: options.signal,
            });
    if (!content) {
      throw error;
    }
    const copy = new Uint8Array(content.bytes.byteLength);
    copy.set(content.bytes);
    const blob = new Blob([copy.buffer], { type: content.contentType || "video/mp4" });
    const objectUrl = createUrl(blob);
    return {
      url: objectUrl,
      revoke: () => revokeUrl(objectUrl),
    };
  }
}

export type UseMediaStreamUrlOptions = {
  enabled?: boolean;
  retryNonce?: number;
  isDesktop?: boolean;
  formatError?: (error: unknown) => string;
  isRetryable?: (error: unknown) => boolean;
  createObjectURL?: (blob: Blob) => string;
  revokeObjectURL?: (url: string) => void;
};

export type UseMediaStreamUrlResult = {
  url: string;
  expiresAt: string | null;
  isTicketed: boolean;
  loading: boolean;
  error: string;
  rawError: unknown;
  retryable: boolean;
  attempt: number;
  retry: () => void;
};

/**
 * React hook resolving a Range-streamable `<video>` URL for Chat, Favorites, and Moments.
 * Desktop resolves synchronously via its loopback streaming HTTP proxy; web mints a short-lived
 * media ticket and falls back to bounded blob fetch only when talking to a hub without `/media-tickets`.
 */
export function useMediaStreamUrl(
  connection: MediaStreamConnection,
  accountId: string,
  target: MediaTicketInput | null,
  options: UseMediaStreamUrlOptions = {},
): UseMediaStreamUrlResult {
  const enabled = options.enabled !== false && Boolean(target) && Boolean(accountId);
  const externalRetry = options.retryNonce ?? 0;
  const useDesktop = options.isDesktop ?? desktop;
  const rawTargetKey = targetCacheKey(target);
  const targetKey = rawTargetKey && accountId ? `${accountId}:${rawTargetKey}` : "";

  const [internalRetry, setInternalRetry] = useState(0);
  const attempt = externalRetry + internalRetry;
  const loadKey = targetKey ? `${targetKey}#${attempt}` : "";

  const targetRef = useRef(target);
  targetRef.current = target;
  const formatErrorRef = useRef(options.formatError ?? readableError);
  formatErrorRef.current = options.formatError ?? readableError;
  const isRetryableRef = useRef(options.isRetryable ?? ((error: unknown) => !(error instanceof NativeApiError) || error.retryable || error.status >= 500));
  isRetryableRef.current = options.isRetryable ?? ((error: unknown) => !(error instanceof NativeApiError) || error.retryable || error.status >= 500);
  const createUrlRef = useRef(options.createObjectURL);
  createUrlRef.current = options.createObjectURL;
  const revokeUrlRef = useRef(options.revokeObjectURL);
  revokeUrlRef.current = options.revokeObjectURL;

  const syncDesktopUrl =
    enabled && target && useDesktop && connection.desktopId && connection.desktopMediaStreamBaseUrl
      ? (tryDesktopMediaStreamUrl(connection.desktopId, mediaContentPath(accountId, target), connection.desktopMediaStreamBaseUrl) ?? "")
      : "";

  const [state, setState] = useState<{
    key: string;
    url: string;
    expiresAt: string | null;
    isTicketed: boolean;
    loading: boolean;
    error: string;
    rawError: unknown;
    retryable: boolean;
  }>(() => ({
    key: targetKey,
    url: syncDesktopUrl,
    expiresAt: null,
    isTicketed: false,
    loading: enabled && !syncDesktopUrl,
    error: "",
    rawError: null,
    retryable: true,
  }));

  useEffect(() => {
    const activeTarget = loadKey ? targetRef.current : null;
    if (!enabled || !activeTarget) {
      setState({ key: "", url: "", expiresAt: null, isTicketed: false, loading: false, error: "", rawError: null, retryable: true });
      return;
    }

    if (useDesktop && connection.desktopId && connection.desktopMediaStreamBaseUrl) {
      const nextUrl = tryDesktopMediaStreamUrl(connection.desktopId, mediaContentPath(accountId, activeTarget), connection.desktopMediaStreamBaseUrl);
      if (nextUrl) {
        setState({ key: targetKey, url: nextUrl, expiresAt: null, isTicketed: false, loading: false, error: "", rawError: null, retryable: true });
        return;
      }
    }

    let active = true;
    let revoke: (() => void) | undefined;
    const controller = new AbortController();
    setState({ key: targetKey, url: "", expiresAt: null, isTicketed: false, loading: true, error: "", rawError: null, retryable: true });

    void resolveMediaStreamUrl(connection, accountId, activeTarget, {
      signal: controller.signal,
      isDesktop: useDesktop,
      createObjectURL: createUrlRef.current,
      revokeObjectURL: revokeUrlRef.current,
    })
      .then((resolved) => {
        if (!active) {
          resolved.revoke?.();
          return;
        }
        revoke = resolved.revoke;
        setState({
          key: targetKey,
          url: resolved.url,
          expiresAt: resolved.expiresAt ?? null,
          isTicketed: Boolean(resolved.isTicketed),
          loading: false,
          error: "",
          rawError: null,
          retryable: true,
        });
      })
      .catch((error: unknown) => {
        if (!active) return;
        if (controller.signal.aborted || (error instanceof DOMException && error.name === "AbortError")) return;
        setState({
          key: targetKey,
          url: "",
          expiresAt: null,
          isTicketed: false,
          loading: false,
          error: formatErrorRef.current(error),
          rawError: error,
          retryable: isRetryableRef.current(error),
        });
      });

    return () => {
      active = false;
      controller.abort();
      revoke?.();
    };
  }, [connection, accountId, targetKey, loadKey, enabled, useDesktop]);

  const retry = useCallback(() => {
    setInternalRetry((current) => current + 1);
  }, []);

  if (!enabled) {
    return { url: "", expiresAt: null, isTicketed: false, loading: false, error: "", rawError: null, retryable: true, attempt, retry };
  }
  if (syncDesktopUrl) {
    return { url: syncDesktopUrl, expiresAt: null, isTicketed: false, loading: false, error: "", rawError: null, retryable: true, attempt, retry };
  }
  if (state.key !== targetKey) {
    return { url: "", expiresAt: null, isTicketed: false, loading: true, error: "", rawError: null, retryable: true, attempt, retry };
  }
  return {
    url: state.url,
    expiresAt: state.expiresAt,
    isTicketed: state.isTicketed,
    loading: state.loading,
    error: state.error,
    rawError: state.rawError,
    retryable: state.retryable,
    attempt,
    retry,
  };
}
