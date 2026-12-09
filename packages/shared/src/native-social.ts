import type {
  Moment,
  MomentDeletion,
  MomentMediaQuery,
  MomentPage,
  MomentPostJob,
  MomentPostRequest,
  MomentQuery,
  MomentsQuery,
  NativeContactLabelList,
  NativeOperation,
} from "./native.generated.js";
import type { NativeBinaryContent } from "./native-images.ts";
import { NativeImageMethods } from "./native-images.ts";
import { id } from "./native-transport.ts";

/** Contact labels (tags) and Moments. */
export class NativeSocialMethods extends NativeImageMethods {
  /** List the account's contact labels as saved in the profile, without asking WeChat. */
  contactLabels(accountId: string, signal?: AbortSignal): Promise<NativeContactLabelList> {
    return this.request(`v1/accounts/${id(accountId)}/contact-labels`, { signal });
  }
  /** Fetch the account's contact labels from WeChat and save them in the profile. Poll the returned operation. */
  refreshContactLabels(accountId: string): Promise<NativeOperation> {
    return this.request(`v1/accounts/${id(accountId)}/contact-labels/refresh`, { method: "POST", body: "{}" });
  }
  /**
   * Create a contact label, or return the label that already has the name. The finished operation's
   * result carries the label's ID and name, and `reused` when it already existed. Retrying is safe.
   */
  createContactLabel(accountId: string, name: string): Promise<NativeOperation> {
    return this.request(`v1/accounts/${id(accountId)}/contact-labels`, { method: "POST", body: JSON.stringify({ name }) });
  }
  /** Rename a contact label. Renaming it to its current name sends nothing. */
  renameContactLabel(accountId: string, labelId: number, name: string): Promise<NativeOperation> {
    return this.request(`v1/accounts/${id(accountId)}/contact-labels/${labelPath(labelId)}`, { method: "PATCH", body: JSON.stringify({ name }) });
  }
  /** Delete a contact label. It no longer shows on any contact. A label that is already gone fails with `contact_label_not_found`. */
  deleteContactLabel(accountId: string, labelId: number): Promise<NativeOperation> {
    return this.request(`v1/accounts/${id(accountId)}/contact-labels/${labelPath(labelId)}`, { method: "DELETE" });
  }
  /** List the Moments feed, or one person's album, newest first. The first page is read from WeChat and stored in the profile. */
  moments(accountId: string, query: MomentsQuery = {}, signal?: AbortSignal): Promise<MomentPage> {
    const params = new URLSearchParams();
    for (const [key, value] of Object.entries(query)) if (value !== undefined) params.set(key, String(value));
    return this.request(`v1/accounts/${id(accountId)}/moments${params.size ? `?${params}` : ""}`, { signal });
  }
  /** Read one post from the profile, or from WeChat when it is not stored or `refresh` is set. */
  moment(accountId: string, postId: string, options: MomentQuery & { signal?: AbortSignal } = {}): Promise<Moment> {
    const query = options.refresh ? "?refresh=true" : "";
    return this.request(`v1/accounts/${id(accountId)}/moments/${id(postId)}${query}`, { signal: options.signal });
  }
  /**
   * Read a post's photo or video (`full`, the default) or its thumbnail (`thumb`, a video's cover). The daemon
   * downloads and caches the file in the profile when it is not cached yet. `index` counts the post's media from 0.
   */
  momentMediaContent(
    accountId: string,
    postId: string,
    index: number,
    options: MomentMediaQuery & { maxBytes?: number; signal?: AbortSignal } = {},
  ): Promise<NativeBinaryContent> {
    const { variant, maxBytes = 128 * 1024 * 1024, signal } = options;
    if (!Number.isInteger(index) || index < 0) throw new Error("Invalid Moments media index");
    if (variant !== undefined && variant !== "thumb" && variant !== "full") throw new Error("Invalid Moments media variant");
    const path = `v1/accounts/${id(accountId)}/moments/${id(postId)}/media/${index}/content${variant ? `?variant=${variant}` : ""}`;
    return this.binaryContent(path, ["image/", "video/"], maxBytes, signal);
  }
  /**
   * Publish a post. It runs as a job: poll it with `operation()`. Retry with the same `idempotencyKey` and request
   * to get the same job; the daemon never sends a post twice, and a post whose outcome is unknown ends as
   * `needs_review`.
   */
  postMoment(accountId: string, request: MomentPostRequest, idempotencyKey: string): Promise<MomentPostJob> {
    // As the daemon checks it: 1 to 200 printable ASCII characters or spaces.
    if (typeof idempotencyKey !== "string" || !/^[\x20-\x7e]{1,200}$/.test(idempotencyKey)) throw new Error("An idempotency key is required");
    return this.request(`v1/accounts/${id(accountId)}/moments`, {
      method: "POST",
      headers: { "Idempotency-Key": idempotencyKey },
      body: JSON.stringify(request),
    });
  }
  /** Delete one of the account's own posts. Deleting it again leaves it deleted. */
  deleteMoment(accountId: string, postId: string): Promise<MomentDeletion> {
    return this.request(`v1/accounts/${id(accountId)}/moments/${id(postId)}`, { method: "DELETE" });
  }
}

function labelPath(labelId: number): string {
  if (!Number.isInteger(labelId) || labelId < 0 || labelId > 0xffffffff) throw new Error("Invalid contact label ID");
  return String(labelId);
}
