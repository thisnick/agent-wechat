import type {
  FollowOfficialAccountRequest,
  MessageArticle,
  MessageTranscript,
  MiniProgram,
  Moment,
  MomentCommentBody,
  MomentCommentOperation,
  MomentDeletion,
  MomentFeedRead,
  MomentFeedReadRequest,
  MomentMediaQuery,
  MomentMediaVariant,
  MomentNoticePage,
  MomentNoticesQuery,
  MomentNoticesRead,
  MomentPage,
  MomentPostJob,
  MomentPostRequest,
  MomentQuery,
  MomentsQuery,
  MomentsStatus,
  MomentUpdate,
  NativeContactLabelList,
  NativeOperation,
  MessageReminder,
  MessageReminderList,
  MessageReminderRemoval,
  MessageReminderRequest,
  MessageTranslation,
  MessageTranslationRemoval,
  OfficialAccount,
  OfficialAccountFeed,
  OfficialAccountFeedQuery,
  OfficialAccountList,
  OfficialAccountMenu,
  OfficialAccountMenuClickRequest,
  OfficialAccountNotices,
  OfficialAccountSearchRequest,
  OfficialAccountSearchResult,
  OfficialAccountStarRequest,
  OfficialAccountsQuery,
  RedPacketOpenResult,
  RedPacketQuery,
  RedPacketView,
} from "./native.generated.js";
import { NATIVE_MAX_SOURCE_BYTES } from "./native.generated.ts";
import type { NativeBinaryContent } from "./native-images.ts";
import { NativeImageMethods } from "./native-images.ts";
import { id } from "./native-transport.ts";

/** How long an article read may take: up to four page loads, each authorized by WeChat first. */
const ARTICLE_TIMEOUT_MS = 180_000;
const TRANSLATION_TIMEOUT_MS = 120_000;
/** How long a red packet open may take across receive, open and detail/reconcile round trips. */
const RED_PACKET_OPEN_TIMEOUT_MS = 400_000;
/** How long a transcription may take: a download, then up to a minute of waiting for the text. */
const TRANSCRIBE_TIMEOUT_MS = 180_000;
/** How long a Mini Program package may take: two WeChat requests, then a download of up to 32 MiB. */
const MINI_PROGRAM_PACKAGE_TIMEOUT_MS = 240_000;
const MINI_PROGRAM_PACKAGE_MAX_BYTES = 32 * 1024 * 1024;

