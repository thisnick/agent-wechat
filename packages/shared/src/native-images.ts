import type { NativeMediaTicket, NativeMediaTicketRequest, NativeOperation } from "./native.generated.js";
import { NativeGroupMethods } from "./native-groups.ts";
import { id } from "./native-transport.ts";

/** Saved image quality: the best copy saved (the default), or a specific one. */
export type NativeImageQuality = "best" | "original" | "standard" | "thumbnail";
/** Bytes of an image or video the daemon returned, with their media type. */
export type NativeBinaryContent = { bytes: Uint8Array; contentType: string };

/** Avatars, saved message images and media stream tickets. */
export class NativeImageMethods extends NativeGroupMethods {
  /**
   * Issue a short-lived, multi-use stream ticket bound to one media asset or Moments media item
   * on this account, so `<video>`/`<audio>` elements or browser downloads can stream without
   * putting persistent bearer tokens in URLs.
   */
  createMediaTicket(accountId: string, input: NativeMediaTicketRequest, signal?: AbortSignal): Promise<NativeMediaTicket> {
    return this.request(`v1/accounts/${id(accountId)}/media-tickets`, {
      method: "POST",
      body: JSON.stringify(input),
      signal,
    });
  }
  /**
   * Resolve a relative `ticket.url` returned by `createMediaTicket()` against this client's
   * `baseUrl` (preserving any proxy path prefix), optionally appending `&download=1` and a
   * safe attachment `filename`.
   */
  mediaTicketUrl(ticketUrl: string, options?: { download?: boolean; filename?: string }): string {
    if (typeof ticketUrl !== "string" || !ticketUrl.startsWith("/v1/accounts/") || ticketUrl.startsWith("//") || /[\r\n\\]/.test(ticketUrl)) {
      throw new Error("Invalid media ticket URL");
    }
    const rawPath = ticketUrl.split("?")[0] ?? "";
    if (rawPath.split("/").some((segment) => segment === "." || segment === ".." || /%2e|%2f|%5c/i.test(segment))) {
      throw new Error("Invalid media ticket URL");
    }
    const resolved = new URL(ticketUrl.slice(1), this.baseUrl);
    if (resolved.origin !== this.baseUrl.origin || !resolved.pathname.startsWith(`${this.baseUrl.pathname}v1/accounts/`)) {
      throw new Error("Media ticket URL escaped client base URL");
    }
    if (options?.download) resolved.searchParams.set("download", "1");
    if (options?.filename !== undefined) resolved.searchParams.set("filename", options.filename);
    return resolved.toString();
  }
  /** Retrieve the large avatar of the signed-in account. Requires admin. */
  async getOwnAvatar(accountId: string, signal?: AbortSignal): Promise<Uint8Array> {
    const response = await this.response(`v1/accounts/${id(accountId)}/profile/avatar`, { signal });
    if (response.headers.get("content-type") !== "application/octet-stream") {
      await response.body?.cancel();
      throw new Error("Unexpected avatar content type");
    }
    return this.readBounded(response, 8 * 1024 * 1024);
  }
  /** Update the signed-in account’s profile picture (admin). Never replay a missing acknowledgement. */
  async setOwnAvatar(accountId: string, input: { jpeg: string; png?: never } | { png: string; jpeg?: never }): Promise<{ accepted: true }> {
    const result = await this.request<{ accepted: boolean }>(
      `v1/accounts/${id(accountId)}/profile/avatar`,
      {
        method: "POST",
        body: JSON.stringify(input),
      },
      this.mediaTimeoutMs,
    );
    if (result?.accepted !== true) throw new Error("Avatar update unconfirmed");
    return { accepted: true };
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
  /** Get a saved image message at the requested quality. This reads saved bytes and never starts a download. */
  messageImage(
    accountId: string,
    messageId: string,
    options: { quality?: NativeImageQuality; maxBytes?: number; signal?: AbortSignal } = {},
  ): Promise<NativeBinaryContent> {
    const { quality, maxBytes = 128 * 1024 * 1024, signal } = options;
    if (quality !== undefined && !["best", "original", "standard", "thumbnail"].includes(quality)) throw new Error("Invalid image quality");
    const query = quality === undefined ? "" : `?quality=${quality}`;
    return this.binaryContent(`v1/accounts/${id(accountId)}/messages/${id(messageId)}/image${query}`, ["image/"], maxBytes, signal);
  }
  /** Read a bounded binary response whose media type starts with one of `types`. */
  protected async binaryContent(
    path: string,
    types: string[],
    maxBytes: number,
    signal?: AbortSignal,
    headers?: Record<string, string>,
  ): Promise<NativeBinaryContent> {
    if (!Number.isInteger(maxBytes) || maxBytes < 1) throw new Error("Invalid content bound");
    const response = await this.response(path, { signal, headers }, false, this.mediaTimeoutMs);
    const contentType = response.headers.get("content-type") ?? "";
    if (!types.some((type) => contentType.startsWith(type))) {
      await response.body?.cancel();
      throw new Error(`Native API returned ${contentType || "no media type"}, not ${types.join(" or ")}`);
    }
    return { bytes: await this.readBounded(response, maxBytes), contentType };
  }
}
