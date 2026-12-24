import type { GroupPin } from "./native.generated.js";
import { olderPath } from "./renamed-routes.ts";

export type NativeListOptions = { cursor?: string; limit?: number; query?: string; kind?: string };
/** Native v1 HTTP transport shared by every client method. This does not start a daemon. */
export type NativeClientOptions = {
  baseUrl: string;
  token: string;
  fetch?: typeof fetch;
  timeoutMs?: number;
  mediaTimeoutMs?: number;
  streamIdleTimeoutMs?: number;
};
/** A message of a batch recall that is too old, and the limit it is past, such as `within_2_minutes`. */
export type ExpiredRecall = { messageId: string; limit: string };
/** The late messages an error names, or `undefined` when it names none in the expected form. */
function expiredRecalls(value: unknown): ExpiredRecall[] | undefined {
  if (!Array.isArray(value) || !value.length || value.length > 100) return undefined;
  const items: ExpiredRecall[] = [];
  for (const item of value) {
    if (!item || typeof item !== "object") return undefined;
    const { messageId, limit } = item;
    if (typeof messageId !== "string" || !messageId || messageId.length > 4096 || typeof limit !== "string" || !/^[a-z0-9_]{1,80}$/.test(limit))
      return undefined;
    items.push({ messageId, limit });
  }
  return items;
}
export class NativeApiError extends Error {
  readonly status: number;
  readonly code: string;
  readonly retryable: boolean;
  readonly reason?: string;
  readonly upstreamStatus?: number;
  /** For `group_pin_limit_reached`: the pin that another one would replace. */
  readonly pin?: GroupPin;
  /** The messages that made a batch recall fail with `recall_window_expired`. */
  readonly expired?: ExpiredRecall[];
  constructor(status: number, code: string, retryable = false, reason?: string, upstreamStatus?: number, expired?: ExpiredRecall[], pin?: GroupPin) {
    const parts = [String(status), code];
    if (reason !== undefined) parts.push(reason);
    if (upstreamStatus !== undefined) parts.push(`upstream ${upstreamStatus}`);
    super(`Native API request failed (${parts.join(", ")})`);
    this.name = "NativeApiError";
    this.status = status;
    this.code = code;
    this.retryable = retryable;
    if (reason !== undefined) this.reason = reason;
    if (upstreamStatus !== undefined) this.upstreamStatus = upstreamStatus;
    if (pin !== undefined) this.pin = pin;
    if (expired !== undefined) this.expired = expired;
  }
}
export function validateNativeBaseUrl(input: string): URL {
  const url = new URL(input);
  const loopback = ["localhost", "127.0.0.1", "[::1]"].includes(url.hostname.toLowerCase());
  if (url.username || url.password || url.search || url.hash || !["http:", "https:"].includes(url.protocol) || (url.protocol === "http:" && !loopback))
    throw new Error("Native API requires verified HTTPS or a loopback HTTP endpoint, without embedded credentials");
  if (!url.pathname.endsWith("/")) url.pathname += "/";
  return url;
}
export const id = (value: string): string => {
  if (typeof value !== "string" || !value || value === "." || value === ".." || value.length > 4096 || /[\u0000-\u001f\u007f]/.test(value))
    throw new Error("Invalid native resource ID");
  return encodeURIComponent(value);
};
export const decimal = (value: string): string => {
  if (typeof value !== "string" || !/^\d+$/.test(value)) throw new Error("Native cursors must be decimal strings");
  return value;
};
export function listQuery(input?: string | NativeListOptions): string {
  const options = typeof input === "string" ? { cursor: input } : input;
  if (!options) return "";
  if (options.limit != null && (!Number.isInteger(options.limit) || options.limit < 1 || options.limit > 200)) throw new Error("Invalid native page limit");
  const query = new URLSearchParams();
  for (const [key, value] of Object.entries(options)) if (value != null) query.set(key, String(value));
  return query.size ? `?${query}` : "";
}
/** The HTTP transport: authentication, timeouts, bounded reads and the renamed-route fallback. */
export class NativeTransport {
  /** False once the hub has answered a renamed route as unknown; later requests use the older paths. */
  private renamedRoutesSupported = true;
  readonly baseUrl: URL;
  protected readonly token: string;
  private readonly fetchImpl: typeof fetch;
  protected readonly timeoutMs: number;
  protected readonly mediaTimeoutMs: number;
  protected readonly streamIdleTimeoutMs: number;
  constructor(options: NativeClientOptions) {
    this.baseUrl = validateNativeBaseUrl(options.baseUrl);
    const nodeEnvironment = (globalThis as typeof globalThis & { process?: { env?: Record<string, string | undefined> } }).process?.env;
    if (this.baseUrl.protocol === "https:" && nodeEnvironment?.NODE_TLS_REJECT_UNAUTHORIZED === "0")
      throw new Error("Native API refuses HTTPS with TLS verification disabled");
    if (typeof options.token !== "string" || !options.token || /[\r\n]/.test(options.token)) throw new Error("Native API bearer token is required");
    this.token = options.token;
    this.fetchImpl = options.fetch ?? globalThis.fetch.bind(globalThis);
    this.timeoutMs = options.timeoutMs ?? 30000;
    this.mediaTimeoutMs = options.mediaTimeoutMs ?? 60 * 60000;
    if (!Number.isInteger(this.mediaTimeoutMs) || this.mediaTimeoutMs < 1 || this.mediaTimeoutMs > 60 * 60000) throw new Error("Invalid native media timeout");
    this.streamIdleTimeoutMs = options.streamIdleTimeoutMs ?? 45000;
    if (!Number.isInteger(this.streamIdleTimeoutMs) || this.streamIdleTimeoutMs < 1 || this.streamIdleTimeoutMs > 300000)
      throw new Error("Invalid native stream idle timeout");
  }
  protected async response(path: string, init: RequestInit = {}, stream = false, timeoutMs = this.timeoutMs): Promise<Response> {
    const older = olderPath(path);
    const target = older && !this.renamedRoutesSupported ? older : path;
    const headers = new Headers(init.headers);
    headers.set("Authorization", `Bearer ${this.token}`);
    if (init.body != null && !(init.body instanceof FormData) && !headers.has("Content-Type")) headers.set("Content-Type", "application/json");
    const started = Date.now();
    const timeout = stream ? undefined : AbortSignal.timeout(timeoutMs);
    const signal = init.signal && timeout ? AbortSignal.any([init.signal, timeout]) : (init.signal ?? timeout);
    const response = await this.fetchImpl(new URL(target, this.baseUrl), { ...init, headers, redirect: "error", signal });
    if (!response.ok) {
      let code = "request_failed";
      let retryable = response.status >= 500;
      let reason: string | undefined;
      let upstreamStatus: number | undefined;
      let pin: GroupPin | undefined;
      let expired: ExpiredRecall[] | undefined;
      let json = false;
      try {
        const bytes = await this.readBounded(response, 64 * 1024);
        const body = JSON.parse(new TextDecoder().decode(bytes));
        json = true;
        if (typeof body.error?.code === "string" && /^[a-z0-9_]{1,80}$/.test(body.error.code)) code = body.error.code;
        if (typeof body.error?.retryable === "boolean") retryable = body.error.retryable;
        if (typeof body.error?.reason === "string" && /^[a-z0-9_]{1,80}$/.test(body.error.reason)) reason = body.error.reason;
        if (
          typeof body.error?.upstreamStatus === "number" &&
          Number.isInteger(body.error.upstreamStatus) &&
          body.error.upstreamStatus >= 100 &&
          body.error.upstreamStatus <= 599
        ) {
          upstreamStatus = body.error.upstreamStatus;
        }
        if (code === "group_pin_limit_reached" && Number.isInteger(body.error.pin?.id)) pin = body.error.pin;
        expired = expiredRecalls(body.error?.expired);
      } catch {
        /* Do not expose response content or token-bearing URLs. */
      }
      // A hub from before the rename has no route there and answers 404 with a body that is not JSON.
      // A missing job or operation comes with a JSON error instead.
      if (older && target !== older && response.status === 404 && !json) {
        this.renamedRoutesSupported = false;
        return this.response(older, init, stream, Math.max(1, timeoutMs - (Date.now() - started)));
      }
      throw new NativeApiError(response.status, code, retryable, reason, upstreamStatus, expired, pin);
    }
    return response;
  }
  protected async readBounded(response: Response, max = 16 * 1024 * 1024): Promise<Uint8Array> {
    const reader = response.body?.getReader();
    if (!reader) return new Uint8Array();
    const chunks: Uint8Array[] = [];
    let size = 0;
    try {
      while (true) {
        const { value, done } = await reader.read();
        if (done) break;
        size += value.byteLength;
        if (size > max) throw new Error("Native API response exceeds its bound");
        chunks.push(value);
      }
    } catch (error) {
      await reader.cancel().catch(() => {});
      throw error;
    } finally {
      reader.releaseLock();
    }
    const result = new Uint8Array(size);
    let offset = 0;
    for (const chunk of chunks) {
      result.set(chunk, offset);
      offset += chunk.byteLength;
    }
    return result;
  }
  async request<T>(path: string, init: RequestInit = {}, timeoutMs = this.timeoutMs): Promise<T> {
    // Paths are constructed by these methods, never supplied as caller URLs.
    if (!path.startsWith("v1/") || path.includes("://")) throw new Error("Invalid native API path");
    const response = await this.response(path, init, false, timeoutMs);
    if (response.status === 204) return undefined as T;
    return JSON.parse(new TextDecoder().decode(await this.readBounded(response))) as T;
  }
}