/** Contact labels (tags), Moments, Official Account articles and Mini Program lookups. */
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
  /**
   * List the Moments feed, or one person's album, newest first, or search saved posts locally in
   * `sns.db` with `search` without contacting WeChat. Without `search`, the first page is read
   * from WeChat and stored in the profile.
   */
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
    options: MomentMediaQuery & { maxBytes?: number; range?: string; signal?: AbortSignal } = {},
  ): Promise<NativeBinaryContent> {
    const { variant, maxBytes = NATIVE_MAX_SOURCE_BYTES, range, signal } = options;
    if (!Number.isInteger(index) || index < 0) throw new Error("Invalid Moments media index");
    if (variant !== undefined && variant !== "thumb" && variant !== "full") throw new Error("Invalid Moments media variant");
    if (range !== undefined && /[\r\n]/.test(range)) throw new Error("Invalid Range header");
    const path = `v1/accounts/${id(accountId)}/moments/${id(postId)}/media/${index}/content${variant ? `?variant=${variant}` : ""}`;
    return this.binaryContent(path, ["image/", "video/"], maxBytes, signal, range ? { Range: range } : undefined);
  }
  /**
   * Publish a post: text, photos, a video, or a shared link, article, Channels post or live stream, LiteApp page or
   * Favorites note. It runs as a job: poll it with `operation()`. The daemon sends a post once, and a post whose
   * outcome is unknown ends as `needs_review`. `idempotencyKey` is optional: retrying with the same key and request
   * returns the same job; without a key, each call starts a separate post job.
   */
  postMoment(accountId: string, request: MomentPostRequest, idempotencyKey?: string): Promise<MomentPostJob> {
    // As the daemon checks it: 1 to 200 printable ASCII characters or spaces.
    if (idempotencyKey != null && !/^[\x20-\x7e]{1,200}$/.test(idempotencyKey)) throw new Error("Invalid Moments post idempotency key");
    return this.request(`v1/accounts/${id(accountId)}/moments`, {
      method: "POST",
      headers: idempotencyKey != null ? { "Idempotency-Key": idempotencyKey } : undefined,
      body: JSON.stringify(request),
    });
  }
  /** Delete one of the account's own posts. Deleting it again leaves it deleted. */
  deleteMoment(accountId: string, postId: string): Promise<MomentDeletion> {
    return this.request(`v1/accounts/${id(accountId)}/moments/${id(postId)}`, { method: "DELETE" });
  }
  /** Pin this account's own Moments post to the top of its album, or take its pin away. Returns the post; repeating it leaves the same state. */
  setMomentPinned(accountId: string, postId: string, pinned: boolean): Promise<Moment> {
    const body: MomentUpdate = { pinned };
    return this.request(`v1/accounts/${id(accountId)}/moments/${id(postId)}`, { method: "PATCH", body: JSON.stringify(body) });
  }
  /** Read the local Moments feed indicator and unread interaction notice count from sns.db without querying WeChat. */
  momentsStatus(accountId: string, signal?: AbortSignal): Promise<MomentsStatus> {
    return this.request(`v1/accounts/${id(accountId)}/moments/status`, { signal });
  }
  /** Mark the stored Moments feed indicator read locally in the profile. Repeating it is safe. */
  markMomentsRead(accountId: string, request?: MomentFeedReadRequest, signal?: AbortSignal): Promise<MomentFeedRead> {
    return this.request(`v1/accounts/${id(accountId)}/moments/read`, {
      method: "POST",
      body: request !== undefined ? JSON.stringify(request) : undefined,
      signal,
    });
  }
  /**
   * List the likes, comments, replies and mentions on this account's posts and comments that the Moments sync
   * stored in the profile, newest first. Pass the previous page's `next` as `before` for the next page.
   */
  momentNotices(accountId: string, query: MomentNoticesQuery = {}, signal?: AbortSignal): Promise<MomentNoticePage> {
    const params = new URLSearchParams();
    for (const [key, value] of Object.entries(query)) if (value !== undefined) params.set(key, String(value));
    return this.request(`v1/accounts/${id(accountId)}/moment-notices${params.size ? `?${params}` : ""}`, { signal });
  }
  /**
   * Mark all unread Moments notices read in the profile and notify other devices when the profile holds at least one
   * notice. Repeating it is safe.
   */
  markMomentNoticesRead(accountId: string, signal?: AbortSignal): Promise<MomentNoticesRead> {
    return this.request(`v1/accounts/${id(accountId)}/moment-notices/read`, { method: "POST", signal });
  }
  /** Like a post and return it. Repeating it is safe. */
  likeMoment(accountId: string, postId: string): Promise<Moment> {
    return this.request(`v1/accounts/${id(accountId)}/moments/${id(postId)}/like`, { method: "PUT" });
  }
  /** Take this account's like of a post back and return the post. Repeating it is safe. */
  unlikeMoment(accountId: string, postId: string): Promise<Moment> {
    return this.request(`v1/accounts/${id(accountId)}/moments/${id(postId)}/like`, { method: "DELETE" });
  }
  /**
   * Comment on a post, or reply to one of its comments with `replyTo`. The comment is sent once; poll the returned
   * operation. When WeChat may have the comment but the outcome is unknown it stops at `needs_review` and is never sent
   * again. `idempotencyKey` is optional: retrying with the same key returns the same operation for 7 days, when the
   * operation and its key are removed; without a key, or with one reused after that, a retry may post the comment twice.
   */
  commentMoment(accountId: string, postId: string, body: MomentCommentBody, idempotencyKey?: string): Promise<MomentCommentOperation> {
    if (idempotencyKey != null && (!idempotencyKey || idempotencyKey.length > 200 || /[\r\n]/.test(idempotencyKey)))
      throw new Error("Invalid comment idempotency key");
    return this.request(`v1/accounts/${id(accountId)}/moments/${id(postId)}/comments`, {
      method: "POST",
      body: JSON.stringify(body),
      headers: idempotencyKey ? { "Idempotency-Key": idempotencyKey } : undefined,
    });
  }
  /** Delete one of this account's comments on a post and return the post. Repeating it is safe. */
  deleteMomentComment(accountId: string, postId: string, commentId: string): Promise<Moment> {
    return this.request(`v1/accounts/${id(accountId)}/moments/${id(postId)}/comments/${id(commentId)}`, { method: "DELETE" });
  }
  /**
   * Read the Official Account article a saved message links to, as Markdown and optional structured
   * `media` metadata. Pass `{ item }` (zero-based, default `0`) to read a secondary article from a
   * multi-article Official Account push. The daemon fetches the page with the account's web session
   * and stores nothing. A message without an `mp.weixin.qq.com` link fails with
   * `article_link_required`; an out-of-range `item` fails with `article_item_not_found`; a page
   * that cannot be read fails with `article_unavailable` (with a factual `reason` and, for non-200
   * HTTP responses, `upstreamStatus`), or with `article_blocked` when WeChat shows its blocked-page
   * notice instead.
   */
  messageArticle(accountId: string, messageId: string, options?: AbortSignal | { item?: number; signal?: AbortSignal }): Promise<MessageArticle> {
    const opts = options instanceof AbortSignal ? { signal: options } : (options ?? {});
    if (opts.item !== undefined && (!Number.isInteger(opts.item) || opts.item < 0 || opts.item > 0xffffffff)) {
      throw new Error("Invalid article item index");
    }
    const query = opts.item !== undefined ? `?item=${opts.item}` : "";
    return this.readArticle(`v1/accounts/${id(accountId)}/messages/${id(messageId)}/article${query}`, opts.signal);
  }
  /** List followed Official Accounts from the saved profile, with optional kind, star and search filters. */
  officialAccounts(accountId: string, query: OfficialAccountsQuery = {}, signal?: AbortSignal): Promise<OfficialAccountList> {
    const params = new URLSearchParams();
    for (const [key, value] of Object.entries(query)) if (value !== undefined) params.set(key, String(value));
    return this.request(`v1/accounts/${id(accountId)}/official-accounts${params.size ? `?${params}` : ""}`, { signal });
  }
  /** Show one followed Official Account's profile, flags and menu summary from the saved profile. */
  officialAccount(accountId: string, officialAccountId: string, signal?: AbortSignal): Promise<OfficialAccount> {
    return this.request(`v1/accounts/${id(accountId)}/official-accounts/${id(officialAccountId)}`, { signal });
  }
  /** Fetch the latest public attributes and menu metadata for one Official Account from WeChat and update the saved profile. */
  refreshOfficialAccount(accountId: string, officialAccountId: string, signal?: AbortSignal): Promise<OfficialAccount> {
    return this.request(`v1/accounts/${id(accountId)}/official-accounts/${id(officialAccountId)}/refresh`, { method: "POST", signal });
  }
  /**
   * Read saved Official Account article pushes in newest-first order, expanding every article item in multi-article
   * pushes, or filtering locally to matching articles while preserving each item's original `index` when `search` is set.
   */
  officialAccountsFeed(accountId: string, query: OfficialAccountFeedQuery = {}, signal?: AbortSignal): Promise<OfficialAccountFeed> {
    const params = new URLSearchParams();
    for (const [key, value] of Object.entries(query)) if (value !== undefined) params.set(key, String(value));
    return this.request(`v1/accounts/${id(accountId)}/official-accounts/feed${params.size ? `?${params}` : ""}`, { signal });
  }
  /** Look up one Official Account by exact public WeChat ID or alias and return a session-bound follow handle. */
  searchOfficialAccounts(accountId: string, query: string, signal?: AbortSignal): Promise<OfficialAccountSearchResult> {
    const body: OfficialAccountSearchRequest = { query };
    return this.request(`v1/accounts/${id(accountId)}/official-accounts/search`, {
      method: "POST",
      body: JSON.stringify(body),
      signal,
    });
  }
  /**
   * Follow an Official Account using either an opaque search `targetRef` or a direct Official Account username (`gh_…`).
   * Requires a stable `idempotencyKey`; poll the returned operation until it completes.
   */
  followOfficialAccount(accountId: string, input: FollowOfficialAccountRequest, idempotencyKey: string, signal?: AbortSignal): Promise<NativeOperation> {
    if (!/^[\x20-\x7e]{1,200}$/.test(idempotencyKey)) throw new Error("Invalid Official Account follow idempotency key");
    return this.request(`v1/accounts/${id(accountId)}/official-accounts`, {
      method: "POST",
      headers: { "Idempotency-Key": idempotencyKey },
      body: JSON.stringify(input),
      signal,
    });
  }
  /** Unfollow a saved Official Account while retaining its local chat history. Poll the returned operation. */
  unfollowOfficialAccount(accountId: string, officialAccountId: string, signal?: AbortSignal): Promise<NativeOperation> {
    return this.request(`v1/accounts/${id(accountId)}/official-accounts/${id(officialAccountId)}`, {
      method: "DELETE",
      signal,
    });
  }
  /** Star or unstar a followed Official Account. Repeating the request leaves the same state. Poll the returned operation. */
  setOfficialAccountStarred(accountId: string, officialAccountId: string, starred: boolean, signal?: AbortSignal): Promise<NativeOperation> {
    const body: OfficialAccountStarRequest = { starred };
    return this.request(`v1/accounts/${id(accountId)}/official-accounts/${id(officialAccountId)}/star`, {
      method: "PUT",
      body: JSON.stringify(body),
      signal,
    });
  }
  /** Read the parsed custom menu tree for one saved Official Account from the profile. */
  officialAccountMenu(accountId: string, officialAccountId: string, signal?: AbortSignal): Promise<OfficialAccountMenu> {
    return this.request(`v1/accounts/${id(accountId)}/official-accounts/${id(officialAccountId)}/menu`, { signal });
  }
  /** Trigger one custom menu click button on a followed Official Account. Requires an idempotency key; poll the returned operation. */
  clickOfficialAccountMenu(
    accountId: string,
    officialAccountId: string,
    input: OfficialAccountMenuClickRequest,
    idempotencyKey: string,
    signal?: AbortSignal,
  ): Promise<NativeOperation> {
    if (!/^[\x20-\x7e]{1,200}$/.test(idempotencyKey)) throw new Error("Invalid Official Account menu click idempotency key");
    return this.request(`v1/accounts/${id(accountId)}/official-accounts/${id(officialAccountId)}/menu-clicks`, {
      method: "POST",
      headers: { "Idempotency-Key": idempotencyKey },
      body: JSON.stringify(input),
      signal,
    });
  }
  /** Read live subscribe-message notification settings for one saved Official Account (read-only). */
  officialAccountNotices(accountId: string, officialAccountId: string, signal?: AbortSignal): Promise<OfficialAccountNotices> {
    return this.request(`v1/accounts/${id(accountId)}/official-accounts/${id(officialAccountId)}/notices`, { signal });
  }
  /**
   * Read the Official Account article a saved link favorite points to, as Markdown and optional
   * structured `media` metadata. The daemon fetches the page with the account's web session and
   * stores nothing. A favorite without an `mp.weixin.qq.com` link fails with
   * `article_link_required`; a page that cannot be read fails with `article_unavailable` (with a
   * factual `reason` and, for non-200 HTTP responses, `upstreamStatus`),
   * or with `article_blocked` when WeChat shows its blocked-page notice instead.
   */
  favoriteArticle(accountId: string, favoriteId: number, signal?: AbortSignal): Promise<MessageArticle> {
    return this.readArticle(`v1/accounts/${id(accountId)}/favorites/${favoritePath(favoriteId)}/article`, signal);
  }
  /**
   * Read the Official Account article a stored Moments post links to, as Markdown and optional
   * structured `media` metadata. The daemon fetches the page with the account's web session and
   * stores nothing. A post without an `mp.weixin.qq.com` link fails with `article_link_required`;
   * a page that cannot be read fails with `article_unavailable` (with a factual `reason` and, for
   * non-200 HTTP responses, `upstreamStatus`),
   * or with `article_blocked` when WeChat shows its blocked-page notice instead.
   */
  momentArticle(accountId: string, momentId: string, signal?: AbortSignal): Promise<MessageArticle> {
    return this.readArticle(`v1/accounts/${id(accountId)}/moments/${id(momentId)}/article`, signal);
  }
  /**
   * Read a Channels favorite's video (`full`, the default) or cover image (`thumb`).
   */
  favoriteChannelsMediaContent(
    accountId: string,
    favoriteId: number,
    variant?: MomentMediaVariant,
    signal?: AbortSignal,
  ): Promise<{ bytes: Uint8Array; contentType: string | null }> {
    if (variant !== undefined && variant !== "thumb" && variant !== "full") throw new Error("Invalid Channels media variant");
    const path = `v1/accounts/${id(accountId)}/favorites/${favoritePath(favoriteId)}/channels/content${variant ? `?variant=${variant}` : ""}`;
    return this.binaryContent(path, ["image/", "video/"], NATIVE_MAX_SOURCE_BYTES, signal);
  }
  protected async readArticle(path: string, signal?: AbortSignal): Promise<MessageArticle> {
    // The daemon asks WeChat and fetches the page once per redirect, so this can outlast an ordinary request.
    const response = await this.response(path, { signal }, false, Math.max(this.timeoutMs, ARTICLE_TIMEOUT_MS));
    return JSON.parse(new TextDecoder().decode(await this.readBounded(response))) as MessageArticle;
  }
  /** Ask WeChat for the message reminders that haven't fired yet, set from any device, soonest first. */
  messageReminders(accountId: string, signal?: AbortSignal): Promise<MessageReminderList> {
    return this.request(`v1/accounts/${id(accountId)}/message-reminders`, { signal });
  }
  /**
   * Set a reminder for a saved message, more than five minutes ahead. Only this account sees it. Each call
   * sets another reminder, so after `reminder_uncertain`, a timeout, or a `request_failed` with a 5xx
   * status (a proxy that gave up waiting) call `messageReminders` before trying again. A message WeChat
   * offers no reminder for fails with `reminder_message_unsupported`.
   */
  addMessageReminder(accountId: string, input: MessageReminderRequest, signal?: AbortSignal): Promise<MessageReminder> {
    return this.request(`v1/accounts/${id(accountId)}/message-reminders`, {
      method: "POST",
      body: JSON.stringify(input),
      signal,
    });
  }
  /** Remove one message reminder by its ID. */
  removeMessageReminder(accountId: string, reminderId: string, signal?: AbortSignal): Promise<MessageReminderRemoval> {
    return this.request(`v1/accounts/${id(accountId)}/message-reminders/${id(reminderId)}`, { method: "DELETE", signal });
  }
  /**
   * Translate a text message, the reply text of a quote, or the saved transcript of a voice note
   * with WeChat's own translation. `to` is one of the languages WeChat
   * translates to, such as `en`, `zh_CN` or `ja`; another fails with `invalid_translation_language`.
   * The translation is saved with the message in place of the one it had, and one already saved in
   * that language is returned without asking WeChat. `provider` says who made it: accept values you
   * don't know. A text already in that language fails with `translation_not_needed`, a voice note
   * without a transcript with `voice_transcript_required`, a message without text to translate with
   * `translation_text_required`, one over 16 KiB with `translation_text_too_long`, and one WeChat
   * didn't translate with `translation_failed`.
   */
  async translateMessage(accountId: string, messageId: string, to: string, signal?: AbortSignal): Promise<MessageTranslation> {
    // The daemon may ask WeChat twice, so this can outlast an ordinary request.
    const response = await this.response(
      `v1/accounts/${id(accountId)}/messages/${id(messageId)}/translation`,
      { method: "POST", body: JSON.stringify({ to }), signal },
      false,
      Math.max(this.timeoutMs, TRANSLATION_TIMEOUT_MS),
    );
    return JSON.parse(new TextDecoder().decode(await this.readBounded(response))) as MessageTranslation;
  }
  /** Remove the translation saved with a message. Removing none is no error. */
  clearMessageTranslation(accountId: string, messageId: string): Promise<MessageTranslationRemoval> {
    return this.request(`v1/accounts/${id(accountId)}/messages/${id(messageId)}/translation`, { method: "DELETE" });
  }
  /**
   * Turn a voice note into text with WeChat's own transcription. The daemon downloads the note if
   * needed, sends its audio to WeChat and saves the text with the message; a text that is already
   * saved is returned without asking WeChat. `provider` says who made it: accept values you don't
   * know. The `status` is `failed`, with an empty text, when no speech was heard. Another kind of
   * message fails with `voice_message_required`, a refusal with `voice_transcription_failed`, and
   * no text within a minute with `voice_transcription_timeout`.
   */
  async transcribeMessage(accountId: string, messageId: string, signal?: AbortSignal): Promise<MessageTranscript> {
    const path = `v1/accounts/${id(accountId)}/messages/${id(messageId)}/transcript`;
    const response = await this.response(path, { method: "POST", signal }, false, Math.max(this.timeoutMs, TRANSCRIBE_TIMEOUT_MS));
    return JSON.parse(new TextDecoder().decode(await this.readBounded(response, 1024 * 1024))) as MessageTranscript;
  }
  /**
   * Look up a Mini Program by its public AppID. The daemon asks WeChat each time and stores
   * nothing; the program isn't opened. `release` is absent when nothing is released.
   */
  miniProgram(accountId: string, appId: string, signal?: AbortSignal): Promise<MiniProgram> {
    return this.request(`v1/accounts/${id(accountId)}/mini-programs/${id(appId)}`, { signal });
  }
  /**
   * Download the whole package (`.wxapkg`) of a Mini Program's released `version`, checked against
   * WeChat's MD5. Its contents are untrusted. If another version was released since you read
   * `version` from {@link miniProgram}, it fails with `mini_program_package_changed`.
   */
  async miniProgramPackage(accountId: string, appId: string, version: number, signal?: AbortSignal): Promise<Uint8Array> {
    if (!Number.isInteger(version) || version <= 0 || version > 0xffffffff) throw new Error("Invalid Mini Program version");
    const path = `v1/accounts/${id(accountId)}/mini-programs/${id(appId)}/packages/${version}/whole`;
    const response = await this.response(path, { signal }, false, Math.max(this.timeoutMs, MINI_PROGRAM_PACKAGE_TIMEOUT_MS));
    return this.readBounded(response, MINI_PROGRAM_PACKAGE_MAX_BYTES);
  }
  /**
   * Inspect an ordinary red packet's cover status (`receivewxhb`) or receipt details (`qrydetailwxhb`)
   * without opening it. Moves no money and updates the official profile's red-packet status.
   */
  async redPacket(accountId: string, messageId: string, query: RedPacketQuery = {}, signal?: AbortSignal): Promise<RedPacketView> {
    const params = new URLSearchParams();
    if (query.detail) params.set("detail", "true");
    if (query.offset !== undefined) params.set("offset", String(query.offset));
    if (query.beforeTimestamp !== undefined) params.set("beforeTimestamp", query.beforeTimestamp);
    if (query.limit !== undefined) params.set("limit", String(query.limit));
    const path = `v1/accounts/${id(accountId)}/messages/${id(messageId)}/red-packet${params.size ? `?${params}` : ""}`;
    const response = await this.response(path, { signal }, false, Math.max(this.timeoutMs, ARTICLE_TIMEOUT_MS));
    return JSON.parse(new TextDecoder().decode(await this.readBounded(response, 2 * 1024 * 1024))) as RedPacketView;
  }
  /**
   * Open an eligible ordinary red packet. The daemon inspects it first (`receivewxhb`), sends `openwxhb`
   * at most once when openable, updates the official profile's red-packet status, and reports how it ended.
   * Calling it again is safe: it checks the red packet first.
   */
  async openRedPacket(accountId: string, messageId: string, signal?: AbortSignal): Promise<RedPacketOpenResult> {
    const path = `v1/accounts/${id(accountId)}/messages/${id(messageId)}/red-packet/open`;
    const response = await this.response(path, { method: "POST", signal }, false, Math.max(this.timeoutMs, RED_PACKET_OPEN_TIMEOUT_MS));
    return JSON.parse(new TextDecoder().decode(await this.readBounded(response, 2 * 1024 * 1024))) as RedPacketOpenResult;
  }
}

function labelPath(labelId: number): string {
  if (!Number.isInteger(labelId) || labelId < 0 || labelId > 0xffffffff) throw new Error("Invalid contact label ID");
  return String(labelId);
}

function favoritePath(favoriteId: number): string {
  if (!Number.isInteger(favoriteId) || favoriteId <= 0 || favoriteId > 0xffffffff) throw new Error("Invalid favorite ID");
  return String(favoriteId);
}
