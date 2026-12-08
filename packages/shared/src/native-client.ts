import { NativeCallsClient } from "./native-calls.ts";
import type { NativeCallWebSocketFactory, NativeCallsClientOptions } from "./native-calls.ts";
export * from "./native-calls.ts";

/** Native v1 HTTP transport. This does not start a daemon or use the legacy API. */
import type {
  NativeContactSearch,
  NativeContactRequestPage,
  NativeContactRequest,
  NativeContactRequestSend,
  NativeContactRequestAccept,
  NativeContactUpdate,
  NativeTransferPage,
  TransferDirection,
  TransferActionResult,
  TextMentions,
} from "./native.generated.js";
export type NativeTextSendOptions = { quote?: QuoteSendReference; mentions?: TextMentions };
export type NativeTextMentionOptions = NativeTextSendOptions & { mentions: TextMentions };
import type {
  AccountSettings,
  ContactCardSendRequest,
  PatSendRequest,
  LoginRequest,
  MediaAsset,
  NativeMediaAssets,
  MediaJob,
  MediaSendRequest,
  MediaTransferRequest,
  MessageDownload,
  MessageDownloadPreview,
  MessageDownloadRequest,
  MessageForwardRequest,
  NativeAccountRemoval,
  NativeContact,
  NativeEvent,
  NativeGroup,
  NativeGroupMember,
  NativeIdentity,
  NativeMediaJobRetryRequest,
  NativeMessage,
  NativeOperation,
  NativePage,
  NativeSendIntent,
  NativeStatus,
  NativeThread,
  NativeTombstone,
  NativeUploadRelease,
  OfficialProfileRequest,
  OfficialProfileSelection,
  OwnedMediaSource,
  QrRefresh,
  QuoteSendReference,
  ShareSendRequest,
} from "./native.generated.js";
export type * from "./native.generated.js";
export { NATIVE_MAX_SOURCE_BYTES, NATIVE_MAX_ORDINARY_SOURCE_BYTES, NATIVE_MAX_VIDEO_SOURCE_BYTES } from "./native.generated.ts";
import { NATIVE_MAX_SOURCE_BYTES } from "./native.generated.ts";
import { olderPath } from "./renamed-routes.ts";
import type { NativeGroupCreateRequest, NativeGroupMemberLookup } from "./native.generated.js";
/** Contact lists default to confirmed saved friends; all includes other cached people. */
export type NativeContactListOptions = NativeListOptions & { relation?: "friend" | "non_contact" | "unknown" | "all" };
export type NativeListOptions = { cursor?: string; limit?: number; query?: string; kind?: string };
export function isNativeTombstone(value: unknown): value is NativeTombstone {
  const item = value as Partial<NativeTombstone> | null;
  return item?.deleted === true && typeof item.id === "string" && typeof item.version === "string";
}
/** Validate a derived official notice without interpreting it as identity metadata. */
export function validateNativeRecallMetadata(value: unknown): void {
  if (!value || typeof value !== "object" || Array.isArray(value)) throw new Error("Invalid native recall metadata");
  const recall = value as { replacementText?: unknown };
  if (
    recall.replacementText != null &&
    (typeof recall.replacementText !== "string" ||
      !recall.replacementText ||
      recall.replacementText.length > 16384 ||
      new TextEncoder().encode(recall.replacementText).length > 16384 ||
      /[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f\ufffe\uffff]/.test(recall.replacementText))
  )
    throw new Error("Invalid native recall metadata");
}
function validateMessageRecall(message: NativeMessage): void {
  if (message.recall != null) validateNativeRecallMetadata(message.recall);
}
function listQuery(input?: string | NativeListOptions): string {
  const options = typeof input === "string" ? { cursor: input } : input;
  if (!options) return "";
  if (options.limit != null && (!Number.isInteger(options.limit) || options.limit < 1 || options.limit > 200)) throw new Error("Invalid native page limit");
  const query = new URLSearchParams();
  for (const [key, value] of Object.entries(options)) if (value != null) query.set(key, String(value));
  return query.size ? `?${query}` : "";
}
export type NativeLoginOptions = Partial<Omit<LoginRequest, "qrRefresh">> & { qrRefresh?: Partial<QrRefresh> };
export type NativeClientOptions = {
  baseUrl: string;
  token: string;
  fetch?: typeof fetch;
  timeoutMs?: number;
  mediaTimeoutMs?: number;
  streamIdleTimeoutMs?: number;
};
export type NativeMediaContentOptions = { maxBytes?: number; range?: string; representation?: "original" | "preview"; signal?: AbortSignal };
export type NativeMediaContentMetadata = { contentType: string; etag: string | null; contentRange: string | null; sourceSha256: string | null; status: number };
export type NativeMediaContentStream = NativeMediaContentMetadata & { stream: AsyncIterable<Uint8Array>; cancel: () => Promise<void> };
/** Metadata and once-consumable byte stream for a ready message download bundle. */
export type NativeDownloadContentStream = {
  stream: AsyncIterable<Uint8Array>;
  cancel: () => Promise<void>;
  contentType: string;
  contentDisposition: string | null;
  contentLength: number | null;
  status: number;
};
export class NativeApiError extends Error {
  readonly status: number;
  readonly code: string;
  readonly retryable: boolean;
  constructor(status: number, code: string, retryable = false) {
    super(`Native API request failed (${status}, ${code})`);
    this.name = "NativeApiError";
    this.status = status;
    this.code = code;
    this.retryable = retryable;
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
const id = (value: string): string => {
  if (typeof value !== "string" || !value || value === "." || value === ".." || value.length > 4096 || /[\u0000-\u001f\u007f]/.test(value))
    throw new Error("Invalid native resource ID");
  return encodeURIComponent(value);
};
const decimal = (value: string): string => {
  if (typeof value !== "string" || !/^\d+$/.test(value)) throw new Error("Native cursors must be decimal strings");
  return value;
};
export class NativeWeChatClient {
  private mediaBatchSupported = true;
  /** False once the hub has answered a renamed route as unknown; later requests use the older paths. */
  private renamedRoutesSupported = true;
  readonly baseUrl: URL;
  private readonly token: string;
  private readonly fetchImpl: typeof fetch;
  private readonly timeoutMs: number;
  private readonly mediaTimeoutMs: number;
  private readonly streamIdleTimeoutMs: number;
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
  private async response(path: string, init: RequestInit = {}, stream = false, timeoutMs = this.timeoutMs): Promise<Response> {
    const older = olderPath(path);
    const target = older && !this.renamedRoutesSupported ? older : path;
    const headers = new Headers(init.headers);
    headers.set("Authorization", `Bearer ${this.token}`);
    if (init.body != null && !(init.body instanceof FormData)) headers.set("Content-Type", "application/json");
    const started = Date.now();
    const timeout = stream ? undefined : AbortSignal.timeout(timeoutMs);
    const signal = init.signal && timeout ? AbortSignal.any([init.signal, timeout]) : (init.signal ?? timeout);
    const response = await this.fetchImpl(new URL(target, this.baseUrl), { ...init, headers, redirect: "error", signal });
    if (!response.ok) {
      let code = "request_failed";
      let retryable = response.status >= 500;
      let json = false;
      try {
        const bytes = await this.readBounded(response, 64 * 1024);
        const body = JSON.parse(new TextDecoder().decode(bytes));
        json = true;
        if (typeof body.error?.code === "string" && /^[a-z0-9_]{1,80}$/.test(body.error.code)) code = body.error.code;
        if (typeof body.error?.retryable === "boolean") retryable = body.error.retryable;
      } catch {
        /* Do not expose response content or token-bearing URLs. */
      }
      // A hub from before the rename has no route there and answers 404 with a body that is not JSON.
      // A missing job or operation comes with a JSON error instead.
      if (older && target !== older && response.status === 404 && !json) {
        this.renamedRoutesSupported = false;
        return this.response(older, init, stream, Math.max(1, timeoutMs - (Date.now() - started)));
      }
      throw new NativeApiError(response.status, code, retryable);
    }
    return response;
  }
  private async readBounded(response: Response, max = 16 * 1024 * 1024): Promise<Uint8Array> {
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
  async request<T>(path: string, init: RequestInit = {}): Promise<T> {
    // Paths are constructed by these methods, never supplied as caller URLs.
    if (!path.startsWith("v1/") || path.includes("://")) throw new Error("Invalid native API path");
    const response = await this.response(path, init);
    if (response.status === 204) return undefined as T;
    return JSON.parse(new TextDecoder().decode(await this.readBounded(response))) as T;
  }
  calls(
    accountId: string,
    webSocketFactory: NativeCallWebSocketFactory,
    options: Pick<NativeCallsClientOptions, "handshakeTimeoutMs" | "commandTimeoutMs" | "maxEvents" | "maxBufferedBytes" | "ticketProvider"> = {},
  ): NativeCallsClient {
    return new NativeCallsClient({ baseUrl: this.baseUrl.toString(), token: this.token, accountId, webSocketFactory, ...options });
  }
  /** Read the current call snapshot and calling capabilities for an account. */
  callSnapshot(accountId: string, signal?: AbortSignal): Promise<import("./native.generated.js").CallSnapshot> {
    return this.request(`v1/accounts/${id(accountId)}/calls/current`, { signal });
  }
  /** Issue a short-lived single-use browser WebSocket ticket for a calls socket. */
  issueCallTicket(
    accountId: string,
    request: import("./native.generated.js").CallTicketRequest,
    signal?: AbortSignal,
  ): Promise<import("./native.generated.js").CallTicketResponse> {
    return this.request(`v1/accounts/${id(accountId)}/calls/tickets`, { method: "POST", body: JSON.stringify(request), signal });
  }
  status(): Promise<NativeStatus> {
    return this.request("v1/status");
  }
  accounts(): Promise<{ items: Record<string, unknown>[] }> {
    return this.request("v1/accounts");
  }
  account(accountId: string): Promise<Record<string, unknown>> {
    return this.request(`v1/accounts/${id(accountId)}`);
  }
  createAccount(input: string | { id?: string; alias?: string }): Promise<Record<string, unknown>> {
    const body = typeof input === "string" ? { id: input } : input;
    if (!body.id && !body.alias) throw new Error("Account ID or alias is required");
    return this.request("v1/accounts", { method: "POST", body: JSON.stringify(body) });
  }
  removeAccount(accountId: string, confirmAccountId: string): Promise<NativeAccountRemoval> {
    if (accountId !== confirmAccountId) throw new Error("Account confirmation does not match");
    return this.request(`v1/accounts/${id(accountId)}`, { method: "DELETE", body: JSON.stringify({ confirmAccountId }) });
  }
  updateAccount(accountId: string, options: { alias?: string; autoConnect?: boolean }): Promise<Record<string, unknown>> {
    return this.request(`v1/accounts/${id(accountId)}`, { method: "PATCH", body: JSON.stringify(options) });
  }
  accountSettings(accountId: string, signal?: AbortSignal): Promise<AccountSettings> {
    return this.request(`v1/accounts/${id(accountId)}/settings`, { signal });
  }
  updateAccountSettings(accountId: string, settings: AccountSettings, signal?: AbortSignal): Promise<AccountSettings> {
    if (!Number.isSafeInteger(settings.autoDownloadMaxBytes) || settings.autoDownloadMaxBytes < 0 || settings.autoDownloadMaxBytes > NATIVE_MAX_SOURCE_BYTES)
      throw new Error("Invalid automatic download limit");
    return this.request(`v1/accounts/${id(accountId)}/settings`, { method: "PATCH", body: JSON.stringify(settings), signal });
  }
  capabilities(accountId: string): Promise<Record<string, unknown>> {
    return this.request(`v1/accounts/${id(accountId)}/capabilities`);
  }
  connect(accountId: string): Promise<NativeOperation> {
    return this.request(`v1/accounts/${id(accountId)}/connect`, { method: "POST", body: "{}" });
  }
  sync(accountId: string): Promise<NativeOperation> {
    return this.request(`v1/accounts/${id(accountId)}/sync`, { method: "POST", body: "{}" });
  }
  /** Attach stopped official files on the daemon host; requires global admin. */
  prepareOfficialProfile(options: Partial<OfficialProfileRequest> = {}): Promise<OfficialProfileSelection> {
    return this.request("v1/profiles/official", { method: "POST", body: JSON.stringify(options) });
  }
  login(accountId: string, options: NativeLoginOptions = {}, key?: string): Promise<NativeOperation> {
    if (key != null && (!key || key.length > 200 || /[\r\n]/.test(key))) throw new Error("Invalid login idempotency key");
    return this.request(`v1/accounts/${id(accountId)}/auth/login`, {
      method: "POST",
      headers: key ? { "Idempotency-Key": key } : undefined,
      body: JSON.stringify(options),
    });
  }
  operation(accountId: string, operationId: string, signal?: AbortSignal): Promise<NativeOperation> {
    return this.request(`v1/accounts/${id(accountId)}/account-operations/${id(operationId)}`, { signal });
  }
  /** Submit once with a stable key; inspect the returned operation after uncertainty. */
  async recallMessage(accountId: string, messageId: string, serverId: string, idempotencyKey: string, signal?: AbortSignal): Promise<NativeOperation> {
    if (typeof serverId !== "string" || !/^[1-9]\d{0,19}$/.test(serverId) || BigInt(serverId) > 18446744073709551615n)
      throw new Error("Invalid exact recall server ID");
    if (typeof idempotencyKey !== "string" || !idempotencyKey || idempotencyKey.length > 200 || /[\r\n]/.test(idempotencyKey))
      throw new Error("Invalid recall idempotency key");
    const operation = await this.request<NativeOperation>(`v1/accounts/${id(accountId)}/messages/${id(messageId)}/recall`, {
      method: "POST",
      headers: { "Idempotency-Key": idempotencyKey },
      body: JSON.stringify({ serverId }),
      signal,
    });
    if (
      !operation ||
      operation.accountId !== accountId ||
      operation.kind !== "message_recall" ||
      typeof operation.id !== "string" ||
      !operation.id ||
      typeof operation.state !== "string"
    )
      throw new Error("Native recall operation identity is invalid");
    return operation;
  }
  /** Transfers still waiting for their receiver, newest first, read from the saved profile. */
  pendingTransfers(accountId: string, direction?: TransferDirection, signal?: AbortSignal): Promise<NativeTransferPage> {
    const query = direction ? `?${new URLSearchParams({ direction })}` : "";
    return this.request(`v1/accounts/${id(accountId)}/transfers${query}`, { signal });
  }
  /**
   * Accept or send back the transfer in a received message. The daemon checks the transfer is still pending,
   * sends the action once and checks again; the result says how it ended. Calling it again is safe: it checks first.
   */
  async actOnTransfer(accountId: string, messageId: string, action: "accept" | "refuse", signal?: AbortSignal): Promise<TransferActionResult> {
    if (action !== "accept" && action !== "refuse") throw new Error("Invalid transfer action");
    return this.request<TransferActionResult>(`v1/accounts/${id(accountId)}/messages/${id(messageId)}/transfer/${action}`, {
      method: "POST",
      signal,
    });
  }
  cancelOperation(accountId: string, operationId: string): Promise<NativeOperation> {
    return this.request(`v1/accounts/${id(accountId)}/account-operations/${id(operationId)}`, { method: "DELETE" });
  }
  async qr(accountId: string, operationId: string, generation?: number): Promise<Uint8Array> {
    if (generation != null && (!Number.isSafeInteger(generation) || generation < 1)) throw new Error("Invalid QR generation");
    const response = await this.response(
      `v1/accounts/${id(accountId)}/account-operations/${id(operationId)}/qr${generation == null ? "" : `?generation=${generation}`}`,
    );
    if (!response.headers.get("content-type")?.startsWith("image/png")) throw new Error("Native login QR response is not PNG");
    return this.readBounded(response, 1024 * 1024);
  }
  disconnect(accountId: string): Promise<unknown> {
    return this.request(`v1/accounts/${id(accountId)}/auth/disconnect`, { method: "POST", body: "{}" });
  }
  logoutLocal(accountId: string): Promise<unknown> {
    return this.request(`v1/accounts/${id(accountId)}/auth/logout-local`, { method: "POST", body: "{}" });
  }
  logout(accountId: string, idempotencyKey: string): Promise<NativeOperation> {
    if (!idempotencyKey || /[\r\n]/.test(idempotencyKey)) throw new Error("An idempotency key is required");
    return this.request(`v1/accounts/${id(accountId)}/logout`, { method: "POST", headers: { "Idempotency-Key": idempotencyKey }, body: "{}" });
  }
  forgetCredentials(accountId: string, idempotencyKey: string, confirm: true): Promise<NativeOperation> {
    if (confirm !== true || !idempotencyKey || /[\r\n]/.test(idempotencyKey)) throw new Error("Explicit confirmation and an idempotency key are required");
    return this.request(`v1/accounts/${id(accountId)}/forget-credentials`, {
      method: "POST",
      headers: { "Idempotency-Key": idempotencyKey },
      body: JSON.stringify({ confirm: true }),
    });
  }
  threads(accountId: string, options?: string | NativeListOptions): Promise<NativePage<NativeThread>> {
    return this.request(`v1/accounts/${id(accountId)}/threads${listQuery(options)}`);
  }
  contacts(accountId: string, options?: string | NativeContactListOptions, signal?: AbortSignal): Promise<NativePage<NativeContact>> {
    return this.request(`v1/accounts/${id(accountId)}/contacts${listQuery(options)}`, { signal });
  }
  groups(accountId: string, options?: string | NativeListOptions, signal?: AbortSignal): Promise<NativePage<NativeGroup>> {
    return this.request(`v1/accounts/${id(accountId)}/groups${listQuery(options)}`, { signal });
  }
  thread(accountId: string, threadId: string, signal?: AbortSignal): Promise<NativeThread> {
    return this.request(`v1/accounts/${id(accountId)}/threads/${id(threadId)}`, { signal });
  }
  contact(accountId: string, username: string, signal?: AbortSignal): Promise<NativeContact> {
    return this.request(`v1/accounts/${id(accountId)}/contacts/${id(username)}`, { signal });
  }
  group(accountId: string, roomId: string, signal?: AbortSignal): Promise<NativeGroup> {
    return this.request(`v1/accounts/${id(accountId)}/groups/${id(roomId)}`, { signal });
  }
  groupMembers(accountId: string, roomId: string, options?: string | NativeListOptions, signal?: AbortSignal): Promise<NativePage<NativeGroupMember>> {
    return this.request(`v1/accounts/${id(accountId)}/groups/${id(roomId)}/members${listQuery(options)}`, { signal });
  }
  groupMember(accountId: string, roomId: string, username: string, signal?: AbortSignal): Promise<NativeGroupMemberLookup> {
    return this.request(`v1/accounts/${id(accountId)}/groups/${id(roomId)}/members/${id(username)}`, { signal });
  }
  /** Look up one or two exact known usernames without saving them or proving friendship. */
  lookupContacts(
    accountId: string,
    ids: string[],
    signal?: AbortSignal,
  ): Promise<{ items: Array<{ id: string; username: string; displayName: string }>; results: number[] }> {
    return this.request(`v1/accounts/${id(accountId)}/contacts/lookup`, { method: "POST", body: JSON.stringify({ ids }), signal });
  }
  /** Search WeChat once. Returned recipient references are private and account/session bound. */
  searchContacts(accountId: string, query: string, signal?: AbortSignal): Promise<NativeContactSearch> {
    return this.request(`v1/accounts/${id(accountId)}/search/contacts`, { method: "POST", body: JSON.stringify({ query }), signal });
  }
  /** Read incoming and outgoing request history from the official profile. */
  contactRequests(
    accountId: string,
    options?: { direction?: "incoming" | "outgoing"; actionable?: boolean; search?: string; limit?: number; cursor?: string },
    signal?: AbortSignal,
  ): Promise<NativeContactRequestPage> {
    const query = new URLSearchParams();
    for (const [k, v] of Object.entries(options ?? {})) if (v != null) query.set(k, String(v));
    return this.request(`v1/accounts/${id(accountId)}/contact-requests${query.size ? `?${query}` : ""}`, { signal });
  }
  /** List saved favorites, newest change first. Reading the list also starts reading changes from WeChat in the background. */
  favorites(
    accountId: string,
    options?: { type?: import("./native.generated.js").FavoriteType; tag?: number; limit?: number; cursor?: string },
    signal?: AbortSignal,
  ): Promise<import("./native.generated.js").FavoriteList> {
    const query = new URLSearchParams();
    for (const [k, v] of Object.entries(options ?? {})) if (v != null) query.set(k, String(v));
    return this.request(`v1/accounts/${id(accountId)}/favorites${query.size ? `?${query}` : ""}`, { signal });
  }
  /** Read one saved favorite with the fields of its type. Attachments are described, not downloaded. */
  favorite(accountId: string, favoriteId: number, signal?: AbortSignal): Promise<import("./native.generated.js").Favorite> {
    return this.request(`v1/accounts/${id(accountId)}/favorites/${id(String(favoriteId))}`, { signal });
  }
  /** List the saved Favorites tags with how many favorites carry each. */
  favoriteTags(accountId: string, signal?: AbortSignal): Promise<import("./native.generated.js").FavoriteTags> {
    return this.request(`v1/accounts/${id(accountId)}/favorite-tags`, { signal });
  }
  /**
   * Add a chat message (a text, link, location, picture or video), or a piece of text on its own, to Favorites on WeChat.
   * Adding the same message or text again moves its favorite to the top, so a repeat is safe.
   */
  addFavorite(
    accountId: string,
    input: { messageId: string } | { text: string },
  ): Promise<import("./native.generated.js").FavoriteAdd> {
    return this.favoriteChange("favorites", accountId, "POST", input);
  }
  /** Delete a favorite on WeChat. The change is sent once; after an uncertain result, read the favorite before sending it again. */
  deleteFavorite(accountId: string, favoriteId: number): Promise<import("./native.generated.js").FavoriteChange> {
    return this.favoriteChange(`favorites/${id(String(favoriteId))}`, accountId, "DELETE", undefined);
  }
  /** Add tags to a favorite and remove tags from it on WeChat, in one request. Names no tag has create tags. */
  updateFavoriteTags(
    accountId: string,
    favoriteId: number,
    change: { addTags?: import("./native.generated.js").FavoriteTagName[]; removeTags?: import("./native.generated.js").FavoriteTagName[] },
  ): Promise<import("./native.generated.js").FavoriteTagsChange> {
    return this.favoriteChange(`favorites/${id(String(favoriteId))}`, accountId, "PATCH", change);
  }
  /** Rename a Favorites tag on WeChat. */
  renameFavoriteTag(accountId: string, tagId: number, name: string): Promise<import("./native.generated.js").FavoriteChange> {
    return this.favoriteChange(`favorite-tags/${id(String(tagId))}`, accountId, "PATCH", { name });
  }
  /** Delete a Favorites tag on WeChat, which removes it from every favorite. */
  deleteFavoriteTag(accountId: string, tagId: number): Promise<import("./native.generated.js").FavoriteChange> {
    return this.favoriteChange(`favorite-tags/${id(String(tagId))}`, accountId, "DELETE", undefined);
  }
  private favoriteChange<T>(path: string, accountId: string, method: string, body: unknown): Promise<T> {
    return this.request(`v1/accounts/${id(accountId)}/${path}`, { method, body: body === undefined ? undefined : JSON.stringify(body) });
  }
  /** Read the current request version before accepting or deleting it. */
  contactRequest(accountId: string, requestId: string, signal?: AbortSignal): Promise<NativeContactRequest> {
    return this.request(`v1/accounts/${id(accountId)}/contact-requests/${id(requestId)}`, { signal });
  }
  private async contactMutation(
    accountId: string,
    path: string,
    method: string,
    input: unknown,
    key: string,
    action: string,
    signal?: AbortSignal,
  ): Promise<NativeOperation> {
    if (!key || key.length > 200 || /[\u0000-\u001f\u007f]/.test(key)) throw Error("A stable contact idempotency key is required");
    const op = await this.request<NativeOperation>(`v1/accounts/${id(accountId)}/${path}`, {
      method,
      body: input == null ? undefined : JSON.stringify(input),
      headers: { "Idempotency-Key": key },
      signal,
    });
    if (op.accountId !== accountId || op.kind !== "contact_mutation" || !op.id || (op.result as Record<string, unknown>)?.action !== action)
      throw Error("Native contact operation identity is invalid");
    return op;
  }
  /** Submit one greeting. Keep the same key after an uncertain result. */
  sendContactRequest(accountId: string, input: NativeContactRequestSend, key: string, signal?: AbortSignal): Promise<NativeOperation> {
    return this.contactMutation(accountId, "contact-requests", "POST", input, key, "send_request", signal);
  }
  /** Accept the inspected version of an incoming request. */
  acceptContactRequest(
    accountId: string,
    requestId: string,
    input: NativeContactRequestAccept | string,
    key: string,
    signal?: AbortSignal,
  ): Promise<NativeOperation> {
    return this.contactMutation(
      accountId,
      `contact-requests/${id(requestId)}/accept`,
      "POST",
      typeof input === "string" ? { expectedVersion: input } : input,
      key,
      "accept_request",
      signal,
    );
  }
  /** Save privacy, the remark or the labels once against the inspected version; retain the original key after uncertainty. */
  updateContact(accountId: string, username: string, input: NativeContactUpdate, key: string, signal?: AbortSignal): Promise<NativeOperation> {
    const action = input.labelIds !== undefined ? "set_labels" : input.remark !== undefined ? "update_remark" : "update_privacy";
    return this.contactMutation(accountId, `contacts/${id(username)}`, "PATCH", input, key, action, signal);
  }
  /** Delete this account's local request history; no server rejection or cancellation. */
  deleteContactRequest(accountId: string, requestId: string, expectedVersion: string, key: string, signal?: AbortSignal): Promise<NativeOperation> {
    return this.contactMutation(accountId, `contact-requests/${id(requestId)}`, "DELETE", { expectedVersion }, key, "delete_request", signal);
  }
  /** Remove this account's contact relationship while preserving chat history. */
  removeContact(accountId: string, username: string, key: string, signal?: AbortSignal): Promise<NativeOperation> {
    return this.contactMutation(accountId, `contacts/${id(username)}`, "DELETE", null, key, "remove_contact", signal);
  }
  /** Recover the original operation after losing its response; never resend with a new key. */
  contactMutationByKey(accountId: string, key: string, signal?: AbortSignal): Promise<NativeOperation> {
    return this.request(`v1/accounts/${id(accountId)}/contact-mutations/by-idempotency-key?${new URLSearchParams({ key })}`, { signal });
  }

  private async groupMutation(
    accountId: string,
    path: string,
    method: string,
    body: unknown,
    key: string | undefined,
    action: string,
    target: string | null,
    signal?: AbortSignal,
  ): Promise<NativeOperation> {
    // Settings changes (own display name, mute, pin, clearing the
    // announcement) set a value, so the daemon needs no key for them; every
    // other group change does.
    const repeatable = ["my_name", "mute", "pin", "clear_announcement"].includes(action);
    if (key === undefined ? !repeatable : typeof key !== "string" || !key || key.length > 200 || /[\u0000-\u001f\u007f]/.test(key))
      throw new Error("A stable group idempotency key is required");
    const operation = await this.request<NativeOperation>(`v1/accounts/${id(accountId)}/${path}`, {
      method,
      body: JSON.stringify(body),
      ...(key === undefined ? {} : { headers: { "Idempotency-Key": key } }),
      signal,
    });
    const result = operation?.result as Record<string, unknown> | undefined;
    if (
      !operation ||
      operation.accountId !== accountId ||
      operation.kind !== "group_mutation" ||
      typeof operation.id !== "string" ||
      !operation.id ||
      !result ||
      result.action !== action ||
      result.targetId !== target
    )
      throw new Error("Native group operation identity is invalid");
    return operation;
  }
  /** A repeated key returns the same operation. Uncertain mutations must be inspected, never repeated with a new key. */
  createGroup(accountId: string, input: NativeGroupCreateRequest, key: string, signal?: AbortSignal): Promise<NativeOperation> {
    return this.groupMutation(accountId, "groups", "POST", input, key, "create", null, signal);
  }
  renameGroup(accountId: string, groupId: string, name: string, key: string, signal?: AbortSignal): Promise<NativeOperation> {
    return this.groupMutation(accountId, `groups/${id(groupId)}`, "PATCH", { name }, key, "rename", groupId, signal);
  }
  leaveGroup(accountId: string, groupId: string, key: string, signal?: AbortSignal): Promise<NativeOperation> {
    return this.groupMutation(accountId, `groups/${id(groupId)}/leave`, "POST", {}, key, "leave", groupId, signal);
  }
  addGroupMembers(accountId: string, groupId: string, members: string[], key: string, signal?: AbortSignal): Promise<NativeOperation> {
    return this.groupMutation(accountId, `groups/${id(groupId)}/members`, "POST", { members }, key, "add_members", groupId, signal);
  }
  removeGroupMembers(accountId: string, groupId: string, members: string[], key: string, signal?: AbortSignal): Promise<NativeOperation> {
    return this.groupMutation(accountId, `groups/${id(groupId)}/members`, "DELETE", { members }, key, "remove_members", groupId, signal);
  }
  setMyGroupName(accountId: string, groupId: string, displayName: string, key?: string, signal?: AbortSignal): Promise<NativeOperation> {
    return this.groupMutation(accountId, `groups/${id(groupId)}/my-name`, "PUT", { displayName }, key, "my_name", groupId, signal);
  }
  clearGroupAnnouncement(accountId: string, groupId: string, key?: string, signal?: AbortSignal): Promise<NativeOperation> {
    return this.groupMutation(accountId, `groups/${id(groupId)}/announcement`, "DELETE", {}, key, "clear_announcement", groupId, signal);
  }
  setThreadMuted(accountId: string, threadId: string, muted: boolean, key?: string, signal?: AbortSignal): Promise<NativeOperation> {
    return this.groupMutation(accountId, `threads/${id(threadId)}/notifications`, "PUT", { muted }, key, "mute", threadId, signal);
  }
  setThreadPinned(accountId: string, threadId: string, pinned: boolean, key?: string, signal?: AbortSignal): Promise<NativeOperation> {
    if (typeof pinned !== "boolean") throw new Error("Thread pinned state must be a boolean");
    return this.groupMutation(accountId, `threads/${id(threadId)}/pin`, "PUT", { pinned }, key, "pin", threadId, signal);
  }
  refreshAvatar(accountId: string, username: string, options: { roomId?: string } = {}): Promise<NativeOperation> {
    return this.request(`v1/accounts/${id(accountId)}/avatars/${id(username)}/refresh`, { method: "POST", body: JSON.stringify(options) });
  }
  async avatar(accountId: string, username: string, signal?: AbortSignal): Promise<{ bytes: Uint8Array; contentType: string; etag: string | null }> {
    const response = await this.response(`v1/accounts/${id(accountId)}/avatars/${id(username)}`, { signal });
    const type = response.headers.get("content-type") ?? "";
    if (!type.startsWith("image/")) {
      await response.body?.cancel();
      throw new Error("Cached avatar is not an image");
    }
    return { bytes: await this.readBounded(response, 16 * 1024 * 1024), contentType: type, etag: response.headers.get("etag") };
  }
  /** Fetch the avatar image for a stored contact-card message. */
  async messageCardAvatar(accountId: string, messageId: string, signal?: AbortSignal): Promise<{ bytes: Uint8Array; contentType: string }> {
    const response = await this.response(`v1/accounts/${id(accountId)}/messages/${id(messageId)}/card-avatar`, { signal });
    const type = response.headers.get("content-type") ?? "";
    if (!type.startsWith("image/")) {
      await response.body?.cancel();
      throw new Error("Contact card avatar is not an image");
    }
    return { bytes: await this.readBounded(response, 16 * 1024 * 1024), contentType: type };
  }
  refreshContact(accountId: string, username: string, signal?: AbortSignal): Promise<NativeOperation> {
    return this.request(`v1/accounts/${id(accountId)}/contacts/${id(username)}/refresh`, { method: "POST", body: "{}", signal });
  }
  refreshGroup(accountId: string, roomId: string): Promise<NativeOperation> {
    return this.request(`v1/accounts/${id(accountId)}/groups/${id(roomId)}/refresh`, { method: "POST", body: "{}" });
  }
  refreshGroupMembers(accountId: string, roomId: string): Promise<NativeOperation> {
    return this.request(`v1/accounts/${id(accountId)}/groups/${id(roomId)}/members/refresh`, { method: "POST", body: "{}" });
  }
  syncContacts(accountId: string): Promise<NativeOperation> {
    return this.request(`v1/accounts/${id(accountId)}/contact-sync`, { method: "POST", body: "{}" });
  }
  syncGroups(accountId: string): Promise<NativeOperation> {
    return this.request(`v1/accounts/${id(accountId)}/group-sync`, { method: "POST", body: "{}" });
  }
  async messages(accountId: string, threadId: string, options?: string | NativeListOptions, signal?: AbortSignal): Promise<NativePage<NativeMessage>> {
    const result = await this.request<NativePage<NativeMessage>>(`v1/accounts/${id(accountId)}/threads/${id(threadId)}/messages${listQuery(options)}`, {
      signal,
    });
    for (const msg of result.items) {
      if (isNativeTombstone(msg)) continue;
      if (
        typeof msg.id !== "string" ||
        msg.accountId !== accountId ||
        msg.threadId !== threadId ||
        (msg.serverId != null && (typeof msg.serverId !== "string" || !/^\d+$/.test(msg.serverId)))
      )
        throw new Error("Invalid native message identity");
      validateMessageRecall(msg);
    }
    return result;
  }
  async message(accountId: string, messageId: string): Promise<NativeMessage> {
    const message = await this.request<NativeMessage>(`v1/accounts/${id(accountId)}/messages/${id(messageId)}`);
    if (
      message.id !== messageId ||
      message.accountId !== accountId ||
      (message.serverId != null && (typeof message.serverId !== "string" || !/^\d+$/.test(message.serverId)))
    )
      throw new Error("Invalid native message identity");
    validateMessageRecall(message);
    return message;
  }
  /** Account-wide local search, with the daemon's query-bound opaque cursor. */
  async searchMessages(accountId: string, options: NativeListOptions, signal?: AbortSignal): Promise<NativePage<NativeMessage>> {
    const result = await this.request<NativePage<NativeMessage>>(`v1/accounts/${id(accountId)}/messages${listQuery(options)}`, { signal });
    for (const message of result.items) {
      if (isNativeTombstone(message)) continue;
      if (
        typeof message.id !== "string" ||
        message.accountId !== accountId ||
        typeof message.threadId !== "string" ||
        !message.threadId ||
        (message.serverId != null && (typeof message.serverId !== "string" || !/^\d+$/.test(message.serverId)))
      )
        throw new Error("Invalid native archive message identity");
      validateMessageRecall(message);
    }
    return result;
  }
  /** Send text with optional group mentions and a quote of a locally stored message in the same chat.
   * Quoted-reply live acceptance and recipient rendering remain unverified; unsupported targets are rejected.
   */
  sendText(
    accountId: string,
    threadId: string,
    text: string,
    idempotencyKey: string,
    quoteOrOptions?: QuoteSendReference | NativeTextSendOptions,
  ): Promise<NativeSendIntent> {
    if (!idempotencyKey || /[\r\n]/.test(idempotencyKey)) throw new Error("An idempotency key is required");
    const options =
      quoteOrOptions &&
      typeof quoteOrOptions === "object" &&
      !Array.isArray(quoteOrOptions) &&
      ("mentions" in quoteOrOptions || "quote" in quoteOrOptions || Object.keys(quoteOrOptions).length === 0)
        ? (quoteOrOptions as NativeTextSendOptions)
        : undefined;
    const quote = options === undefined ? (quoteOrOptions as QuoteSendReference | undefined) : options.quote;
    if (options && Object.keys(options).some((key) => key !== "mentions" && key !== "quote")) throw new Error("Invalid text send options");
    const mentions = options?.mentions;
    if (mentions !== undefined) {
      const ids = mentions?.userIds ?? [];
      if (
        !threadId.endsWith("@chatroom") ||
        !mentions ||
        typeof mentions !== "object" ||
        Array.isArray(mentions) ||
        Object.keys(mentions).some((key) => key !== "userIds" && key !== "all" && key !== "positions") ||
        (mentions.userIds !== undefined && !Array.isArray(mentions.userIds)) ||
        (mentions.all !== undefined && typeof mentions.all !== "boolean") ||
        !Array.isArray(ids) ||
        ids.length > 128 ||
        new Set(ids).size !== ids.length ||
        (mentions.all === true) === ids.length > 0 ||
        ids.some((id) => typeof id !== "string" || !/^[A-Za-z0-9_@.-]{1,256}$/.test(id) || id === "notify@all")
      )
        throw new Error("Invalid text mentions");
      const positions = mentions.positions ?? [];
      if ((mentions.positions !== undefined && !Array.isArray(mentions.positions)) || positions.length > 256) throw new Error("Invalid text mentions");
      if (positions.length) {
        const boundary = (offset: number) =>
          !(
            offset > 0 &&
            offset < text.length &&
            text.charCodeAt(offset - 1) >= 0xd800 &&
            text.charCodeAt(offset - 1) <= 0xdbff &&
            text.charCodeAt(offset) >= 0xdc00 &&
            text.charCodeAt(offset) <= 0xdfff
          );
        const covered = new Set<number>();
        const recipients = mentions.all === true ? 1 : ids.length;
        let previous = 0;
        if (!text || text.includes("\0") || new TextEncoder().encode(text).length > 65536) throw new Error("Invalid text mentions");
        for (const position of positions) {
          if (
            !position ||
            typeof position !== "object" ||
            Array.isArray(position) ||
            Object.keys(position).some((key) => !["start", "end", "index"].includes(key)) ||
            !Number.isSafeInteger(position.start) ||
            !Number.isSafeInteger(position.end) ||
            !Number.isSafeInteger(position.index) ||
            position.start < previous ||
            position.start >= position.end ||
            position.end > text.length ||
            position.index < 0 ||
            position.index >= recipients ||
            !boundary(position.start) ||
            !boundary(position.end)
          )
            throw new Error("Invalid text mentions");
          const span = text.slice(position.start, position.end);
          const label = span.slice(1, -1);
          if (
            !span.startsWith("@") ||
            !span.endsWith("\u2005") ||
            !label.trim() ||
            new TextEncoder().encode(label).length > 1024 ||
            /[\u0000-\u001f\u007f-\u009f\u2005\ud800-\udfff]/u.test(label)
          )
            throw new Error("Invalid text mentions");
          covered.add(position.index);
          previous = position.end;
        }
        if (covered.size !== recipients) throw new Error("Invalid text mentions");
      }
    }
    if (
      quote !== undefined &&
      (!quote ||
        typeof quote !== "object" ||
        Array.isArray(quote) ||
        Object.keys(quote).some((key) => key !== "messageId" && key !== "serverId") ||
        typeof quote.messageId !== "string" ||
        !quote.messageId ||
        quote.messageId.length > 8192 ||
        typeof quote.serverId !== "string" ||
        !/^[1-9]\d{0,19}$/.test(quote.serverId) ||
        BigInt(quote.serverId) > 18446744073709551615n)
    )
      throw new Error("Invalid quote message identity");
    const input =
      quote === undefined && mentions === undefined
        ? { threadId, text }
        : { kind: "text", threadId, text, ...(quote !== undefined && { quote }), ...(mentions !== undefined && { mentions }) };
    return this.request(`v1/accounts/${id(accountId)}/sends`, { method: "POST", headers: { "Idempotency-Key": idempotencyKey }, body: JSON.stringify(input) });
  }
  send(accountId: string, sendId: string, signal?: AbortSignal): Promise<NativeSendIntent> {
    return this.request(`v1/accounts/${id(accountId)}/sends/${id(sendId)}`, { signal });
  }
  sendShare(accountId: string, input: ShareSendRequest, key: string, signal?: AbortSignal): Promise<NativeSendIntent> {
    if (!key || key.length > 200 || /[\u0000-\u001f\u007f]/.test(key)) throw new Error("An idempotency key is required");
    return this.request(`v1/accounts/${id(accountId)}/sends`, { method: "POST", headers: { "Idempotency-Key": key }, body: JSON.stringify(input), signal });
  }
  /** Send a contact card (`"self"`, a contact ID, or an Official Account ID) to a conversation. */
  sendContactCard(accountId: string, input: ContactCardSendRequest, key: string, signal?: AbortSignal): Promise<NativeSendIntent> {
    if (!key || key.length > 200 || /[\u0000-\u001f\u007f]/.test(key)) throw new Error("An idempotency key is required");
    return this.request(`v1/accounts/${id(accountId)}/sends`, { method: "POST", headers: { "Idempotency-Key": key }, body: JSON.stringify(input), signal });
  }
  /** Start a Group Note (接龙) in a group, or add an entry to one with `joinMessageId`. */
  sendGroupNote(accountId: string, input: import("./native.generated.js").GroupNoteSendRequest, key: string, signal?: AbortSignal): Promise<NativeSendIntent> {
    if (!key || key.length > 200 || /[\u0000-\u001f\u007f]/.test(key)) throw new Error("An idempotency key is required");
    return this.request(`v1/accounts/${id(accountId)}/sends`, { method: "POST", headers: { "Idempotency-Key": key }, body: JSON.stringify(input), signal });
  }
  /** Pat a member of a chat (拍一拍). `referenceMessageId` is the message whose sender is patted. */
  sendPat(accountId: string, input: PatSendRequest, key: string, signal?: AbortSignal): Promise<NativeSendIntent> {
    if (!key || key.length > 200 || /[\u0000-\u001f\u007f]/.test(key)) throw new Error("An idempotency key is required");
    return this.request(`v1/accounts/${id(accountId)}/sends`, { method: "POST", headers: { "Idempotency-Key": key }, body: JSON.stringify(input), signal });
  }
  /** Forward one or more local messages to a single destination chat (one by one or combined). */
  async forwardMessages(accountId: string, input: MessageForwardRequest, key: string, signal?: AbortSignal): Promise<NativeOperation> {
    if (typeof key !== "string" || !key || key.length > 200 || /[\u0000-\u001f\u007f]/.test(key))
      throw new Error("A stable forward idempotency key is required");
    const operation = await this.request<NativeOperation>(`v1/accounts/${id(accountId)}/forwards`, {
      method: "POST",
      headers: { "Idempotency-Key": key },
      body: JSON.stringify(input),
      signal,
    });
    if (
      !operation ||
      operation.accountId !== accountId ||
      operation.kind !== "message_forward" ||
      typeof operation.id !== "string" ||
      !operation.id ||
      typeof operation.state !== "string"
    ) {
      throw new Error("Native forward operation identity is invalid");
    }
    return operation;
  }
  /** Inspect a message-forward operation using its original idempotency key. */
  forwardByKey(accountId: string, key: string, signal?: AbortSignal): Promise<NativeOperation> {
    if (typeof key !== "string" || !key || key.length > 200 || /[\u0000-\u001f\u007f]/.test(key)) throw new Error("Invalid idempotency key");
    return this.request(`v1/accounts/${id(accountId)}/forwards/by-idempotency-key?${new URLSearchParams({ key })}`, { signal });
  }
  /** Preview files, fallbacks and estimated sizes for a multi-select message download without starting transfers. */
  previewMessageDownload(accountId: string, input: MessageDownloadRequest, signal?: AbortSignal): Promise<MessageDownloadPreview> {
    return this.request(`v1/accounts/${id(accountId)}/downloads/preview`, {
      method: "POST",
      body: JSON.stringify(input),
      signal,
    });
  }
  /** Start an ephemeral download bundle for one or more stored messages. */
  createMessageDownload(accountId: string, input: MessageDownloadRequest, signal?: AbortSignal): Promise<MessageDownload> {
    return this.request(`v1/accounts/${id(accountId)}/downloads`, {
      method: "POST",
      body: JSON.stringify(input),
      signal,
    });
  }
  /** Inspect the live progress and resolved items of an ephemeral download bundle. */
  messageDownload(accountId: string, downloadId: string, signal?: AbortSignal): Promise<MessageDownload> {
    return this.request(`v1/accounts/${id(accountId)}/downloads/${id(downloadId)}`, { signal });
  }
  /** Cancel an in-progress download bundle or release a ready bundle's ephemeral metadata. */
  cancelMessageDownload(accountId: string, downloadId: string, signal?: AbortSignal): Promise<MessageDownload> {
    return this.request(`v1/accounts/${id(accountId)}/downloads/${id(downloadId)}`, { method: "DELETE", signal });
  }
  /** Stream a ready download bundle's raw file or ZIP archive in bounded chunks. */
  async messageDownloadContentStream(accountId: string, downloadId: string, options: { signal?: AbortSignal } = {}): Promise<NativeDownloadContentStream> {
    const cancellation = new AbortController();
    const signal = options.signal ? AbortSignal.any([options.signal, cancellation.signal]) : cancellation.signal;
    const response = await this.response(`v1/accounts/${id(accountId)}/downloads/${id(downloadId)}/content`, { signal }, false, this.mediaTimeoutMs);
    const rawLength = response.headers.get("content-length");
    if (rawLength && !/^\d+$/.test(rawLength)) {
      await response.body?.cancel();
      throw new Error("Invalid download content length");
    }
    const contentLength = rawLength ? Number(rawLength) : null;
    if (!response.body && contentLength && contentLength > 0) {
      throw new Error("Download response length mismatch");
    }
    let activeReader: ReadableStreamDefaultReader<Uint8Array> | undefined;
    const iterate = async function* () {
      cancellation.signal.throwIfAborted();
      options.signal?.throwIfAborted();
      const reader = response.body?.getReader();
      if (!reader) return;
      activeReader = reader;
      let received = 0;
      try {
        while (true) {
          cancellation.signal.throwIfAborted();
          options.signal?.throwIfAborted();
          const { value, done } = await reader.read();
          cancellation.signal.throwIfAborted();
          options.signal?.throwIfAborted();
          if (done) break;
          received += value.byteLength;
          if (contentLength !== null && received > contentLength) {
            throw new Error("Download response exceeded declared length");
          }
          yield value;
        }
        if (contentLength !== null && received !== contentLength) {
          throw new Error("Download response ended early");
        }
      } finally {
        await reader.cancel().catch(() => {});
        reader.releaseLock();
        activeReader = undefined;
      }
    };
    let claimed = false;
    const stream: AsyncIterable<Uint8Array> = {
      [Symbol.asyncIterator]() {
        if (claimed) throw new Error("Download stream was already consumed");
        claimed = true;
        return iterate();
      },
    };
    return {
      stream,
      cancel: async () => {
        cancellation.abort();
        await (activeReader ? activeReader.cancel() : response.body?.cancel())?.catch(() => {});
      },
      contentType: response.headers.get("content-type") ?? "application/octet-stream",
      contentDisposition: response.headers.get("content-disposition"),
      contentLength,
      status: response.status,
    };
  }
  sendByKey(accountId: string, key: string): Promise<NativeSendIntent | MediaJob> {
    if (!key || key.length > 200) throw new Error("Invalid idempotency key");
    return this.request(`v1/accounts/${id(accountId)}/sends/by-idempotency-key?key=${encodeURIComponent(key)}`);
  }
  cancelSend(accountId: string, sendId: string): Promise<NativeSendIntent | MediaJob> {
    return this.request(`v1/accounts/${id(accountId)}/sends/${id(sendId)}/cancel`, { method: "POST", body: "{}" });
  }
  /** A disk-backed Blob avoids holding the source in memory before staging. */
  async upload(
    accountId: string,
    bytes: Uint8Array | Blob,
    name: string,
    contentType = "application/octet-stream",
    signal?: AbortSignal,
  ): Promise<OwnedMediaSource> {
    const size = bytes instanceof Blob ? bytes.size : bytes.byteLength;
    if (!size || size > NATIVE_MAX_SOURCE_BYTES || !name || name.length > 255 || /[\r\n/\\]/.test(name)) throw new Error("Invalid bounded media upload");
    const part =
      bytes instanceof Blob
        ? bytes.slice(0, bytes.size, contentType)
        : new Blob([bytes.buffer instanceof ArrayBuffer ? new Uint8Array(bytes.buffer, bytes.byteOffset, bytes.byteLength) : new Uint8Array(bytes)], {
            type: contentType,
          });
    const form = new FormData();
    form.set("file", part, name);
    const response = await this.response(`v1/accounts/${id(accountId)}/uploads`, { method: "POST", body: form, signal }, false, this.mediaTimeoutMs);
    return JSON.parse(new TextDecoder().decode(await this.readBounded(response))) as OwnedMediaSource;
  }
  /** Delete an upload you have finished with, such as the source of an added sticker. Uploads a pending send or preparation needs are kept (`upload_in_use`). */
  releaseUpload(accountId: string, sourceId: string, signal?: AbortSignal): Promise<NativeUploadRelease> {
    return this.request(`v1/accounts/${id(accountId)}/uploads/${id(sourceId)}`, { method: "DELETE", signal });
  }
  /** Derive Saved and all added official pack tabs from the account profile. */
  stickerCollections(accountId: string, signal?: AbortSignal): Promise<import("./native.generated.js").StickerCollections> {
    return this.request(`v1/accounts/${id(accountId)}/sticker-collections`, { signal });
  }
  /** Read the available catalog page, or every account-added pack independently of the feed. */
  stickerPacks(
    accountId: string,
    query: { membership?: "added"; cursor?: string } = {},
    signal?: AbortSignal,
  ): Promise<import("./native.generated.js").StickerPackList> {
    if (query.membership && query.cursor) throw new Error("The added-pack list does not take a catalog cursor");
    const params = new URLSearchParams();
    if (query.membership) params.set("membership", query.membership);
    if (query.cursor) params.set("cursor", query.cursor);
    return this.request(`v1/accounts/${id(accountId)}/sticker-packs${params.size ? `?${params}` : ""}`, { signal });
  }
  /** Read pack metadata; membership and content readiness are separate fields. */
  stickerPack(accountId: string, packId: string, signal?: AbortSignal): Promise<import("./native.generated.js").StickerPack> {
    return this.request(`v1/accounts/${id(accountId)}/sticker-packs/${id(packId)}`, { signal });
  }
  /** Read complete supplied contents and optional official captions without downloading media. */
  stickerPackItems(accountId: string, packId: string, language = "en", signal?: AbortSignal): Promise<import("./native.generated.js").StickerPackStickers> {
    return this.request(`v1/accounts/${id(accountId)}/sticker-packs/${id(packId)}/stickers?language=${encodeURIComponent(language)}`, { signal });
  }
  /** Read one item within a selected pack, using its stable original identity. */
  stickerPackItem(
    accountId: string,
    packId: string,
    stickerId: string,
    language = "en",
    signal?: AbortSignal,
  ): Promise<import("./native.generated.js").StickerPackSticker> {
    return this.request(`v1/accounts/${id(accountId)}/sticker-packs/${id(packId)}/stickers/${id(stickerId)}?language=${encodeURIComponent(language)}`, {
      signal,
    });
  }
  /** Establish eligible-free membership. Already satisfied intents reconcile as no-ops. */
  addStickerPack(accountId: string, packId: string, key: string, signal?: AbortSignal): Promise<MediaJob> {
    return this.stickerSubmission(accountId, `sticker-packs/${id(packId)}/membership`, "PUT", {}, key, undefined, signal);
  }
  /** Remove membership asynchronously, preserving Saved references and chat history. */
  removeStickerPack(accountId: string, packId: string, key: string, signal?: AbortSignal): Promise<MediaJob> {
    return this.stickerSubmission(accountId, `sticker-packs/${id(packId)}/membership`, "DELETE", undefined, key, undefined, signal);
  }
  /** Read Saved membership and order from the official profile without refreshing it. */
  customStickers(accountId: string, signal?: AbortSignal): Promise<import("./native.generated.js").CustomStickerList> {
    return this.request(`v1/accounts/${id(accountId)}/custom-stickers`, { signal });
  }
  /** Read one Saved sticker by its stable content identity. */
  customSticker(accountId: string, stickerId: string, signal?: AbortSignal): Promise<import("./native.generated.js").CustomSticker> {
    return this.request(`v1/accounts/${id(accountId)}/custom-stickers/${id(stickerId)}`, { signal });
  }
  /** Prepare owned image/GIF bytes without saving or sending. Reuse the key after timeouts. */
  prepareSticker(accountId: string, input: import("./native.generated.js").StickerPreparationRequest, key: string, signal?: AbortSignal): Promise<MediaJob> {
    if (!key || key.length > 200 || /[\r\n]/.test(key)) throw new Error("An idempotency key is required");
    return this.request(`v1/accounts/${id(accountId)}/sticker-preparations`, {
      method: "POST",
      headers: { "Idempotency-Key": key },
      body: JSON.stringify(input),
      signal,
    });
  }
  /** Save prepared media or a verified received sticker into Saved. Does not send. */
  addCustomSticker(accountId: string, input: import("./native.generated.js").AddCustomStickerRequest, key: string, signal?: AbortSignal): Promise<MediaJob> {
    return this.stickerSubmission(accountId, "custom-stickers", "POST", input, key, undefined, signal);
  }
  /** Move with a fresh collection revision; null afterId means first. */
  moveCustomSticker(
    accountId: string,
    stickerId: string,
    input: import("./native.generated.js").MoveCustomStickerRequest,
    revision: string,
    key: string,
    signal?: AbortSignal,
  ): Promise<MediaJob> {
    return this.stickerSubmission(accountId, `custom-stickers/${id(stickerId)}`, "PATCH", input, key, revision, signal);
  }
  /** Remove membership asynchronously. A stale revision returns HTTP 412. */
  removeCustomSticker(accountId: string, stickerId: string, revision: string, key: string, signal?: AbortSignal): Promise<MediaJob> {
    return this.stickerSubmission(accountId, `custom-stickers/${id(stickerId)}`, "DELETE", undefined, key, revision, signal);
  }
  /** Request reconciliation instead of polling account collection lists. */
  syncStickers(accountId: string, input: import("./native.generated.js").StickerSyncRequest, key: string, signal?: AbortSignal): Promise<MediaJob> {
    return this.stickerSubmission(accountId, "sticker-syncs", "POST", input, key, undefined, signal);
  }
  /** Acquire one Saved original, one pack item or one selected pack; GET never starts transfers. */
  downloadSticker(accountId: string, input: import("./native.generated.js").StickerDownloadRequest, key: string, signal?: AbortSignal): Promise<MediaJob> {
    return this.stickerSubmission(accountId, "sticker-downloads", "POST", input, key, undefined, signal);
  }
  private stickerSubmission(
    accountId: string,
    resource: string,
    method: string,
    input: unknown,
    key: string,
    revision?: string,
    signal?: AbortSignal,
  ): Promise<MediaJob> {
    if (!key || key.length > 200 || /[\u0000-\u001f\u007f]/.test(key)) throw new Error("An idempotency key is required");
    if (revision !== undefined && !/^[0-9a-f]{64}$/.test(revision)) throw new Error("A collection revision is required");
    return this.request(`v1/accounts/${id(accountId)}/${resource}`, {
      method,
      headers: { "Idempotency-Key": key, ...(revision !== undefined && { "If-Match": `"${revision}"` }) },
      ...(input !== undefined && { body: JSON.stringify(input) }),
      signal,
    });
  }
  /** Read the original preparation job and verified output/preview references. */
  stickerPreparation(accountId: string, preparationId: string, signal?: AbortSignal): Promise<MediaJob> {
    return this.request(`v1/accounts/${id(accountId)}/sticker-preparations/${id(preparationId)}`, { signal });
  }
  /** Send one stable Saved, added-pack or preparation reference. Reuse the submission key after timeouts. */
  sendSticker(accountId: string, input: import("./native.generated.js").StickerSendRequest, key: string, signal?: AbortSignal): Promise<MediaJob> {
    return this.stickerSubmission(accountId, "sends", "POST", input, key, undefined, signal);
  }
  sendMedia(accountId: string, input: MediaSendRequest, key: string): Promise<MediaJob> {
    if (!key || /[\r\n]/.test(key)) throw new Error("An idempotency key is required");
    return this.request(`v1/accounts/${id(accountId)}/sends`, { method: "POST", headers: { "Idempotency-Key": key }, body: JSON.stringify(input) });
  }
  mediaAssets(accountId: string, messageId: string, signal?: AbortSignal): Promise<{ items: MediaAsset[] }> {
    return this.request(`v1/accounts/${id(accountId)}/messages/${id(messageId)}/media`, { signal });
  }
  async mediaAssetsBatch(accountId: string, messageIds: string[], signal?: AbortSignal): Promise<import("./native.generated.js").NativeMediaBatch> {
    if (!messageIds.length || messageIds.length > 40 || messageIds.some((id) => !id || id.length > 8192) || new Set(messageIds).size !== messageIds.length)
      throw new Error("Invalid media lookup batch");
    if (this.mediaBatchSupported) {
      try {
        const batch = await this.request<import("./native.generated.js").NativeMediaBatch>(`v1/accounts/${id(accountId)}/media/lookup`, {
          method: "POST",
          body: JSON.stringify({ messageIds }),
          signal,
        });
        const expected = new Set(messageIds);
        if (!Array.isArray(batch.items) || batch.items.length !== expected.size) throw new Error("Invalid media lookup response");
        for (const item of batch.items) {
          if (
            !expected.delete(item.messageId) ||
            !Array.isArray(item.assets) ||
            (item.error !== null && typeof item.error !== "string") ||
            item.assets.some((asset) => asset.accountId !== accountId || asset.messageId !== item.messageId)
          )
            throw new Error("Invalid media lookup identity");
        }
        return batch;
      } catch (error) {
        if (!(error instanceof NativeApiError) || ![404, 405].includes(error.status)) throw error;
        this.mediaBatchSupported = false;
      }
    }
    return {
      items: await Promise.all(
        messageIds.map(async (messageId) => {
          try {
            return { messageId, assets: (await this.mediaAssets(accountId, messageId, signal)).items, error: null };
          } catch (error) {
            if (!(error instanceof NativeApiError)) throw error;
            return { messageId, assets: [], error: error.code };
          }
        }),
      ),
    };
  }
  transferMedia(accountId: string, input: MediaTransferRequest): Promise<MediaJob> {
    return this.request(`v1/accounts/${id(accountId)}/messages/${id(input.messageId)}/media-transfers`, { method: "POST", body: JSON.stringify(input) });
  }
  /** The copies of one forwarded chat-history item's image, video or file (item IDs come from the message's `chatHistory`). */
  chatHistoryItemMedia(accountId: string, messageId: string, itemId: string, signal?: AbortSignal): Promise<NativeMediaAssets> {
    return this.request(`v1/accounts/${id(accountId)}/messages/${id(messageId)}/items/${id(itemId)}/media`, { signal });
  }
  /** Start downloading one copy of a forwarded chat-history item's attachment. */
  transferChatHistoryItemMedia(accountId: string, itemId: string, input: MediaTransferRequest): Promise<MediaJob> {
    const path = `v1/accounts/${id(accountId)}/messages/${id(input.messageId)}/items/${id(itemId)}/media-transfers`;
    return this.request(path, { method: "POST", body: JSON.stringify(input) });
  }
  mediaAsset(accountId: string, assetId: string): Promise<MediaAsset> {
    return this.request(`v1/accounts/${id(accountId)}/media/${id(assetId)}`);
  }
  job(accountId: string, jobId: string, signal?: AbortSignal): Promise<MediaJob> {
    return this.request(`v1/accounts/${id(accountId)}/media-jobs/${id(jobId)}`, { signal });
  }
  cancelJob(accountId: string, jobId: string): Promise<MediaJob> {
    return this.request(`v1/accounts/${id(accountId)}/media-jobs/${id(jobId)}/cancel`, { method: "POST", body: "{}" });
  }
  retryJob(accountId: string, jobId: string, options: NativeMediaJobRetryRequest = {}): Promise<MediaJob> {
    if (!options || typeof options !== "object" || Array.isArray(options) || Object.keys(options).some((key) => key !== "reuseCompletedUpload"))
      throw new Error("Invalid media retry options");
    const reuse = options.reuseCompletedUpload;
    if (reuse !== undefined && typeof reuse !== "boolean") throw new Error("Invalid media retry options");
    return this.request(`v1/accounts/${id(accountId)}/media-jobs/${id(jobId)}/${reuse === true ? "retry-completed-upload" : "retry"}`, {
      method: "POST",
      body: JSON.stringify(reuse === undefined ? {} : { reuseCompletedUpload: reuse }),
    });
  }
  repairMediaWriteback(accountId: string, limit = 25): Promise<NativeOperation> {
    if (!Number.isInteger(limit) || limit < 1 || limit > 100) throw new Error("Invalid media writeback limit");
    return this.request(`v1/accounts/${id(accountId)}/media-writeback/repair`, { method: "POST", body: JSON.stringify({ limit }) });
  }
  /** Consume the bounded stream once, or cancel it; this never starts a CDN transfer. */
  async mediaContentStream(accountId: string, assetId: string, options: NativeMediaContentOptions = {}): Promise<NativeMediaContentStream> {
    const max = options.maxBytes ?? 128 * 1024 * 1024;
    if (
      !Number.isInteger(max) ||
      max < 1 ||
      max > Math.max(128 * 1024 * 1024, NATIVE_MAX_SOURCE_BYTES) ||
      (options.range && !/^bytes=(?:\d+-\d*|-\d+)$/.test(options.range)) ||
      (options.representation != null && !["original", "preview"].includes(options.representation))
    )
      throw new Error("Invalid bounded content request");
    const query = options.representation === "preview" ? "?representation=preview" : "";
    const cancellation = new AbortController();
    const response = await this.response(
      `v1/accounts/${id(accountId)}/media/${id(assetId)}/content${query}`,
      {
        signal: options.signal ? AbortSignal.any([options.signal, cancellation.signal]) : cancellation.signal,
        headers: options.range ? { Range: options.range } : {},
      },
      false,
      this.mediaTimeoutMs,
    );
    const length = response.headers.get("content-length");
    if (length && (!/^\d+$/.test(length) || Number(length) > max)) {
      await response.body?.cancel();
      throw new Error("Native media response exceeds its bound");
    }
    if (!response.body && length && Number(length) > 0) throw new Error("Native media response length mismatch");
    let activeReader: ReadableStreamDefaultReader<Uint8Array> | undefined;
    const iterate = async function* () {
      cancellation.signal.throwIfAborted();
      options.signal?.throwIfAborted();
      const reader = response.body?.getReader();
      if (!reader) return;
      activeReader = reader;
      let size = 0;
      try {
        while (true) {
          cancellation.signal.throwIfAborted();
          options.signal?.throwIfAborted();
          const { value, done } = await reader.read();
          cancellation.signal.throwIfAborted();
          options.signal?.throwIfAborted();
          if (done) break;
          size += value.byteLength;
          if (size > max) throw new Error("Native media response exceeds its bound");
          yield value;
        }
        if (length && size !== Number(length)) throw new Error("Native media response length mismatch");
      } finally {
        await reader.cancel().catch(() => {});
        reader.releaseLock();
        activeReader = undefined;
      }
    };
    let claimed = false;
    const stream: AsyncIterable<Uint8Array> = {
      [Symbol.asyncIterator]() {
        if (claimed) throw new Error("Native media stream was already consumed");
        claimed = true;
        return iterate();
      },
    };
    return {
      stream,
      cancel: async () => {
        cancellation.abort();
        await (activeReader ? activeReader.cancel() : response.body?.cancel())?.catch(() => {});
      },
      contentType: response.headers.get("content-type") ?? "application/octet-stream",
      etag: response.headers.get("etag"),
      contentRange: response.headers.get("content-range"),
      sourceSha256: response.headers.get("x-source-sha256"),
      status: response.status,
    };
  }
  async mediaContent(accountId: string, assetId: string, options: NativeMediaContentOptions = {}): Promise<NativeMediaContentMetadata & { bytes: Uint8Array }> {
    const { stream, cancel: _cancel, ...metadata } = await this.mediaContentStream(accountId, assetId, options);
    const chunks: Uint8Array[] = [];
    let size = 0;
    for await (const chunk of stream) {
      chunks.push(chunk);
      size += chunk.byteLength;
    }
    const bytes = new Uint8Array(size);
    let offset = 0;
    for (const chunk of chunks) {
      bytes.set(chunk, offset);
      offset += chunk.byteLength;
    }
    return { ...metadata, bytes };
  }
  markRead(accountId: string, threadId: string, expectedVersion: string): Promise<unknown> {
    if (typeof expectedVersion !== "string" || !expectedVersion || expectedVersion.length > 128) throw new Error("Read version is required");
    return this.request(`v1/accounts/${id(accountId)}/threads/${id(threadId)}/read-state`, { method: "POST", body: JSON.stringify({ expectedVersion }) });
  }

  events(accountId: string, after = "0", limit = 100): Promise<{ items: NativeEvent[]; nextCursor: string }> {
    if (!Number.isInteger(limit) || limit < 1 || limit > 200) throw new Error("Invalid event page limit");
    return this.request<{ items: NativeEvent[]; nextCursor: string }>(`v1/accounts/${id(accountId)}/events?after=${decimal(after)}&limit=${limit}`).then(
      (page) => {
        for (const event of page.items) if (event.kind === "message.recalled") validateNativeRecallMetadata(event.data);
        return page;
      },
    );
  }
  ack(accountId: string, consumerId: string, cursor: string): Promise<unknown> {
    return this.request(`v1/accounts/${id(accountId)}/consumers/${id(consumerId)}/ack`, { method: "POST", body: JSON.stringify({ cursor: decimal(cursor) }) });
  }
  async *watch(accountId: string, after = "0", signal?: AbortSignal, options: { onActivity?: () => void } = {}): AsyncGenerator<NativeEvent> {
    const connection = new AbortController();
    const streamSignal = signal ? AbortSignal.any([signal, connection.signal]) : connection.signal;
    const bounded = async <T>(work: () => Promise<T>, milliseconds: number, reason: string): Promise<T> => {
      if (streamSignal.aborted) throw streamSignal.reason;
      let timer: ReturnType<typeof setTimeout> | undefined;
      let onAbort: () => void = () => {};
      const interrupted = new Promise<never>((_resolve, reject) => {
        onAbort = () => reject(streamSignal.reason ?? new Error("Native SSE cancelled"));
        streamSignal.addEventListener("abort", onAbort, { once: true });
        timer = setTimeout(() => connection.abort(new Error(reason)), milliseconds);
      });
      try {
        return await Promise.race([work(), interrupted]);
      } finally {
        clearTimeout(timer);
        streamSignal.removeEventListener("abort", onAbort);
      }
    };
    let reader: ReadableStreamDefaultReader<Uint8Array> | undefined;
    const decoder = new TextDecoder();
    let buffer = "";
    let data: string[] = [];
    let dataBytes = 0;
    let eventCursor = "";
    let eventType = "";
    try {
      const response = await bounded(
        () =>
          this.response(
            `v1/accounts/${id(accountId)}/events/stream?after=${decimal(after)}`,
            { signal: streamSignal, headers: { Accept: "text/event-stream" } },
            true,
          ),
        this.timeoutMs,
        "Native SSE connection timeout",
      );
      if (!response.headers.get("content-type")?.startsWith("text/event-stream")) {
        await response.body?.cancel();
        throw new Error("Expected native SSE response");
      }
      reader = response.body?.getReader();
      if (!reader) throw new Error("Native SSE has no body");
      while (true) {
        // Server keepalive comments arrive every 15 seconds. Bound only the
        // awaited read, not time spent yielding an event to a slow consumer.
        const activeReader = reader;
        const { value, done } = await bounded(() => activeReader.read(), this.streamIdleTimeoutMs, "Native SSE idle timeout");
        if (done) break;
        options.onActivity?.();
        buffer += decoder.decode(value, { stream: true });
        if (buffer.length > 1024 * 1024) throw new Error("Native SSE frame exceeds its bound");
        let newline: number;
        while ((newline = buffer.indexOf("\n")) >= 0) {
          const line = buffer.slice(0, newline).replace(/\r$/, "");
          buffer = buffer.slice(newline + 1);
          if (!line) {
            if (data.length) {
              const payload = JSON.parse(data.join("\n"));
              if (eventType === "error") {
                const code = typeof payload.error?.code === "string" && /^[a-z0-9_]{1,80}$/.test(payload.error.code) ? payload.error.code : "stream_failed";
                throw new NativeApiError(code === "event_cursor_expired" ? 410 : 500, code, false);
              }
              const event = payload as NativeEvent;
              if (!event || typeof event.kind !== "string" || !event.data || typeof event.data !== "object") throw new Error("Invalid native event");
              if (event.kind === "message.recalled") validateNativeRecallMetadata(event.data);
              event.cursor = decimal(event.cursor ?? eventCursor);
              yield event;
            }
            data = [];
            dataBytes = 0;
            eventCursor = "";
            eventType = "";
          } else if (line.startsWith("data:")) {
            const item = line.slice(5).replace(/^ /, "");
            data.push(item);
            dataBytes += item.length;
          } else if (line.startsWith("event:")) eventType = line.slice(6).trim();
          else if (line.startsWith("id:")) eventCursor = line.slice(3).trim();
          if (dataBytes > 1024 * 1024) throw new Error("Native SSE event exceeds its bound");
        }
      }
    } finally {
      connection.abort();
      if (reader) {
        await reader.cancel().catch(() => {});
        reader.releaseLock();
      }
    }
  }
}
