// Generated from wechat-api/src/contracts.rs. Do not edit.
export const NATIVE_MAX_SOURCE_BYTES = 536870912 as const;
export const NATIVE_MAX_ORDINARY_SOURCE_BYTES = 26214383 as const;
export const NATIVE_MAX_VIDEO_SOURCE_BYTES = 536870912 as const;
export type StickerPreparationRequest = {
/**
 * ID returned by the existing upload endpoint.
 */
sourceId: string,
/**
 * Shrink proportionally to fit within the 1024-pixel sticker edge limit when
 * the source is larger. Without it, a larger image or GIF is refused;
 * smaller sources keep their size and encoding.
 */
fit: boolean,
/**
 * Shrink proportionally so the longest edge is at most this many pixels
 * (16 to 1024). Never enlarges. For video it replaces the 240-pixel default.
 */
maxEdge: number | null,
/**
 * Frame rate for a sticker made from video (1 to 30, default 10). Image and
 * GIF sources keep their own timing and refuse this option.
 */
fps: number | null,
/**
 * Optional explicit segment, in milliseconds. Omission preserves the source duration.
 */
trim: StickerPreparationTrim | null, };
export type StickerPreparationTrim = {
/**
 * Start of the retained segment in milliseconds.
 */
startMs: number,
/**
 * Duration of the retained segment in milliseconds, greater than zero.
 */
durationMs: number, };
export type PreparedSticker = {
/**
 * Preparation job ID; use it instead of resubmitting preparation.
 */
id: string,
/**
 * Uploaded source identity, retained while the operation needs it.
 */
sourceId: string,
/**
 * Verified original PNG or GIF output, available through the normal media endpoint.
 */
original: MediaAsset,
/**
 * Representative PNG suitable for model vision input.
 */
preview: MediaAsset,
/**
 * PNG of sampled displayed frames; does not imply video playback by the model.
 */
contactSheet: MediaAsset,
/**
 * Prepared output width in pixels.
 */
width: number,
/**
 * Prepared output height in pixels.
 */
height: number,
/**
 * Sum of retained frame delays in milliseconds, zero for a static PNG.
 */
durationMs: number,
/**
 * Applied transformations, empty when original PNG or GIF bytes were retained.
 */
transformations: Array<string>,
/**
 * Advisories about the prepared output; empty when none apply.
 */
warnings: Array<string>,
/**
 * Local preparation expiry as Unix seconds; this is not a WeChat CDN expiry.
 */
expiresAt: number, };
export type CustomSticker = {
/**
 * Official content identity.
 */
id: string,
/**
 * Optional official caption, not an editable local label.
 */
caption: string | null,
/**
 * Verified original and visual preview references when the individual item is read.
 */
original: MediaAsset | null, };
export type CustomStickerList = {
/**
 * Items in picker order.
 */
items: Array<CustomSticker>,
/**
 * Ordered-identity digest, returned as the HTTP entity tag.
 */
revision: string,
/**
 * Origin of the observation, currently `profile`.
 */
freshness: string, };
export type StickerCollection = {
/**
 * Stable picker identity, `saved` or a pack-prefixed identity.
 */
id: string,
/**
 * `saved` or `pack`.
 */
kind: string,
/**
 * Official display name; clients localize the Saved label themselves.
 */
title: string,
/**
 * Product identity for an added official pack.
 */
packId: string | null, };
export type StickerCollections = {
/**
 * Saved followed by canonical added packs.
 */
items: Array<StickerCollection>, };
export type StickerPack = {
/**
 * Official product identity.
 */
id: string,
/**
 * Official name, falling back to identity when absent locally.
 */
name: string,
/**
 * Optional official display description.
 */
description: string | null,
/**
 * `added` or `not_added`, derived from the canonical account profile.
 */
membership: string,
/**
 * Media readiness; `unverified` does not mean that cached bytes are missing.
 */
contentReadiness: string,
/**
 * Whether this remote observation is in the validated eligible-free class.
 * Null means eligibility has not been established by this view.
 */
eligible: boolean | null,
/**
 * Item count when a complete detail read supplied it.
 */
stickerCount: number | null,
/**
 * Authenticated icon media reference, when indexed.
 */
icon: MediaAsset | null,
/**
 * Authenticated cover media reference, when indexed.
 */
cover: MediaAsset | null, };
export type StickerPackList = {
/**
 * Pack metadata in the view's order.
 */
items: Array<StickerPack>,
/**
 * Opaque continuation for the available feed; null when complete.
 */
nextCursor: string | null,
/**
 * `available_feed` or `account_added`; neither claims a global inventory.
 */
coverage: string, };
export type StickerPackSticker = {
/**
 * Original content identity.
 */
id: string,
/**
 * Product identity.
 */
packId: string,
/**
 * One-based pack ordinal.
 */
ordinal: number,
/**
 * Caption selected by exact requested locale then literal default fallback.
 */
caption: string | null,
/**
 * All supplied official locale/text pairs.
 */
captions: Array<[string, string]>,
/**
 * Verified original metadata and authenticated media reference, when indexed.
 */
original: MediaAsset | null,
/**
 * Thumbnail metadata and authenticated media reference, when indexed.
 */
thumbnail: MediaAsset | null, };
export type StickerPackStickers = {
/**
 * Product identity.
 */
packId: string,
/**
 * Ordered pack contents.
 */
items: Array<StickerPackSticker>, };
export type CustomStickerSource = { "kind": "prepared",
/**
 * ID of a completed, unexpired preparation.
 */
preparationId: string, } | { "kind": "message",
/**
 * Existing message identity in this account.
 */
messageId: string,
/**
 * Original sticker asset belonging to that message.
 */
assetId: string, };
export type AddCustomStickerRequest = {
/**
 * Owned source, validated before the asynchronous operation is admitted.
 */
source: CustomStickerSource, };
export type CustomStickerPosition = {
/**
 * Place immediately after this identity; null places the item first.
 */
afterId: string | null, };
export type MoveCustomStickerRequest = {
/**
 * Requested relative placement.
 */
position: CustomStickerPosition, };
export type StickerDownloadRequest = {
/**
 * Advertised pack icon, cover or thumbnail asset. Exclusive of pack/item IDs.
 */
assetId?: string,
/**
 * Stable item identity. Required for Saved; optional for an entire pack.
 */
stickerId?: string,
/**
 * Product identity for one official pack. Omit for a Saved original.
 */
packId?: string, };
export type StickerSendKind = "sticker";
export type StickerSendSource = { "kind": "saved",
/**
 * Stable sticker content identity.
 */
stickerId: string, } | { "kind": "pack",
/**
 * Official product identity.
 */
packId: string,
/**
 * Stable sticker content identity.
 */
stickerId: string, } | { "kind": "prepared",
/**
 * Completed preparation identity.
 */
preparationId: string, };
export type StickerSendRequest = {
/**
 * Must be `sticker`.
 */
kind: StickerSendKind,
/**
 * Intended chat identity.
 */
threadId: string,
/**
 * Stable source selection, revalidated before submission.
 */
source: StickerSendSource,
/**
 * Reply to an earlier saved message in the same chat.
 */
quote?: QuoteSendReference, };
export type GroupNoteSendRequest = { "kind": "group_note",
/**
 * ID of the group.
 */
threadId: string,
/**
 * Group Note to add your entry to. The newest copy with the same note ID is used.
 * Leave out to start a new note.
 */
joinMessageId?: string,
/**
 * Title of a new note. Required when starting one; refused when joining.
 */
title?: string,
/**
 * Example line for entries of a new note. Refused when joining.
 */
format?: string,
/**
 * Additional text shown after the entries of a new note. Refused when joining: the
 * note's existing text is kept.
 */
extra?: string,
/**
 * Your entry. One line.
 */
text: string, };
export type GroupAdministrators = {
/**
 * IDs of the group's administrators. The owner is not listed unless WeChat lists them too.
 */
administratorIds: Array<string>, };
export type GroupJoinApproval = {
/**
 * True when new members need approval, false when they join directly.
 */
required: boolean, };
export type GroupPin = {
/**
 * Pin ID: the pin's number in this group. A later pin has a higher number. Use it to remove
 * the pin.
 */
id: number,
/**
 * ID of the pinned message on this daemon. Null when the daemon has no copy it can
 * read, for example because the message was sent before the account joined.
 */
messageId: string | null,
/**
 * The pinned message's WeChat server ID, an unsigned 64-bit number written in decimal.
 */
serverId: string,
/**
 * The pinned message's WeChat type; 1 is text and 49 is every application message, such as a
 * link or a file.
 */
messageType: number,
/**
 * The text WeChat shows for the pin.
 */
summary: string,
/**
 * ID of the member who sent the message. Null when WeChat doesn't name them.
 */
senderId: string | null,
/**
 * ID of the member who pinned it.
 */
pinnedById: string, };
export type GroupPinList = {
/**
 * One entry for each pinned message. Empty when nothing is pinned.
 */
items: Array<GroupPin>, };
export type GroupPinRequest = {
/**
 * ID of a message in this group's saved history.
 */
messageId: string,
/**
 * A group holds at most five pins. When true, a message pinned in a full group replaces the
 * earliest pin. When false or omitted, that is refused with `group_pin_limit_reached`, whose
 * `pin` is the one that would be replaced.
 */
replaceEarliest?: boolean, };
export type StickerSyncRequest = {
/**
 * Collections to reconcile: `saved`, `added` or `all`.
 */
scope: StickerSyncScope, };
export type StickerSyncScope = "saved" | "added" | "all";
export type FavoriteType = "text" | "image" | "voice" | "video" | "link" | "location" | "music" | "file" | "chat_history" | "sight" | "note" | "mini_program" | "channels" | "other";
export type FavoriteDataType = "text" | "image" | "voice" | "video" | "link" | "location" | "music" | "file" | "sight" | "chat_history" | "mini_program" | "note" | "channels" | "other";
export type FavoriteStatus = "pending" | "complete";
export type FavoriteTagRef = {
/**
 * Tag ID.
 */
id: number,
/**
 * Tag name. Null when the tag itself has not been synced yet.
 */
name: string | null, };
export type FavoriteSource = {
/**
 * ID of the account whose message or post was saved. Null when unknown.
 */
from: string | null,
/**
 * ID of the group it was saved from. Null when it was not saved from a group.
 */
chat: string | null,
/**
 * WeChat's own identifier for the saved message or source. Null when none.
 */
sourceId: string | null, };
export type FavoriteSummary = {
/**
 * Favorite ID. Pass it to `GET /favorites/{id}`.
 */
id: number,
/**
 * What the favorite is.
 */
type: FavoriteType,
/**
 * WeChat's number for the type, also for types this build does not name.
 */
typeCode: number,
/**
 * Title; a link's page title when the favorite has none of its own.
 * Null when there is none or the favorite is pending.
 */
title: string | null,
/**
 * Description or text; a link's page description when the favorite has
 * none of its own. Null when there is none or the favorite is pending.
 */
description: string | null,
/**
 * Whether the favorite has a star. Null when that isn't known: the
 * favorite is still pending, or the official Linux client saved it, which
 * leaves the star out. Null doesn't mean it has no star.
 */
starred: boolean | null,
/**
 * The favorite's tags, in the order WeChat lists them.
 */
tags: Array<FavoriteTagRef>,
/**
 * Where the favorite was saved from.
 */
source: FavoriteSource,
/**
 * When the saved message or item was created, in Unix seconds. Null when unknown.
 */
createdAt: number | null,
/**
 * When the favorite last changed, in Unix seconds.
 */
updatedAt: number,
/**
 * Whether the favorite's details are stored yet.
 */
status: FavoriteStatus, };
export type FavoriteUsage = {
/**
 * Bytes in use.
 */
usedBytes: number,
/**
 * Bytes available in total.
 */
totalBytes: number, };
export type FavoriteList = {
/**
 * Favorites on this page.
 */
items: Array<FavoriteSummary>,
/**
 * Cursor of the next page. Null on the last page.
 */
nextCursor: string | null,
/**
 * Storage usage, once WeChat has reported it since the daemon started. Null before that.
 */
usage: FavoriteUsage | null,
/**
 * Set on `search` responses: `true` when the scan exhausted stored favorites or
 * filled the page with an exact `nextCursor`, `false` when it hit the per-page
 * row scan budget so `nextCursor` continues scanning older rows. Omitted on
 * unfiltered listings.
 */
scanComplete?: boolean,
/**
 * Set on `search` responses: count of stored favorites whose details are still
 * pending from WeChat (`sync_status` 1 has no body yet; `sync_status` 2 awaits
 * refreshed details while its previously stored body remains searchable). Omitted
 * on unfiltered listings.
 */
pendingDetailsCount?: number,
/**
 * Set on `search` responses: whether Favorites has completed at least one sync
 * pass (`fav_sync_key` exists in `favorite.db`). Omitted on unfiltered listings.
 */
synced?: boolean, };
export type FavoriteLink = {
/**
 * The page address. Null when the favorite carries none.
 */
url: string | null,
/**
 * The page title. Null when there is none.
 */
title: string | null,
/**
 * The page description. Null when there is none.
 */
description: string | null, };
export type FavoriteLocation = {
/**
 * Address text. Null when there is none.
 */
label: string | null,
/**
 * Place name. Null when there is none.
 */
poiName: string | null,
/**
 * WGS-84 latitude in degrees. Null when the saved position is missing or incomplete.
 */
latitude: number | null,
/**
 * WGS-84 longitude in degrees. Null when the saved position is missing or incomplete.
 */
longitude: number | null,
/**
 * Latitude exactly as saved: GCJ-02 in mainland China, WGS-84 elsewhere. Null when missing.
 */
wechatLatitude: number | null,
/**
 * Longitude exactly as saved, in the same system as `wechatLatitude`. Null when missing.
 */
wechatLongitude: number | null, };
export type FavoriteDataItem = {
/**
 * WeChat's identifier for this entry (`dataid`). Pass it in an `existing`
 * block when editing a note to keep the attachment, or to the item's media
 * routes to list and download its copies. Null when the entry has none.
 */
dataId: string | null,
/**
 * HTML placeholder identifier (`htmlid`), such as `WeNoteHtmlFile` for a
 * note body or `WeNote_1` for an inline attachment in a note. Null when
 * the entry has none.
 */
htmlId: string | null,
/**
 * What the entry is.
 */
type: FavoriteDataType,
/**
 * WeChat's number for the entry type. Null when the entry has none.
 */
typeCode: number | null,
/**
 * Title, such as a file name. Null when there is none.
 */
title: string | null,
/**
 * Description or text. Null when there is none.
 */
description: string | null,
/**
 * File format, such as `pdf`. Null when there is none.
 */
format: string | null,
/**
 * Size in bytes. Null when unknown.
 */
size: number | null, };
export type FavoriteChatMessage = {
/**
 * What the message is.
 */
type: FavoriteDataType,
/**
 * The sender's display name as saved. Null when there is none.
 */
senderName: string | null,
/**
 * The time text shown with the message, as saved. Null when there is none.
 */
time: string | null,
/**
 * When the message was sent, in Unix seconds. Null when unknown.
 */
sentAt: number | null,
/**
 * The message text or description. Null when there is none.
 */
description: string | null, };
export type FavoriteChannelsKind = "video" | "live";
export type FavoriteChannels = {
/**
 * Whether this favorite is a Channels video/post or a live stream.
 */
kind: FavoriteChannelsKind,
/**
 * Channels object ID as a decimal string, when present.
 */
objectId: string | null,
/**
 * Channels creator display name, when present.
 */
author: string | null,
/**
 * Channels caption or description, when present.
 */
description: string | null,
/**
 * Video duration in seconds, when known and positive.
 */
durationSeconds: number | null,
/**
 * Cover or video width in pixels, when known and positive.
 */
width: number | null,
/**
 * Cover or video height in pixels, when known and positive.
 */
height: number | null,
/**
 * Live stream status (`live`, `ended`, or `unknown`) for live favorites; null otherwise.
 */
liveStatus: ChannelsLiveStatus | null,
/**
 * True when a cover image is available from `/favorites/{id}/channels/content?variant=thumb`.
 */
hasCover: boolean,
/**
 * True when the video can be streamed from `/favorites/{id}/channels/content`.
 */
playable: boolean, };
export type Favorite = {
/**
 * The link, for a link favorite. Null otherwise.
 */
link: FavoriteLink | null,
/**
 * The location, for a location favorite. Null otherwise.
 */
location: FavoriteLocation | null,
/**
 * Attachments and entries, in saved order. Empty when there are none.
 */
dataItems: Array<FavoriteDataItem>,
/**
 * The messages, for a saved chat history. Null for other types.
 */
chatHistory: Array<FavoriteChatMessage> | null,
/**
 * Channels metadata, for a Channels favorite. Null otherwise.
 */
channels: FavoriteChannels | null,
/**
 * Favorite ID. Pass it to `GET /favorites/{id}`.
 */
id: number,
/**
 * What the favorite is.
 */
type: FavoriteType,
/**
 * WeChat's number for the type, also for types this build does not name.
 */
typeCode: number,
/**
 * Title; a link's page title when the favorite has none of its own.
 * Null when there is none or the favorite is pending.
 */
title: string | null,
/**
 * Description or text; a link's page description when the favorite has
 * none of its own. Null when there is none or the favorite is pending.
 */
description: string | null,
/**
 * Whether the favorite has a star. Null when that isn't known: the
 * favorite is still pending, or the official Linux client saved it, which
 * leaves the star out. Null doesn't mean it has no star.
 */
starred: boolean | null,
/**
 * The favorite's tags, in the order WeChat lists them.
 */
tags: Array<FavoriteTagRef>,
/**
 * Where the favorite was saved from.
 */
source: FavoriteSource,
/**
 * When the saved message or item was created, in Unix seconds. Null when unknown.
 */
createdAt: number | null,
/**
 * When the favorite last changed, in Unix seconds.
 */
updatedAt: number,
/**
 * Whether the favorite's details are stored yet.
 */
status: FavoriteStatus, };
export type FavoriteTag = {
/**
 * Tag ID. Pass it as `tag` to list the tag's favorites.
 */
id: number,
/**
 * Tag name.
 */
name: string,
/**
 * How many favorites carry the tag.
 */
itemCount: number, };
export type FavoriteTags = {
/**
 * The tags.
 */
tags: Array<FavoriteTag>, };
export type FavoriteTagName = number | string;
export type FavoriteChangeOutcome = "applied" | "refused" | "unconfirmed";
export type FavoriteChange = {
/**
 * Favorite or tag ID.
 */
id: number,
/**
 * What happened.
 */
outcome: FavoriteChangeOutcome,
/**
 * WeChat's result code when it refused the change; null otherwise.
 */
serviceCode: number | null,
/**
 * Why the profile could not be updated after WeChat applied the change;
 * null when it was, or when nothing needed storing. The next sync
 * updates it.
 */
profileError: string | null, };
export type FavoriteNoteBlock = { "kind": "bold",
/**
 * Plain text, with a new paragraph at each line break.
 */
text: string, } | { "kind": "highlight",
/**
 * Plain text, with a new paragraph at each line break.
 */
text: string, } | { "kind": "list",
/**
 * Newline-separated items, without list markers.
 */
text: string,
/**
 * Use numbers when true and bullets when false.
 */
ordered: boolean, } | { "kind": "todo",
/**
 * Single-line task description.
 */
text: string,
/**
 * Initial completion state of the task.
 */
checked: boolean, } | { "kind": "divider", } | { "kind": "location",
/**
 * Latitude from -90,000,000 through 90,000,000.
 */
latitudeE6: number,
/**
 * Longitude from -180,000,000 through 180,000,000.
 */
longitudeE6: number,
/**
 * Address displayed with the pin.
 */
label: string, } | { "kind": "recording",
/**
 * Upload ID for a .wav file or raw .speex with 60-byte wideband frames.
 */
sourceId: string,
/**
 * Duration in milliseconds, within one 20 ms frame of the recording.
 */
durationMs: number, } | { "kind": "text",
/**
 * The text to insert. Across all text blocks in the note, at most
 * 100,000 characters total and 10,000 characters per line.
 */
text: string, } | { "kind": "image",
/**
 * Upload ID returned by `POST /v1/accounts/{account}/uploads`.
 */
sourceId: string, } | { "kind": "video",
/**
 * Upload ID returned by `POST /v1/accounts/{account}/uploads`.
 */
sourceId: string, } | { "kind": "file",
/**
 * Upload ID returned by `POST /v1/accounts/{account}/uploads`.
 */
sourceId: string, } | { "kind": "message",
/**
 * Message ID from the message list (picture, video or file message).
 */
messageId: string, } | { "kind": "existing",
/**
 * Stored attachment `dataId`, from `GET /v1/accounts/{account}/favorites/{id}`.
 */
dataId: string, };
export type FavoriteNoteInput = {
/**
 * Plain text for the note. When creating a note, produces a text-only note.
 * When editing a note, replaces its text while keeping every stored media
 * attachment after the text. Each line becomes a paragraph; empty lines
 * are kept. At most 100,000 characters, and 10,000 in one line.
 */
text?: string,
/**
 * Ordered text and media blocks for the note (at most 30 media attachments).
 */
blocks?: Array<FavoriteNoteBlock>, };
export type OwnProfileGender = "unspecified" | "male" | "female";
export type OwnProfileRegion = {
/**
 * Country code or label (empty when unset).
 */
country: string,
/**
 * Province or state (empty when unset).
 */
province: string,
/**
 * City (empty when unset).
 */
city: string, };
export type OwnProfileCover = {
/**
 * True when the account has a custom Moments cover image available to read.
 */
available: boolean,
/**
 * WeChat `SnsObject` ID of the cover as a decimal string, when present.
 */
objectId: string | null,
/**
 * Vertical cover crop offset scaled by 10,000 (0 = centered).
 */
offset: number,
/**
 * Stable revision hash that changes whenever the cover image changes.
 */
revision: string | null, };
export type OwnProfileView = {
/**
 * Local daemon account ID.
 */
accountId: string,
/**
 * WeChat internal username (`wxid_...`).
 */
username: string,
/**
 * Custom WeChat ID, null when unset. Changing WeChat ID requires the mobile app.
 */
alias: string | null,
/**
 * Display nickname.
 */
nickname: string,
/**
 * Account gender (`unspecified`, `male`, or `female`).
 */
gender: OwnProfileGender,
/**
 * Account region (`country`, `province`, `city`).
 */
region: OwnProfileRegion,
/**
 * Personal signature / "What's Up" text (empty when unset).
 */
signature: string,
/**
 * Pat / "Tickle" suffix text (empty when unset).
 */
patSuffix: string,
/**
 * Server pat-suffix version counter.
 */
patSuffixVersion: number,
/**
 * True when an avatar image is available at `/v1/accounts/{a}/profile/avatar`.
 */
avatarAvailable: boolean,
/**
 * Stable revision hash that changes when the avatar changes, for cache busting.
 */
avatarRevision: string | null,
/**
 * Moments cover availability and revision metadata.
 */
cover: OwnProfileCover,
/**
 * RFC 3339 timestamp of the last live `getprofile` sync, when known.
 */
syncedAt: string | null, };
export type OwnProfilePatchInput = {
/**
 * New display nickname (non-empty, up to 64 UTF-8 bytes).
 */
nickname?: string,
/**
 * New gender (`male` or `female`). Clearing back to `unspecified` once set is refused.
 */
gender?: OwnProfileGender,
/**
 * New region values (empty strings clear the region).
 */
region?: OwnProfileRegion,
/**
 * New personal signature / "What's Up" (up to 60 half-width units; empty clears).
 */
signature?: string,
/**
 * New pat / "Tickle" suffix (up to 16 UTF-8 bytes; empty clears).
 */
patSuffix?: string, };
export type OwnQrCodeStyle = "classic" | "colorful";
export type TextStatusVisibility = { "kind": "everyone" } | { "kind": "only_me" } | { "kind": "visible_to",
/**
 * WeChat IDs allowed to see this status.
 */
users: Array<string>,
/**
 * Contact label IDs allowed to see this status, from `GET /contact-labels`.
 */
labelIds: Array<number>, } | { "kind": "hidden_from",
/**
 * WeChat IDs excluded from seeing this status.
 */
users: Array<string>,
/**
 * Contact label IDs excluded from seeing this status, from `GET /contact-labels`.
 */
labelIds: Array<number>, };
export type SetOwnTextStatusInput = {
/**
 * Active icon ID from `GET /profile/status/icons`, such as `1011` or `userdefine`.
 */
iconId: string,
/**
 * Optional icon display label. Required when `iconId` is `userdefine`; when omitted
 * for a standard catalog icon, the icon's official catalog label is used.
 */
iconLabel?: string,
/**
 * Status text, up to 2000 half-width units (ASCII counts as 1, non-ASCII as 2).
 * May be omitted or empty for an icon-only status.
 */
text?: string,
/**
 * Who can see this status. Required on every publish so visibility is always explicit.
 */
visibility: TextStatusVisibility, };
export type OwnTextStatus = {
/**
 * Server-assigned status ID.
 */
statusId: string,
/**
 * Icon ID from WeChat's icon catalog, such as `1011` or `userdefine`.
 */
iconId: string,
/**
 * Display label for the icon, such as `Coffee` or a custom `userdefine` title.
 */
iconLabel: string,
/**
 * Status text, or empty string for an icon-only status.
 */
text: string,
/**
 * Who can see this status, as stored by WeChat.
 */
visibility: TextStatusVisibility,
/**
 * When the status was created, as an RFC 3339 UTC timestamp.
 */
createdAt: string,
/**
 * When the status expires (24 hours after creation), as an RFC 3339 UTC timestamp.
 */
expiresAt: string, };
export type OwnTextStatusView = {
/**
 * ID of the account.
 */
accountId: string,
/**
 * Currently active status, or null when no status is active.
 */
status: OwnTextStatus | null, };
export type OwnTextStatusClearResult = {
/**
 * ID of the account.
 */
accountId: string,
/**
 * True when an active status was ended; false when no status was active.
 */
cleared: boolean,
/**
 * Status ID that was ended, or null when no status was active.
 */
clearedStatusId: string | null, };
export type TextStatusIcon = {
/**
 * Icon ID to pass as `iconId` when setting a status.
 */
id: string,
/**
 * Localized display label returned by WeChat.
 */
label: string,
/**
 * Identifier of the category group this icon belongs to.
 */
groupId: string,
/**
 * Display name of the category group.
 */
groupName: string,
/**
 * True when this icon supports a caller-chosen custom label (`userdefine`).
 */
customLabelAllowed: boolean, };
export type TextStatusIconGroup = {
/**
 * Category group identifier.
 */
id: string,
/**
 * Localized display name of the category group.
 */
name: string,
/**
 * Active icons in display order.
 */
icons: Array<TextStatusIcon>, };
export type TextStatusIconCatalog = {
/**
 * ID of the account.
 */
accountId: string,
/**
 * Non-empty active icon groups in display order.
 */
groups: Array<TextStatusIconGroup>, };
export type FavoriteNoteChangeOutcome = "applied" | "conflict_copy" | "refused" | "unconfirmed";
export type FavoriteNoteChange = {
/**
 * ID of the edited note.
 */
id: number,
/**
 * What happened.
 */
outcome: FavoriteNoteChangeOutcome,
/**
 * Server ID of the conflict-copy note when `outcome` is `conflict_copy`;
 * null otherwise.
 */
conflictCopyId: number | null,
/**
 * WeChat's result code when it refused the edit or the conflict copy;
 * null otherwise.
 */
serviceCode: number | null,
/**
 * Why the profile could not be updated after WeChat answered; null when
 * it was, or when nothing needed storing. The next sync updates it.
 */
profileError: string | null, };
export type FavoriteTagAction = "add" | "remove";
export type FavoriteTagEdit = {
/**
 * Tag ID; null for a new tag WeChat did not report back.
 */
id: number | null,
/**
 * Tag name.
 */
name: string,
/**
 * Added or removed.
 */
action: FavoriteTagAction,
/**
 * `applied` when WeChat accepted it, or `unconfirmed` for a new tag WeChat
 * did not report back. The favorite's tag list updates with the sync
 * that follows.
 */
outcome: FavoriteChangeOutcome, };
export type FavoriteTagsChange = {
/**
 * Favorite ID.
 */
id: number,
/**
 * Whether the favorite now has a star, when the request set it and WeChat
 * accepted it; left out when the request changed tags. The favorite
 * itself shows it with the sync that follows.
 */
starred?: boolean,
/**
 * Each tag added or removed, adds first, in request order. Empty when the
 * request set the star.
 */
tags: Array<FavoriteTagEdit>,
/**
 * Why the tags WeChat created could not be stored in the profile; null
 * when they were. The next sync stores them.
 */
profileError: string | null, };
export type FavoriteAdd = {
/**
 * Favorite ID. Null when WeChat has not reported one.
 */
id: number | null,
/**
 * `applied` when WeChat added the message, or moved the time of the
 * favorite that already holds it, as adding a message again in WeChat
 * does. `refused` when WeChat refused; `serviceCode` gives its result.
 * `unconfirmed` when WeChat's answer was lost and the sync that followed
 * did not show the favorite: adding the message again sends the same
 * request with the same client ID, unless the favorite has arrived by
 * then. A note is different: adding the same text again makes another
 * note.
 */
outcome: FavoriteChangeOutcome,
/**
 * WeChat's result code when it refused; null otherwise.
 */
serviceCode: number | null,
/**
 * The favorite, as `GET /favorites/{id}` returns it. Null when it has no
 * ID yet.
 */
favorite: Favorite | null,
/**
 * Why the profile could not be updated after WeChat answered; null when
 * it was. The next sync updates it.
 */
profileError: string | null, };
export type CallClientHello = { "type": "call.hello",
/**
 * One to eight distinct positive version numbers. The daemon picks the
 * highest supported version (currently 3, 4 or 5) and answers
 * `protocol.error` when the list does not include one it speaks.
 */
supportedProtocolVersions: Array<number>, };
export type CallParticipant = {
/**
 * ID of the participant within this call. It is not a contact ID; use it
 * to match audio tracks to participants.
 */
participantId: string,
/**
 * Contact ID of the participant.
 */
contactId: string,
/**
 * Whether the participant is in the room.
 */
membership: CallMembership,
/**
 * Signaling progress, separate from membership. Omitted until reported.
 */
status?: CallParticipantStatus,
/**
 * Whether the participant's microphone is on. Omitted until the server
 * reports it; an omitted value is unknown, not false.
 */
microphoneEnabled?: boolean,
/**
 * Whether the participant's camera is on. Omitted until the server
 * reports it; an omitted value is unknown, not false.
 */
cameraEnabled?: boolean, };
export type CallMembership = "joined" | "invited" | "left" | "unknown";
export type CallParticipantStatus = {
/**
 * The status number the service reported. Keep it for codes `kind` does
 * not name.
 */
code: number,
/**
 * What the code means.
 */
kind: CallParticipantStatusKind, };
export type CallParticipantStatusKind = "undefined" | "joined" | "invited" | "acknowledged" | "left" | "cancelled" | "busy" | "rejected" | "no_response" | "unknown";
export type CallConferenceInvitation = {
/**
 * Opaque ID for this account. Send it in `call.join`.
 */
invitationId: string,
/**
 * Revision of the invitation. Send it in `call.join` exactly as listed.
 */
revision: number,
/**
 * The group the conference call is in.
 */
groupId: string,
/**
 * Contact ID of the caller.
 */
callerId: string, };
export type CallInvitationResult = {
/**
 * The contact this result is for.
 */
contactId: string,
/**
 * What happened to the invitation.
 */
status: CallInvitationStatus,
/**
 * The code the service returned. Omitted when unavailable.
 */
serviceCode?: number,
/**
 * True when the service asked for a verification step. The event carries
 * no verification link.
 */
verificationRequired: boolean, };
export type CallInvitationStatus = "submitted" | "rejected" | "unknown" | "uncertain";
export type CallProtocolErrorCode = "unsupported_protocol_version" | "invalid_protocol_version";
export type CallCapabilities = {
/**
 * Starting a conference call in a group is available.
 */
conferenceCreate?: boolean,
/**
 * Inviting more contacts into a connected conference call is available.
 */
conferenceInvite?: boolean,
/**
 * Joining a conference call from an invitation is available.
 */
conferenceJoin?: boolean,
/**
 * Direct voice calls with one contact are available.
 */
directAudio?: boolean,
/**
 * Direct video calls are available.
 */
directVideo?: boolean,
/**
 * Audio in conference calls is available.
 */
conferenceAudio?: boolean,
/**
 * Video in conference calls is available.
 */
conferenceVideo?: boolean, };
export type CallAudioFormat = {
/**
 * Samples per second, per channel.
 */
sampleRate: number,
/**
 * Number of interleaved channels.
 */
channels: number,
/**
 * Length of one audio frame in milliseconds.
 */
frameMs: number, };
export type CallVideoCodec = "h265" | "h264" | "jpeg";
export type CallVideoMode = "passthrough" | "transcoded";
export type CallVideoCapabilities = {
/**
 * Video codecs accepted from a sending client, in preference order.
 */
sendCodecs: Array<CallVideoCodec>,
/**
 * Video codecs deliverable to a receiving client, in preference order.
 */
receiveCodecs: Array<CallVideoCodec>,
/**
 * Maximum frame width in pixels (long/short edge bound paired with `maxHeight`). Omitted when no cap is specified.
 */
maxWidth?: number,
/**
 * Maximum frame height in pixels (long/short edge bound paired with `maxWidth`). Omitted when no cap is specified.
 */
maxHeight?: number,
/**
 * Maximum frame rate in frames per second. Omitted when no cap is specified.
 */
maxFps?: number, };
export type CallVideoFormat = {
/**
 * Codec carried on this track.
 */
codec: CallVideoCodec,
/**
 * Whether this track passes wire frames straight through or transcodes them.
 */
mode: CallVideoMode,
/**
 * Maximum frame width in pixels for this track (long/short edge ceiling paired with `maxHeight`; rotated 90°/270° pictures may swap edges).
 */
maxWidth: number,
/**
 * Maximum frame height in pixels for this track (long/short edge ceiling paired with `maxWidth`; rotated 90°/270° pictures may swap edges).
 */
maxHeight: number,
/**
 * Maximum frame rate in frames per second for this track.
 */
maxFps: number,
/**
 * Target bitrate in kbps when encoding or transcoding. Omitted for pass-through or JPEG.
 */
bitrateKbps?: number,
/**
 * Preferred clockwise display rotation in degrees (`0` or `90`) for outgoing frames so
 * compressed streams pass through without daemon re-encoding (call protocol v5+). Omitted on
 * receive tracks and on protocol v3/v4, where outgoing H.265/H.264 defaults to `90` (90° CCW
 * pixels) and JPEG defaults to `0`.
 */
rotationDegrees?: number, };
export type CallTicketSocket = "control" | "media";
export type CallTicketRequest = {
/**
 * Which calls WebSocket this ticket authorizes.
 */
socket: CallTicketSocket,
/**
 * Required when `socket` is `media`; omitted when `socket` is `control`.
 */
callId?: string, };
export type CallTicketResponse = {
/**
 * Opaque single-use ticket to pass as `?ticket=` on the matching WebSocket URL. Do not log it.
 */
ticket: string,
/**
 * Unix timestamp in seconds when the ticket expires.
 */
expiresAt: number,
/**
 * Ticket lifetime in seconds from issuance.
 */
expiresInSeconds: number,
/**
 * Which calls WebSocket this ticket authorizes.
 */
socket: CallTicketSocket,
/**
 * Bound call ID when `socket` is `media`. Omitted for `control`.
 */
callId?: string, };
export type CallTarget = { "kind": "direct",
/**
 * The contact to call. A group ID is not accepted.
 */
contactId: string, } | { "kind": "conference",
/**
 * The group to call, whose ID ends in `@chatroom`.
 */
groupId: string,
/**
 * Contacts to invite: between 1 and 100.
 */
invitees: Array<string>, };
export type CallKind = "direct" | "conference";
export type CallType = "voice" | "video";
export type CallDirection = "incoming" | "outgoing";
export type CallState = "offered" | "dialing" | "ringing" | "connecting" | "connected" | "ending" | "ended" | "uncertain";
export type CallOffer = {
/**
 * ID of the offered call.
 */
callId: string,
/**
 * Increases when the offer changes. Send the latest value as
 * `expectedRevision` when answering or rejecting.
 */
revision: number,
/**
 * Whether the call is direct or a conference.
 */
kind: CallKind,
/**
 * Whether the call is voice or video.
 */
callType: CallType,
/**
 * Contact ID of the caller.
 */
callerId: string, };
export type CallPendingPhase = "waiting_for_ready" | "preparing";
export type CallPendingOffer = {
/**
 * ID of the incoming call.
 */
callId: string,
/**
 * Increases when the offer changes.
 */
revision: number,
/**
 * Whether the call is direct or a conference.
 */
kind: CallKind,
/**
 * Whether the call is voice or video.
 */
callType: CallType,
/**
 * Contact ID of the caller.
 */
callerId: string,
/**
 * What the call is waiting for.
 */
phase: CallPendingPhase, };
export type CallReadyScope = { "kind": "all" } | { "kind": "outgoing" } | { "kind": "offer",
/**
 * ID of the pending incoming call.
 */
callId: string,
/**
 * The offer revision you expect; a different revision is rejected.
 */
expectedRevision: number, };
export type CallView = {
/**
 * ID of the call.
 */
callId: string,
/**
 * Increases each time the call changes. Send the latest value as
 * `expectedRevision`.
 */
revision: number,
/**
 * Whether the call is direct or a conference.
 */
kind: CallKind,
/**
 * Whether the call is voice or video.
 */
callType: CallType,
/**
 * Whether this account placed the call or received it.
 */
direction: CallDirection,
/**
 * Where the call is in its life.
 */
state: CallState,
/**
 * True when this connection owns the call. Always false in HTTP snapshots.
 */
ownedByThisClient: boolean,
/**
 * The group of a conference call. Omitted for a direct call.
 */
groupId?: string,
/**
 * The latest conference roster. Omitted for a direct call.
 */
participants?: Array<CallParticipant>,
/**
 * The latest controls reported by the other party of a direct call, also
 * given to a newly connected observer. Omitted until one is reported.
 */
controls?: Array<CallParticipantControl>, };
export type CallControl = { "kind": "microphone",
/**
 * True when the microphone is muted.
 */
muted: boolean, } | { "kind": "camera",
/**
 * True when the camera is sending video.
 */
enabled: boolean, };
export type CallParticipantControl = {
/**
 * The participant the control belongs to. In a direct call this is the
 * contact ID.
 */
participantId: string,
/**
 * The control and its value.
 */
control: CallControl, };
export type CallsAvailability = {
/**
 * True while this account has a call, including one whose outcome is
 * unresolved, so a new call cannot start.
 */
busy: boolean,
/**
 * True when this connection owns that call.
 */
ownedByThisClient: boolean, };
export type CallSnapshot = {
/**
 * Conference calls this account can join.
 */
conferenceInvitations: Array<CallConferenceInvitation>,
/**
 * Calling operations that are available.
 */
capabilities: CallCapabilities,
/**
 * Whether this account is in a call.
 */
availability: CallsAvailability,
/**
 * The incoming call that can be answered now, or null.
 */
currentOffer: CallOffer | null,
/**
 * An incoming call that cannot be answered yet, or null.
 */
currentPendingOffer: CallPendingOffer | null,
/**
 * The active call, or null.
 */
currentCall: CallView | null,
/**
 * The PCM format used for call audio.
 */
audioFormat: CallAudioFormat,
/**
 * Video codecs and bounds this daemon can exchange. Omitted when video is unavailable.
 */
videoCapabilities?: CallVideoCapabilities, };
export type CallCommand = { "type": "call.invite",
/**
 * Your ID for this command. The `command.result` repeats it.
 */
requestId: string,
/**
 * ID of the conference call.
 */
callId: string,
/**
 * Contacts to invite: between 1 and 100.
 */
contactIds: Array<string>, } | { "type": "call.join",
/**
 * Your ID for this command. The `command.result` repeats it.
 */
requestId: string,
/**
 * The `invitationId` of an entry in `conferenceInvitations`.
 */
invitationId: string,
/**
 * The `revision` of that entry. A stale or used invitation fails with
 * `offer_expired`.
 */
invitationRevision: number,
/**
 * Whether to join with your camera enabled. Omitted means false.
 */
cameraEnabled?: boolean,
/**
 * Whether to join with your microphone muted. Omitted means false.
 */
muted?: boolean, } | { "type": "call.ready",
/**
 * Your ID for this command. The `command.result` repeats it.
 */
requestId: string,
/**
 * True to advertise readiness, false to withdraw it.
 */
ready: boolean,
/**
 * The PCM format you will send and receive. It must match the
 * daemon's audio format.
 */
format: CallAudioFormat,
/**
 * Which calls readiness covers. Omitted means all. Ignored when
 * withdrawing readiness.
 */
scope?: CallReadyScope,
/**
 * Video codecs and bounds this client supports. Omitted for audio-only clients.
 */
video?: CallVideoCapabilities, } | { "type": "call.dial",
/**
 * Your ID for this command. The `command.result` repeats it.
 */
requestId: string,
/**
 * Who to call.
 */
target: CallTarget,
/**
 * Whether to place a voice or video call.
 */
callType: CallType,
/**
 * Initial camera state for video calls. Defaults to true when `callType` is `video`, ignored for voice calls.
 */
cameraEnabled?: boolean,
/**
 * Initial microphone mute state. Omitted means false.
 */
muted?: boolean, } | { "type": "call.answer",
/**
 * Your ID for this command. The `command.result` repeats it.
 */
requestId: string,
/**
 * ID of the offered call.
 */
callId: string,
/**
 * The latest offer `revision` you received. A stale revision is
 * rejected.
 */
expectedRevision: number,
/**
 * Initial camera state when answering a video call. Defaults to true for video calls, ignored for voice calls.
 */
cameraEnabled?: boolean,
/**
 * Initial microphone mute state when answering. Omitted means false.
 */
muted?: boolean, } | { "type": "call.reject",
/**
 * Your ID for this command. The `command.result` repeats it.
 */
requestId: string,
/**
 * ID of the offered call.
 */
callId: string,
/**
 * The latest offer `revision` you received. A stale revision is
 * rejected.
 */
expectedRevision: number, } | { "type": "call.cancel",
/**
 * Your ID for this command. The `command.result` repeats it.
 */
requestId: string,
/**
 * ID of your outgoing call.
 */
callId: string,
/**
 * The latest call `revision` you received. A stale revision is
 * rejected.
 */
expectedRevision: number, } | { "type": "call.hangup",
/**
 * Your ID for this command. The `command.result` repeats it.
 */
requestId: string,
/**
 * ID of the call.
 */
callId: string,
/**
 * The latest call `revision` you received. A stale revision is
 * rejected.
 */
expectedRevision: number, } | { "type": "call.mute",
/**
 * Your ID for this command. The `command.result` repeats it.
 */
requestId: string,
/**
 * ID of the call.
 */
callId: string,
/**
 * True to mute, false to unmute.
 */
muted: boolean, } | { "type": "call.clear_audio",
/**
 * Your ID for this command. The `command.result` repeats it.
 */
requestId: string,
/**
 * ID of the call.
 */
callId: string, } | { "type": "call.clear_video",
/**
 * Your ID for this command. The `command.result` repeats it.
 */
requestId: string,
/**
 * ID of the call.
 */
callId: string, } | { "type": "call.camera",
/**
 * Your ID for this command. The `command.result` repeats it.
 */
requestId: string,
/**
 * ID of the call.
 */
callId: string,
/**
 * True to enable outgoing video, false to disable it.
 */
enabled: boolean, } | { "type": "call.watch",
/**
 * Your ID for this command. The `command.result` repeats it.
 */
requestId: string,
/**
 * ID of the call.
 */
callId: string,
/**
 * True to watch, false to stop watching.
 */
enabled: boolean,
/**
 * The receive video track this applies to. Omitted means every track,
 * including those added later, and replaces what you set for single tracks.
 */
trackId?: number, };
export type CallCommandStatus = "accepted" | "replayed" | "error";
export type CallErrorCode = "invalid_request" | "busy" | "already_claimed" | "offer_expired" | "not_owner" | "unsupported" | "media_not_ready" | "outcome_unknown" | "capacity" | "stale" | "forbidden" | "closed";
export type CallTrackDirection = "send" | "receive";
export type CallTrack = { "media": "audio",
/**
 * Track ID to use in `track.start`, `video.request_keyframe` and binary `WXCM` frames.
 */
id: number,
/**
 * Version of the stream. Frames for an older generation are discarded; a
 * new generation starts after `call.clear_audio`, `call.clear_video`, a
 * mute change, a camera toggle, or a format change.
 */
generation: number,
/**
 * Whether you send or receive media on this track.
 */
direction: CallTrackDirection,
/**
 * The PCM format of the track.
 */
format: CallAudioFormat,
/**
 * The conference participant this track carries. Omitted when the track
 * is not tied to a participant.
 */
participantId?: string, } | { "media": "video",
/**
 * Track ID to use in `track.start`, `video.request_keyframe` and binary `WXCM` frames.
 */
id: number,
/**
 * Version of the stream. Frames for an older generation are discarded; a
 * new generation starts after `call.clear_audio`, `call.clear_video`, a
 * mute change, a camera toggle, or a format change.
 */
generation: number,
/**
 * Whether you send or receive media on this track.
 */
direction: CallTrackDirection,
/**
 * The negotiated video codec, mode and bounds of the track.
 */
format: CallVideoFormat,
/**
 * The conference participant this track carries. Omitted when the track
 * is not tied to a participant.
 */
participantId?: string,
/**
 * True when this video track is currently active.
 */
active: boolean, };
export type CallEvent = { "type": "call.invitation_result",
/**
 * ID of the conference call.
 */
callId: string,
/**
 * The `requestId` of the create or invite command.
 */
requestId: string,
/**
 * One result per invited contact.
 */
results: Array<CallInvitationResult>, } | { "type": "protocol.error",
/**
 * Why the versions were refused.
 */
code: CallProtocolErrorCode,
/**
 * The versions the client announced. Empty when the list was invalid.
 */
clientVersions: Array<number>,
/**
 * The versions the daemon supports.
 */
serverVersions: Array<number>, } | { "type": "conference.invitations",
/**
 * The current invitations.
 */
invitations: Array<CallConferenceInvitation>, } | { "type": "hello",
/**
 * Conference calls this account can join.
 */
conferenceInvitations: Array<CallConferenceInvitation>,
/**
 * The protocol version the daemon speaks on this socket.
 */
protocolVersion: number,
/**
 * ID of this connection. Send it as `clientId` in `media.attach`.
 */
clientId: string,
/**
 * Calling operations that are available.
 */
capabilities: CallCapabilities,
/**
 * Whether this account is in a call.
 */
availability: CallsAvailability,
/**
 * The incoming call that can be answered now, or null.
 */
currentOffer: CallOffer | null,
/**
 * An incoming call that cannot be answered yet, or null.
 */
currentPendingOffer: CallPendingOffer | null,
/**
 * The active call, or null.
 */
currentCall: CallView | null,
/**
 * The PCM format used for call audio.
 */
audioFormat: CallAudioFormat,
/**
 * Video codecs and bounds this daemon can exchange. Omitted when video is unavailable.
 */
videoCapabilities?: CallVideoCapabilities, } | { "type": "command.result",
/**
 * The `requestId` of the command.
 */
requestId: string,
/**
 * Whether the command was accepted, repeated or rejected.
 */
status: CallCommandStatus,
/**
 * The call the command claimed. Null unless it was a dial, answer or
 * join that succeeded.
 */
callId: string | null,
/**
 * Secret token for `media.attach` on the claimed call. Null unless a
 * call was claimed. Do not log it.
 */
ownerToken: string | null,
/**
 * Why the command failed. Null unless `status` is `error`.
 */
code: CallErrorCode | null, } | { "type": "call.offered",
/**
 * The offer. Send its `revision` in `call.answer` or `call.reject`.
 */
offer: CallOffer, } | { "type": "call.pending",
/**
 * The pending call, or null to clear it.
 */
offer: CallPendingOffer | null, } | { "type": "call.state",
/**
 * The call as it is now.
 */
call: CallView, } | { "type": "participant.updated",
/**
 * ID of the conference call.
 */
callId: string,
/**
 * The call revision after this change.
 */
revision: number,
/**
 * The participant as it is now.
 */
participant: CallParticipant, } | { "type": "call.control",
/**
 * ID of the direct call.
 */
callId: string,
/**
 * The contact whose control changed.
 */
participantId: string,
/**
 * The control and its new value.
 */
control: CallControl, } | { "type": "call.peer_status",
/**
 * ID of the direct call.
 */
callId: string,
/**
 * Contact ID of the other party.
 */
participantId: string,
/**
 * Signaling status reported by the service.
 */
status: CallParticipantStatus, } | { "type": "calls.availability",
/**
 * The new availability.
 */
availability: CallsAvailability, } | { "type": "track.added",
/**
 * ID of the call.
 */
callId: string,
/**
 * The new track.
 */
track: CallTrack, } | { "type": "track.updated",
/**
 * ID of the call.
 */
callId: string,
/**
 * The track with its new generation or state.
 */
track: CallTrack, } | { "type": "track.removed",
/**
 * ID of the call.
 */
callId: string,
/**
 * ID of the track that ended.
 */
trackId: number,
/**
 * The generation that ended.
 */
generation: number,
/**
 * Why the track ended. Currently `source_unavailable`.
 */
reason: string, } | { "type": "media.ready",
/**
 * The protocol version the daemon speaks on the media socket.
 */
protocolVersion: number,
/**
 * The tracks for media you send (audio, plus video when negotiated).
 */
sendTracks: Array<CallTrack>,
/**
 * The tracks for media you receive, one per audio or video source.
 */
receiveTracks: Array<CallTrack>, } | { "type": "video.keyframe_requested",
/**
 * ID of the call.
 */
callId: string,
/**
 * ID of your outgoing video track.
 */
trackId: number,
/**
 * Generation of your outgoing video track.
 */
generation: number, } | { "type": "call.error",
/**
 * What went wrong.
 */
code: CallErrorCode, };
export type CallMediaSyncMode = "shared_clock";
export type CallMediaCommand = { "type": "media.attach",
/**
 * The protocol versions you support.
 */
supportedProtocolVersions: Array<number>,
/**
 * The `clientId` from the control socket's `hello`.
 */
clientId: string,
/**
 * The secret `ownerToken` from the `command.result` that claimed the
 * call. Do not log it.
 */
ownerToken: string,
/**
 * Optional cross-stream audio/video pacing mode (call protocol v4+).
 * Omit for ordinary live microphone and camera calls.
 */
mediaSync?: CallMediaSyncMode,
/**
 * Maximum audio/video arrival skew in milliseconds absorbed in
 * `shared_clock` mode (`0..=1000`, default `400`). Valid only when
 * `mediaSync` is set on call protocol v4+.
 */
maxSyncSkewMs?: number, } | { "type": "track.start",
/**
 * The send track's ID.
 */
trackId: number,
/**
 * The generation to start.
 */
generation: number, } | { "type": "video.request_keyframe",
/**
 * The receive video track's ID.
 */
trackId: number, };
export type NativeMentions = {
/**
 * `known` when the mention list was read, `unknown` when it is missing or cannot be parsed.
 * When unknown, `userIds` is empty and the flags are null.
 */
state: string,
/**
 * IDs of the members mentioned by name, not counting the mention-everyone marker (see `all`).
 */
userIds: Array<string>,
/**
 * True when this account is among the mentioned members, false when it is not, and null when
 * the mentions are unknown.
 */
self: boolean | null,
/**
 * True when the message mentions everyone, false when it does not, and null when the mentions
 * are unknown.
 */
all: boolean | null,
/**
 * Where the mentions were read from, currently `msgsource.atuserlist`. Null when there is no
 * source, for example when `state` is `unknown`.
 */
source: string | null, };
export type NativePartialQuote = {
/**
 * Exact verified substring selected from the quoted message.
 */
text: string,
/**
 * True when the quoted message has text before this excerpt.
 */
truncatedBefore: boolean,
/**
 * True when the quoted message has text after this excerpt.
 */
truncatedAfter: boolean, };
export type NativeQuoteReference = {
/**
 * WeChat's ID of the quoted message, as a string.
 */
serverId: string,
/**
 * WeChat's numeric type of the quoted message, with the same values as `type` on a message.
 */
type: number,
/**
 * How much of the quote could be shown: `embedded` when the reply carries readable content,
 * `missing` when it carries none, `unsupported` for a kind of message that cannot be shown as
 * a quote, and `recalled` when the original was recalled and its content is hidden.
 */
state?: string,
/**
 * ID of the quoted message's sender: from the reply when it says who it was, or from the saved
 * original for a photo, voice note, video or sticker reply.
 */
senderId?: string,
/**
 * Sender's display name carried inside the reply, when supplied by WeChat.
 */
senderName?: string,
/**
 * `outgoing` when the quoted message was sent by this account and `incoming` when someone else
 * sent it. Null when that cannot be told.
 */
direction?: string,
/**
 * App subtype of the quoted message when it is an app message (type 49), such as 5 for a link.
 * Null for other messages.
 */
appMessageType?: number,
/**
 * Readable text of the quoted message, taken from the reply. Null when there is none.
 */
embeddedText?: string,
/**
 * True when the reply carries the quoted image, so it can be downloaded through the reply's
 * media routes.
 */
embeddedImage?: boolean,
/**
 * Link card of the quoted message when it was a shared link, with the same fields as `link` on
 * a message.
 */
embeddedLink?: LinkCard,
/**
 * True when the quoted message is a sticker. Omitted otherwise.
 */
embeddedSticker?: boolean,
/**
 * Structured read-only summary of the quoted message when carried inside the reply. Omitted
 * otherwise.
 */
embeddedSummary?: MessageSummary,
/**
 * Verified partial-text excerpt selected from the quoted message, when the reply carries
 * valid `<partialtext>` metadata. Omitted otherwise.
 */
partial?: NativePartialQuote, };
export type LinkCard = {
/**
 * Card title. Null when there is none.
 */
title: string | null,
/**
 * Card description or summary. Null when there is none.
 */
description: string | null,
/**
 * Address the card opens. Null when the card has none or it is not a valid http or https
 * address.
 */
url: string | null,
/**
 * Name of the site or account that published the card, such as a Channels account. Null when
 * there is none.
 */
sourceName: string | null,
/**
 * Length of a Channels video in seconds. Omitted for other cards and when the card does not
 * say.
 */
durationSeconds?: number,
/**
 * Song details of a music card (subtype 3 or 76). Omitted for other cards.
 */
music?: LinkMusic, };
export type LinkMusic = {
/**
 * `3` for a song card, `76` for a music-video card.
 */
subtype: number,
/**
 * Singer: the card's song singer, else its description.
 */
singer: string | null,
/**
 * Album name.
 */
album: string | null,
/**
 * Song cover address. When the card has none, the official client shows the card's
 * thumbnail instead, which comes with the message's media like any link card's.
 */
coverUrl: string | null,
/**
 * Audio stream address: the stream, else the lower-bitrate stream.
 */
dataUrl: string | null,
/**
 * Lower-bitrate audio stream address, as the card states it.
 */
lowDataUrl: string | null,
/**
 * Lower-bandwidth page address, as the card states it.
 */
lowUrl: string | null,
/**
 * App ID. WeChat shows the icon and name registered under it below the card.
 */
appId: string | null,
/**
 * App name as the card states it. WeChat doesn't show it.
 */
appName: string | null,
/**
 * Song ID in the source app.
 */
mid: string | null,
/**
 * Song length as the card's `musicDuration` gives it. Its unit is set by the source app and
 * has not been verified.
 */
duration: number | null,
/**
 * Lyrics.
 */
lyric: string | null,
/**
 * Channels object ID of a music video.
 */
mvObjectId: string | null,
/**
 * Channels nonce ID of a music video.
 */
mvNonceId: string | null,
/**
 * Channels nickname of the music video's maker.
 */
mvMakerNickname: string | null,
/**
 * Channels username of the music video's maker.
 */
mvMakerUsername: string | null,
/**
 * Address that operates the music video.
 */
mvOperationUrl: string | null, };
export type LocationCoordinateSystem = "wgs84" | "gcj02";
export type LocationCard = {
/**
 * WGS-84 latitude in degrees, from -90 to 90.
 */
latitude: number,
/**
 * WGS-84 longitude in degrees, from -180 to 180.
 */
longitude: number,
/**
 * Latitude exactly as the message has it: GCJ-02 in mainland China, WGS-84 elsewhere. Use it
 * with WeChat, Tencent Maps or Amap.
 */
wechatLatitude: number,
/**
 * Longitude exactly as the message has it, in the same system as `wechatLatitude`.
 */
wechatLongitude: number,
/**
 * Place name supplied with the pin. Null when there is none.
 */
name: string | null,
/**
 * Address text supplied with the pin. Null when there is none.
 */
address: string | null,
/**
 * Map scale value supplied with the pin, as sent. Null when there is none.
 */
scale: number | null,
/**
 * Map type text supplied with the pin, as sent. Null when there is none.
 */
mapType: string | null,
/**
 * Place identifier supplied with the pin, as sent. Null when there is none.
 */
poiId: string | null,
/**
 * Coordinate system of `latitude` and `longitude`. It is always `wgs84`.
 */
coordinateSystem: LocationCoordinateSystem, };
export type ChatHistoryItemKind = "text" | "image" | "voice" | "video" | "link" | "location" | "music" | "file" | "contact_card" | "chat_history" | "mini_program" | "note" | "channels" | "channels_live" | "sticker" | "other";
export type ChatHistoryUnavailable = "depth_limit" | "unreadable";
export type ChatHistoryItem = {
/**
 * Item ID within this message: the item's position at each level, counted from 0 and joined
 * with underscores, so `3_0` is the first item of the history nested as item `3`. The official
 * client numbers items the same way. It stays the same for the message. Pass it back
 * unchanged to routes that take an item ID.
 */
id: string,
/**
 * What the item is, read from `dataType`.
 */
kind: ChatHistoryItemKind,
/**
 * WeChat's numeric item type, such as 1 text, 2 image, 4 video, 8 file and 17 chat history.
 * Omitted when the item has none.
 */
dataType?: number,
/**
 * Display name of the original sender, as saved in the history. Omitted when there is none.
 */
senderName?: string,
/**
 * ID of the original sender, when the history saved one. Omitted otherwise.
 */
senderId?: string,
/**
 * When the original message was sent, as an RFC 3339 time. Omitted when the history did not
 * save it.
 */
sentAt?: string,
/**
 * The send time as the sender's client wrote it, such as `2026-01-01 12:00`, in that
 * client's time zone. Omitted when there is none.
 */
sentAtText?: string,
/**
 * Item title, such as a file's name or a link's or nested history's title. Omitted when there
 * is none. Text over 64 KiB is cut.
 */
title?: string,
/**
 * Item text: a text message's content, or a description for other items. Omitted when there
 * is none. Text over 64 KiB is cut.
 */
text?: string,
/**
 * File extension the sender gave, such as `pdf` or `mp4`. Omitted when there is none.
 */
fileExtension?: string,
/**
 * Size in bytes the sender advertised for the item's file. Omitted when there is none, which
 * does not mean the file is empty.
 */
advertisedByteLength?: bigint,
/**
 * Length of a video item in seconds. Omitted for other items and when there is none.
 */
durationSeconds?: number,
/**
 * Address a link item opens, when it is an http or https address. Omitted otherwise.
 */
url?: string,
/**
 * Items of a nested chat history, in order. Omitted for other items and when the nested
 * history could not be read; `unavailable` then says why.
 */
items?: Array<ChatHistoryItem>,
/**
 * Why a nested history has no `items`. Omitted otherwise.
 */
unavailable?: ChatHistoryUnavailable, };
export type ChatHistory = {
/**
 * Title the sender's client gave the history, such as `Chat history of Alice and Bob`. Null
 * when it has none.
 */
title: string | null,
/**
 * The forwarded messages in order. A nested history's messages are inside its item.
 */
items: Array<ChatHistoryItem>,
/**
 * True when limits left items out: at most 500 items are read across all levels, at most
 * 256 KiB of item text, and at most 1 MiB of XML per level and 2 MiB in all.
 */
truncated: boolean, };
export type ContactCardKind = "personal" | "official_account" | "wecom" | "customer_support" | "photo_account" | "channels";
export type CallMedia = "video" | "voice" | "unknown";
export type CallOutcome = "connected" | "not_connected" | "canceled" | "canceled_by_peer" | "declined" | "declined_by_peer" | "busy" | "busy_peer" | "not_answered" | "not_answered_by_peer" | "answered_elsewhere" | "declined_elsewhere" | "ended" | "unsupported_by_peer" | "unknown";
export type ChannelsLiveStatus = "live" | "ended" | "unknown";
export type TransferStatus = "pending" | "pending_delayed" | "accepted" | "accepted_delayed" | "rejected" | "expired" | "unknown";
export type RedPacketScene = "ordinary" | "enterprise" | "other";
export type RedPacketStatus = "unopened" | "opened" | "all_opened" | "expired" | "unknown";
export type SplitBillInvolvement = "creator" | "payer" | "not_involved" | "unknown";
export type GroupNoteEntry = {
/**
 * Account ID of the member who added the entry. Omitted when absent.
 */
senderId?: string,
/**
 * Entry text.
 */
text: string,
/**
 * When the entry was added, as an RFC 3339 time. Omitted when absent.
 */
createdAt?: string, };
export type OfficialAccountArticleItem = {
/**
 * Zero-based position of this article within the push (`0` is the cover article).
 */
index: number,
/**
 * Article title. May be empty when the push only carries a link or digest.
 */
title: string,
/**
 * Short summary text carried on the item. Omitted when absent or identical to `title`.
 */
digest?: string,
/**
 * Validated `http` or `https` address of the article. Omitted when absent.
 */
url?: string,
/**
 * Validated `http` or `https` cover image address. Omitted when absent.
 */
coverUrl?: string,
/**
 * Publication timestamp as RFC 3339 when supplied in `<pub_time>`.
 */
publishedAt?: string,
/**
 * True when `url` points at `mp.weixin.qq.com` and can be read via `GET /messages/{id}/article?item=<index>`.
 */
articleReadable: boolean, };
export type TemplateNotificationField = {
/**
 * Field label (may be empty for standalone value rows).
 */
label: string,
/**
 * Field value.
 */
value: string, };
export type MessageSummary = { "kind": "contact_card",
/**
 * Category of the shared contact card.
 */
cardKind: ContactCardKind,
/**
 * Display name on the contact card. Omitted when absent.
 */
nickname?: string,
/**
 * Contact username carried on the card. Opaque `@stranger` tokens are omitted.
 */
username?: string,
/**
 * Public WeChat alias carried on the card. Omitted when absent.
 */
alias?: string,
/**
 * Organization or company description for a WeCom contact card. Omitted when absent.
 */
organization?: string,
/**
 * True when Official Account verification flags are set on the card. Omitted otherwise.
 */
verified?: boolean,
/**
 * Certification description carried on an Official Account card. Omitted when absent.
 */
certInfo?: string,
/**
 * Region text formatted from city and province when carried on the card. Omitted when absent.
 */
region?: string,
/**
 * Resolved canonical local contact ID when the card matches a saved contact or the signed-in account.
 */
contactId?: string,
/**
 * True when the card represents the signed-in account itself. Omitted otherwise.
 */
isSelf?: boolean,
/**
 * True when an avatar image is available through the message card-avatar or contact avatar route.
 */
avatarAvailable?: boolean,
/**
 * Account-bound opaque handle accepted by `POST /contact-requests` for adding the
 * person on an unsaved personal or WeCom (`@openim`) card. Populated on single-message
 * reads when the card carries a friend-request ticket.
 */
recipientRef?: string, } | { "kind": "call",
/**
 * Whether the call record represents a video or voice call.
 */
media: CallMedia,
/**
 * Server-supplied or locally saved call bubble text. When present, official clients show this verbatim.
 */
displayText?: string,
/**
 * Structured call outcome parsed from local wording metadata, when available.
 */
outcome?: CallOutcome,
/**
 * Call duration in whole seconds when recorded and greater than zero.
 */
durationSeconds?: number, } | { "kind": "note",
/**
 * Note title when present.
 */
title?: string,
/**
 * Short plain-text excerpt of the note when present.
 */
excerpt?: string, } | { "kind": "mini_program",
/**
 * Card title when present.
 */
title?: string,
/**
 * Card description when present and distinct from the title.
 */
description?: string,
/**
 * Mini Program display name when present.
 */
appName?: string,
/**
 * True when subtype 33 carries a Mini Program profile card instead of a page share.
 */
isProfileCard: boolean, } | { "kind": "channels_live",
/**
 * Stream title or description when present.
 */
title?: string,
/**
 * Host or channel display name when present.
 */
hostName?: string,
/**
 * Live status reported on the card when known.
 */
liveStatus?: ChannelsLiveStatus, } | { "kind": "transfer",
/**
 * Status recorded on this transfer message row.
 */
status: TransferStatus,
/**
 * Formatted transfer amount text as stored by WeChat, such as `￥0.01`. Omitted when absent.
 */
amountText?: string,
/**
 * Transfer note or memo supplied by the sender. Omitted when empty.
 */
memo?: string,
/**
 * True when the transfer belongs to a group chat.
 */
isGroup: boolean,
/**
 * Payer username when explicitly carried on the transfer payload.
 */
payerId?: string,
/**
 * Targeted recipient username when explicitly carried on the transfer payload.
 */
recipientId?: string, } | { "kind": "red_packet",
/**
 * Scene category of the red packet.
 */
scene: RedPacketScene,
/**
 * Known status of the red packet; `unknown` when the stored row does not establish claim state.
 */
status: RedPacketStatus,
/**
 * Greeting or title displayed on the red packet. Omitted when absent.
 */
greeting?: string,
/**
 * Secondary prompt text carried on the red packet. Omitted when absent.
 */
description?: string,
/**
 * Exclusive recipient username for targeted group red packets. Omitted when absent.
 */
recipientId?: string, } | { "kind": "split_bill",
/**
 * Split-bill title or note when present.
 */
title?: string,
/**
 * Whether this account created or owes payment on the split bill.
 */
involvement: SplitBillInvolvement, } | { "kind": "location_sharing",
/**
 * Supplied notice title when present.
 */
title?: string, } | { "kind": "file_upload",
/**
 * Supplied filename when present.
 */
filename?: string,
/**
 * Size in bytes of the file being uploaded, from the notice. Omitted when absent.
 */
size?: number, } | { "kind": "group_announcement",
/**
 * Plain-text announcement body.
 */
text: string, } | { "kind": "group_note",
/**
 * Identity shared by every copy of the same Group Note in this chat.
 */
noteId: string,
/**
 * Title the author gave the note. Omitted when absent.
 */
title?: string,
/**
 * Example line for entries, such as `name - note`. Omitted when absent.
 */
format?: string,
/**
 * Additional text after the entries. Omitted when absent.
 */
extra?: string,
/**
 * Account ID of the member who started the note. Omitted when absent.
 */
authorId?: string,
/**
 * Entries in order, at most 200. Empty in a chat's `lastMessage`.
 */
entries: Array<GroupNoteEntry>, } | { "kind": "pat",
/**
 * Account ID of the member who patted.
 */
fromId: string,
/**
 * Account ID of the member who was patted.
 */
pattedId: string,
/**
 * True when this account was patted.
 */
targetsSelf: boolean,
/**
 * The server's sentence with `${id}` placeholders. `body` holds it
 * filled in with current names.
 */
template: string,
/**
 * The patted member's pat suffix, when the server supplies one.
 */
suffix?: string, } | { "kind": "official_account_articles",
/**
 * Display name of the Official Account that sent the push, when carried in the message.
 */
accountName?: string,
/**
 * Username of the Official Account that sent the push, when carried in the message.
 */
accountId?: string,
/**
 * Total article count when `items` is truncated for thread previews.
 */
totalCount?: number,
/**
 * Articles in this push in order (`0` is the cover article; `1..N-1` are secondary items).
 */
items: Array<OfficialAccountArticleItem>, } | { "kind": "template_notification",
/**
 * Card title when present.
 */
title?: string,
/**
 * Secondary description when present and distinct from `title`.
 */
subtitle?: string,
/**
 * Publishing account display name when present.
 */
accountName?: string,
/**
 * Ordered key/value detail rows carried on the template card.
 */
fields?: Array<TemplateNotificationField>,
/**
 * Destination `http` or `https` URL when carried on the card.
 */
url?: string, };
export type MiniProgramCard = {
/**
 * Mini Program AppID from `<weappinfo><appid>`. Omitted when absent or invalid.
 */
appId?: string,
/**
 * Mini Program username (`gh_…@app`) from `<weappinfo><username>`. Omitted when
 * absent or invalid.
 */
appUsername?: string,
/**
 * Mini Program page path including its query string as stored in
 * `<weappinfo><pagepath>`. Omitted when absent, invalid, or over 8,192 bytes.
 */
pagePath?: string,
/**
 * Whether the card carries a share token (`<shareId>` or `<sharekey>`). The raw token
 * is never returned.
 */
hasShareToken: boolean, };
export type DueMessageReminder = {
/**
 * ID of the chat the reminded message belongs to.
 */
threadId: string,
/**
 * WeChat's server ID for the reminded message, as a decimal string.
 */
serverId: string,
/**
 * Local message ID of the reminded message when a single matching message is saved in
 * `threadId`. Omitted when the message is not saved locally or cannot be matched uniquely.
 */
messageId?: string,
/**
 * Display name of the chat carried on the reminder card, when present.
 */
threadName?: string,
/**
 * Reminder text carried on the card for the reminded message, when present.
 */
text?: string,
/**
 * Reminder display time carried on the card as formatted by WeChat (for example
 * `YYYY-MM-DD HH:MM`), when present. Not an RFC 3339 timestamp.
 */
scheduledTime?: string, };
export type NativeRecallInfo = {
/**
 * When the daemon first saw the recall, as an RFC 3339 time.
 */
observedAt: string,
/**
 * When WeChat says the message was recalled, as an RFC 3339 time. Omitted when that time is
 * not known.
 */
recalledAt?: string,
/**
 * The notice text WeChat saved in place of the message. Omitted or null when there is none.
 */
replacementText?: string | null, };
export type NativeMediaGroup = {
/**
 * The ID every message of the group shares, as WeChat sent it.
 */
id: string,
/**
 * How many photos and videos the sender put in the group, or 0 when the message does not say.
 * Some of them may not have arrived, or may have been recalled.
 */
count: number,
/**
 * WeChat's type for the group: 1 for photos and videos sent together, or 0 when the message
 * does not say.
 */
type: number, };
export type NativeMessage = {
/**
 * Message ID. Pass it back unchanged to routes that take a message ID.
 */
id: string,
/**
 * ID of the account the message belongs to.
 */
accountId: string,
/**
 * ID of the chat the message is in.
 */
threadId: string,
/**
 * WeChat's own ID for the message, as a string because it can exceed the largest whole number
 * JavaScript holds exactly. Null when the saved message has none.
 */
serverId: string | null,
/**
 * ID of the sender. Null for system notices and when the sender cannot be determined.
 */
senderId: string | null,
/**
 * WeChat's numeric message type, such as 1 text, 3 image, 34 voice, 43 video, 47 sticker, 48
 * location, 49 app message (links, files, quotes) and 10000 system notice.
 */
type: number,
/**
 * For app messages (type 49), the app subtype, such as 5 link, 6 file, 8 shared sticker, 19
 * forwarded chat and 57 quote reply. Null for other messages.
 */
appMessageType?: number,
/**
 * The message this one replies to: for a quote reply, and for a photo, voice note, video or
 * sticker sent as a reply when the original is found in the same chat. Null otherwise.
 */
quote?: NativeQuoteReference,
/**
 * Link card details when the message is a shared link, article, music or video card, or a
 * Channels post. Null otherwise.
 */
link?: LinkCard,
/**
 * Pin details when the message is a static location. Omitted for other messages.
 */
location?: LocationCard,
/**
 * Structured read-only summary for supported rich message types: contact cards (`42`,
 * `49/50`), passive notices (`49/17`, `49/74`, `49/87`) and group notes (`49/53`). Omitted
 * for other messages.
 */
summary?: MessageSummary,
/**
 * Read-only Mini Program card (`49/33` and `49/36`) page link metadata. Populated only on
 * single-message reads (`GET /v1/accounts/{account}/messages/{id}`), omitted on lists,
 * search, exports, events, quoted/combined cards, and other messages.
 */
miniProgram?: MiniProgramCard,
/**
 * Target chat and message for a due message reminder delivered on the reminders or service
 * notifications chat. Omitted for other messages and when recalled.
 */
reminder?: DueMessageReminder,
/**
 * The forwarded messages, when this is a Combine and Forward chat history (`49/19`, or a
 * `49/40` stub that carries one). Omitted for other messages and when the history cannot be
 * read; `body` then shows its title or an unavailable marker.
 */
chatHistory?: ChatHistory,
/**
 * The text of a voice note, once it was turned into text in WeChat or with
 * `POST /v1/accounts/{account}/messages/{id}/transcript`. Omitted for other messages.
 */
transcript?: MessageTranscript,
/**
 * The message in another language, once it was translated in WeChat or with
 * `POST /v1/accounts/{account}/messages/{id}/translation`. Omitted when there is none.
 */
translation?: MessageTranslation,
/**
 * The result of WeChat's safety check of the message, such as a shared link that WeChat wants
 * shown folded. It can arrive after the message. Omitted when WeChat sent none.
 */
security?: MessageSecurityCheck,
/**
 * Recall details. Present only when the message was recalled, in which case `body` is
 * `[Message recalled]`.
 */
recall?: NativeRecallInfo,
/**
 * The group of photos and videos this photo or video was sent in, which WeChat shows together
 * as one collage. Kept when the message is recalled. Omitted for other messages.
 */
mediaGroup?: NativeMediaGroup,
/**
 * `outgoing` when this account sent the message and `incoming` when someone else did. Null for
 * system notices and when it cannot be determined.
 */
direction: string | null,
/**
 * Readable text of the message, such as the text itself or a summary of a link, location or
 * forwarded chat. Null when there is nothing readable, for example for a photo.
 */
body: string | null,
/**
 * When the message was created, as an RFC 3339 time. Null when the saved time is missing.
 */
createdAt: string | null,
/**
 * Which members the message mentions.
 */
mentions: NativeMentions,
/**
 * Fingerprint of the saved profile data this message was read from. It changes whenever the
 * profile files change, not only when this message changes.
 */
version: string,
/**
 * Always an empty list today. Use the message's media routes to list its attachments.
 */
media: unknown[], };
export type PeerCategory = "unknown" | "system" | "group" | "business" | "openim" | "openim_customer_service";
export type PeerNamespace = "wechat" | "openim" | "openim_customer_service" | "im_chatroom" | "qy" | "weclaw" | "other";
export type PeerBusinessKind = "official_account" | "service_account" | "enterprise" | "enterprise_child" | "photo_account";
export type PeerWording = {
/**
 * The language of the text, as the number WeChat stores. Choose the language to show in your
 * app.
 */
languageId: number,
/**
 * The label text.
 */
text: string, };
export type PeerApplication = {
/**
 * The language this entry applies to, as the number WeChat stores.
 */
languageId: number,
/**
 * ID of the account type for this language. Null when none is saved.
 */
accountTypeId: string | null,
/**
 * True when the profile also holds the label for this account type and language. The label
 * itself is not returned.
 */
accountTypeCached: boolean, };
export type PeerOpenImAction = {
/**
 * The action number WeCom gives the line. Null when only its details are saved.
 */
type: number | null,
/**
 * Web address to open. Null when none is saved.
 */
url: string | null,
/**
 * Phone number to call. Null when none is saved.
 */
tel: string | null,
/**
 * Email address to write to. Null when none is saved.
 */
mailTo: string | null,
/**
 * Name of the Mini Program or account to open. Null when none is saved.
 */
name: string | null,
/**
 * Page to open in that Mini Program. Null when none is saved.
 */
pagePath: string | null, };
export type PeerOpenImCustomInfo = {
/**
 * The line's title.
 */
title: string,
/**
 * The line's text. A company wording the profile has saved replaces its ID.
 */
text: string,
/**
 * The line's icon. Null when none is saved.
 */
iconUrl: string | null,
/**
 * What tapping the line does. Absent when the line has no action.
 */
action?: PeerOpenImAction,
/**
 * Images shown with the line.
 */
imageUrls: Array<string>, };
export type PeerOpenIm = {
/**
 * ID of the WeCom application the peer belongs to. Null when none is saved.
 */
appId: string | null,
/**
 * ID of the set of labels in `wordings`. Null when none is saved.
 */
wordingId: string | null,
/**
 * Localized labels for the peer, one per language.
 */
wordings: Array<PeerWording>,
/**
 * Account type references, one per language.
 */
applications: Array<PeerApplication>,
/**
 * The custom lines the peer's company shows on their profile, in order. Empty when none are
 * saved.
 */
customInfo: Array<PeerOpenImCustomInfo>,
/**
 * The peer's Channels username. Null when none is saved.
 */
channelsUsername: string | null, };
export type ContactGender = "male" | "female";
export type PeerClassification = { category: PeerCategory, namespace: PeerNamespace,
/**
 * Numeric service type saved for a business account: 0 official account, 1 service account, 2
 * enterprise, 3 enterprise child, 5 photo account. Null for other peers and when the saved
 * values conflict.
 */
businessType: number | null, businessKind: PeerBusinessKind | null,
/**
 * Saved WeCom details, present for `openim` and `openim_customer_service` peers when the
 * profile has them. Null otherwise.
 */
openIm: PeerOpenIm | null, };
export type NativeThread = {
/**
 * Chat ID. For a direct chat it is the contact's username, and for a group it ends with
 * `@chatroom`.
 */
id: string,
/**
 * ID of the account the chat belongs to.
 */
accountId: string,
/**
 * ID of the person or group on the other side of the chat. It is the same as `id`.
 */
peerId: string,
/**
 * `direct` for a one-to-one chat, `group` for a group, and `system` for a built-in chat such
 * as File Transfer.
 */
kind: string, classification?: PeerClassification,
/**
 * Name shown for the chat: your remark if set, else the contact's nickname or the group's
 * name, else the ID.
 */
displayName: string | null,
/**
 * Number of unread messages as saved in the profile. Null when the saved data does not say.
 */
unreadCount: number | null,
/**
 * True when the chat was marked unread by hand, here or on another device, and has not been
 * read since. It doesn't change `unreadCount`. Null when the saved data does not say.
 */
markedUnread?: boolean | null,
/**
 * Number to show on the chat's unread badge, as the WeChat desktop client counts it:
 * `unreadCount`, plus one when the chat is marked unread (or 1 when it was empty and has at
 * most one unread message). Null when `unreadCount` is null.
 */
badgeCount?: number | null,
/**
 * Saved notification preference: true when the chat is muted and false when it is not. Null
 * means the profile cannot establish it.
 */
muted?: boolean | null,
/**
 * Saved pin preference: true when the chat is pinned and false when it is not. Null means the
 * profile cannot establish it.
 */
pinned?: boolean | null,
/**
 * Saved fold setting: true when the chat is folded into "Minimized Groups" and false when it
 * is not. Null means the profile cannot establish it.
 */
folded?: boolean | null,
/**
 * Version of the chat's read state. Send it as `expectedVersion` when marking the chat read;
 * the request is refused if the chat changed since.
 */
readStateVersion: string,
/**
 * Preview of the latest message. Omitted when local message data is unavailable, and null when
 * the chat has no messages.
 */
lastMessage?: NativeThreadMessage | null,
/**
 * Up to four cached group members, for drawing the group's picture. Empty for direct chats or
 * when the member list is unavailable.
 */
avatarMembers?: Array<NativeThreadAvatarMember>,
/**
 * How complete the saved history is. It currently always reports partial coverage and no local
 * message count.
 */
history: unknown, };
export type NativeThreadMessage = {
/**
 * ID of the message, the same as `id` on the full message.
 */
id: string,
/**
 * ID of the sender. Null for system notices and when the sender is unknown.
 */
senderId: string | null,
/**
 * Name of the sender, taken from the group's cached members or your contacts. Null when the
 * message has no sender or the name is unknown.
 */
senderName: string | null,
/**
 * `outgoing` when this account sent the message and `incoming` when someone else did. Null
 * when it cannot be determined.
 */
direction: string | null,
/**
 * WeChat's numeric message type, with the same values as `type` on a message.
 */
type: number,
/**
 * Plain-text preview of up to 160 characters. Media messages use labels such as Photo and
 * Sticker, and a recalled message shows its recall notice.
 */
text: string,
/**
 * Structured read-only summary of the latest message when available. Omitted otherwise.
 */
summary?: MessageSummary,
/**
 * When the message was created, as an RFC 3339 time. Null when unknown.
 */
createdAt: string | null, };
export type NativeThreadAvatarMember = {
/**
 * Member ID.
 */
id: string,
/**
 * Name to show for the member.
 */
displayName: string, };
export type ContactRegion = {
/**
 * Country or region code, such as `US` or `CN`. Null when not set.
 */
country: string | null,
/**
 * Province or state, usually its English name, such as `California`. Null when not set.
 */
province: string | null,
/**
 * City, usually its English name. Null when not set.
 */
city: string | null, };
export type ContactSourceKind = "qq_id" | "wechat_id_search" | "friend_verification" | "phone_contacts" | "group_chat" | "phone_number_search" | "contact_card" | "people_nearby" | "qr_code" | "facebook";
export type ContactSource = {
/**
 * The source code WeChat sent.
 */
code: number,
/**
 * What the code means. Null for a code the official client shows no name for.
 */
kind: ContactSourceKind | null, };
export type NativeContact = {
/**
 * Contact ID. It is the same as `username`.
 */
id: string,
/**
 * The contact's WeChat username.
 */
username: string,
/**
 * Name to show: the remark if set, else the nickname, else the username.
 */
displayName: string | null,
/**
 * The name the contact chose for themselves. Null when none is saved.
 */
nickname: string | null,
/**
 * Your private name for the contact. Null when none is saved.
 */
remark: string | null,
/**
 * The custom WeChat ID the contact chose, which they can change. Null when none is saved.
 */
alias: string | null,
/**
 * The contact's gender, as their profile shows it: from the saved profile details, or the
 * saved WeCom details for a WeCom (`@openim`) contact. Null when nothing is saved or the
 * value is neither male nor female.
 */
gender: ContactGender | null,
/**
 * Relationship evidence: `friend` when membership is established, `non_contact` when
 * known flags do not establish membership, or `unknown` when flags are unavailable.
 */
relation: string, classification?: PeerClassification,
/**
 * Current relationship settings, when available for this friend.
 */
privacy?: NativeContactPrivacySettings,
/**
 * Version to send as `expectedVersion` when changing this contact's privacy
 * or remark. It changes when the privacy or the relationship changes. A
 * WeCom contact has one too, for its remark, alongside `privacyUnavailable`.
 */
privacyVersion?: string,
/**
 * True while an accepted relationship edit is awaiting contact sync.
 */
privacyPending?: boolean,
/**
 * True while the contact is being fetched from WeChat: after this account
 * changed the remark, the private description or the remark image, or after an update the daemon couldn't read. Edits are
 * still accepted meanwhile.
 */
remarkPending?: boolean,
/**
 * Why a friend has no `privacy` or `privacyVersion`, so it can't be edited yet:
 * `contact_privacy_unresolved` (refresh the contact),
 * `ordinary_contact_required` (no privacy settings for this contact; a
 * WeCom contact still has a `privacyVersion` for its remark),
 * `profile_identity_unavailable` or `contact_flags_unresolved`.
 */
privacyUnavailable?: string,
/**
 * Whether this friend is starred. Absent for anyone who isn't a friend.
 */
starred?: boolean,
/**
 * Whether this friend is blocked (on the blacklist). Absent for anyone
 * who isn't a friend.
 */
blocked?: boolean,
/**
 * The contact's labels (tags), in the order the contact's saved list names
 * them. Empty when none are saved. A label not in the account's label list
 * (deleted, or not fetched yet) is left out, as the official client does.
 */
labels: Array<NativeContactLabelRef>,
/**
 * Where the contact says they are, as WeChat sent it. Null when not set.
 */
region: ContactRegion | null,
/**
 * The contact's "What's Up" text. Null when not set.
 */
signature: string | null,
/**
 * How the contact was added. Null when WeChat sent none.
 */
source: ContactSource | null,
/**
 * This account's private description of the contact. Null when not set.
 */
description: string | null,
/**
 * Changes when the contact's private remark image does. Null when the
 * contact has none. `GET /contacts/{id}/remark-image` returns the image.
 */
remarkImageRevision: string | null,
/**
 * When the contact was added, in RFC 3339. Null when WeChat sent no time.
 */
addedAt: string | null, };
export type NativeContactLabelRef = {
/**
 * Label ID, as in `GET /contact-labels`.
 */
id: number,
/**
 * Label name.
 */
name: string, };
export type NativeContactLabel = {
/**
 * Label ID assigned by WeChat.
 */
id: number,
/**
 * Label name.
 */
name: string,
/**
 * Position in the list WeChat last returned, from 0.
 */
sortOrder: bigint, };
export type NativeContactLabelList = {
/**
 * Every label, in `sortOrder` order.
 */
items: Array<NativeContactLabel>,
/**
 * True while a fetch from WeChat is queued: after the daemon starts, or when a
 * contact names a label not in this list. It runs once the account is
 * connected. WeChat doesn't announce label changes made on other devices;
 * `POST /contact-labels/refresh` fetches them.
 */
refreshPending: boolean, };
export type NativeContactLabelName = {
/**
 * Not blank, at most 36 UTF-16 units and none of `、，；,;`. Creating a
 * label with the name of an existing one returns that label; renaming a
 * label to another label's name is refused.
 */
name: string, };
export type NativeGroup = {
/**
 * Group ID, ending with `@chatroom`. It is the same as `roomId`.
 */
id: string,
/**
 * Group ID, the same as `id`.
 */
roomId: string, classification?: PeerClassification,
/**
 * Name to show for the group: your remark if set, else the group's name, else the ID.
 */
displayName: string | null,
/**
 * ID of the member who owns the group. Null when the saved data does not say.
 */
ownerId: string | null,
/**
 * IDs of the group's administrators. The owner is not listed unless WeChat lists them too, and
 * the field is null when the saved data cannot say.
 */
administratorIds?: Array<string> | null,
/**
 * Whether new members need approval from the owner or an administrator. Only reading a single
 * group returns it. Null in a list of groups or when the saved data does not say, and older
 * servers omit the field.
 */
joinApproval?: boolean | null,
/**
 * Whether this account may mention everyone: true for the owner and administrators and false
 * for other members. Null means permission is not established, and older servers omit the
 * field.
 */
canMentionAll?: boolean | null,
/**
 * Text of the group's current announcement. Null when there is none.
 */
announcement: string | null,
/**
 * The group's own shared name. Null when none is saved.
 */
name?: string | null,
/**
 * Your private name for the group. Null when none is saved.
 */
remark?: string | null,
/**
 * True when notifications for the group are muted and false when they are on. Null when the
 * saved data does not say.
 */
muted?: boolean | null,
/**
 * True when the group is minimized (folded) in the chat list and false when it is not. Null
 * when the saved data does not say.
 */
minimized?: boolean | null,
/**
 * True when the group is saved to Contacts, so WeChat lists it under Contacts → Groups, and
 * false when it is not. Null when the saved data does not say.
 */
savedToContacts?: boolean | null,
/**
 * True when this account is still a member of the group and false when it is not. Null when
 * the saved data does not say.
 */
isInGroup?: boolean | null,
/**
 * This account's own display name in the group. Null or omitted when it is not known.
 */
myDisplayName?: string | null, };
export type NativeGroupMember = {
/**
 * Member ID. It is the same as `username`.
 */
id: string,
/**
 * The member's WeChat username.
 */
username: string, classification?: PeerClassification,
/**
 * Name to show for the member: your remark, else their name in this group, else their
 * nickname, else their username.
 */
displayName: string | null,
/**
 * The member's own display name in this group. Null when none is saved.
 */
roomDisplayName: string | null,
/**
 * The name the member chose for themselves. Null when none is saved.
 */
nickname?: string | null,
/**
 * The custom WeChat ID the member chose, which they can change. Null when none is saved.
 */
alias?: string | null,
/**
 * Name used for this member in mention text. It comes from their name in the group or their
 * nickname, never from your private remark, and falls back to the username.
 */
mentionName?: string, };
export type NativeGroupMemberLookup = {
/**
 * ID of the group that was searched.
 */
groupId: string,
/**
 * Username that was looked up.
 */
username: string,
/**
 * `present` when the person is in the saved member list and `unconfirmed` when they are not. A
 * missing row does not prove they left, because the saved list can be incomplete.
 */
state: string,
/**
 * The member's details when `state` is `present`, otherwise null.
 */
member: NativeGroupMember | null,
/**
 * How the answer was obtained. It is currently always `cached`, meaning saved data only.
 */
coverage: string, };
export type NativeGroupCreateRequest = {
/**
 * IDs of the contacts to add, from 2 to 40, without repeats and without this account's own ID.
 */
members: Array<string>,
/**
 * Name for the new group, up to 512 bytes. Optional.
 */
name?: string, };
export type NativeContactSearchRequest = {
/**
 * Exact WeChat ID query, or the exact ID of a WeCom person (ending in `@openim`). Phone lookup
 * has not been verified.
 */
query: string,
/**
 * The `@chatroom` group a WeCom person is a member of, to find them there as the official
 * client does when their member card opens. Only for an `@openim` query: without it, an
 * `@openim` query uses the ticket saved for that person, and fails with
 * `wecom_context_required` when none is saved.
 */
groupId?: string, };
export type NativeContactSearch = {
/**
 * Display query for the discovered identity.
 */
displayName: string,
/**
 * Opaque send reference when verification material is available; null for matches without it.
 */
recipientRef: string | null,
/**
 * Unix seconds after which a new discovery is required.
 */
expiresAt: number,
/**
 * `wecom` for a WeCom (`@openim`) person, `wechat` for anyone else.
 */
source: string,
/**
 * Existing request conversation for the resolved identity, when retained locally.
 */
request: NativeContactRequest | null,
/**
 * Canonical saved contact ID when membership is established for this identity.
 */
contactId: string | null, };
export type NativeContactPrivacySettings = {
/**
 * Restrict this relationship to chats.
 */
chatsOnly: boolean,
/**
 * Hide this account's Moments posts from this person.
 */
hideMyPosts: boolean,
/**
 * Hide this person's Moments posts from this account.
 */
hideTheirPosts: boolean, };
export type NativeContactUpdate = {
/**
 * Desired relationship settings; unrelated contact flags are preserved.
 * Send one of `privacy`, `remark`, `description`, `labelIds`, `starred`
 * and `blocked` in one request.
 */
privacy?: NativeContactPrivacySettings,
/**
 * New personal remark: a string sets it, `null` clears it, and omitting
 * it keeps the current remark. Outer whitespace is removed. For a WeCom
 * contact, the operation finishes when contact sync brings the remark.
 */
remark?: string | null,
/**
 * New private description, which only this account sees: a string sets it,
 * `null` clears it, and omitting it keeps the current one. Outer
 * whitespace is removed, line breaks are kept, and the text can take 4,096
 * bytes. Only for ordinary contacts.
 */
description?: string | null,
/**
 * The contact's complete new set of labels, as IDs from
 * `GET /contact-labels`; `[]` removes all of them. The contact's `labels`
 * change when WeChat sends the contact back through contact sync. WeCom
 * contacts take no labels (`wecom_labels_unsupported`).
 */
labelIds?: Array<number>,
/**
 * Star (`true`) or unstar (`false`) the contact, ordinary or WeCom.
 * Groups can't be starred.
 */
starred?: boolean,
/**
 * Block (`true`) or unblock (`false`) the contact, ordinary or WeCom. A
 * blocked contact stays in `GET /contacts` with `blocked: true`; chat
 * history stays. Groups can't be blocked.
 */
blocked?: boolean,
/**
 * Version from the contact's `privacyVersion` on this account.
 */
expectedVersion: string, };
export type NativeContactRequestAccept = {
/**
 * Current request version returned by get/list.
 */
expectedVersion: string,
/**
 * Initial relationship privacy; omission keeps the supported default.
 */
privacy?: NativeContactPrivacySettings, };
export type NativeContactRequestSend = {
/**
 * Exact reference returned by discovery on this account.
 */
recipientRef: string,
/**
 * Greeting supplied by the owner; no automatic default is inserted.
 */
message: string,
/**
 * Initial relationship privacy; omission keeps the supported default.
 */
privacy?: NativeContactPrivacySettings, };
export type NativeContactRequestVersion = {
/**
 * Current request version returned by get/list.
 */
expectedVersion: string, };
export type NativeContactRequestMessage = {
/**
 * Original server ID as a decimal string; sent entries may use zero.
 */
serverId: string,
/**
 * Verification text, treated as untrusted display data.
 */
message: string,
/**
 * Original event time in Unix seconds.
 */
createdAt: number,
/**
 * Incoming or outgoing.
 */
direction: string, };
export type NativeContactRequest = {
/**
 * Opaque request identity.
 */
id: string,
/**
 * Saved peer identity; does not itself establish friendship.
 */
peerId: string,
/**
 * Saved contact label or retained peer identity.
 */
displayName: string,
/**
 * Incoming or outgoing current row direction.
 */
direction: string,
/**
 * Current verification text.
 */
message: string,
/**
 * Current row time in Unix seconds.
 */
updatedAt: number,
/**
 * Exact version for accept/delete preconditions.
 */
version: string,
/**
 * Whether current canonical membership establishes a contact.
 */
isContact: boolean,
/**
 * Whether the current incoming request can be accepted locally.
 */
actionable: boolean,
/**
 * Incoming request needing attention in navigation badges.
 */
attention: boolean,
/**
 * `contact`, `request_received` or `request_sent`; history is not server pending proof.
 */
state: string,
/**
 * Retained per-message verification history.
 */
history: Array<NativeContactRequestMessage>, };
export type NativeContactRequestPage = {
/**
 * Canonical request rows in update-time order.
 */
items: Array<NativePageItem<NativeContactRequest>>,
/**
 * Opaque continuation, or null after the final page.
 */
nextCursor: string | null,
/**
 * Version of this filtered result collection.
 */
sourceGeneration: string,
/**
 * Local profile coverage description.
 */
coverage: unknown,
/**
 * Incoming actionable rows needing attention across all filters.
 */
pendingIncomingCount: number,
/**
 * Event boundary of the retained list, for continuing the existing account event stream.
 */
asOfEventCursor: string, };
export type NativeContactRequestQuery = {
/**
 * Incoming or outgoing direction.
 */
direction: string | null,
/**
 * Include only current acceptance candidates when true.
 */
actionable: boolean | null,
/**
 * Match saved labels, peer identities or verification text.
 */
search: string | null,
/**
 * Page size, from 1 to 200; default 50.
 */
limit: number | null,
/**
 * Exact continuation from the same query.
 */
cursor: string | null, };
export type NativeGroupUpdate = {
/**
 * New shared group name that every member sees. It must not be blank and can be up to 512 bytes.
 */
name?: string,
/**
 * Your private name for the group, which only this account sees, up to
 * 256 bytes with no outer whitespace. An empty string clears it.
 */
remark?: string,
/**
 * True to show the group under Contacts → Groups in WeChat, false to
 * hide it there. Membership is unchanged either way.
 */
savedToContacts?: boolean, };
export type NativeGroupMembersRequest = {
/**
 * IDs of the contacts, from 1 to 40, without repeats and without this account's own ID.
 */
members: Array<string>, };
export type NativeGroupMyNameRequest = {
/**
 * The new display name, up to 512 bytes.
 */
displayName: string, };
export type NativeGroupAnnouncementRequest = {
/**
 * Announcement text, at most 2000 characters. Outer spaces and line breaks are removed; line
 * breaks inside are kept.
 */
text: string, };
export type NativeThreadNotificationsRequest = {
/**
 * True to mute the chat and false to turn its notifications back on.
 */
muted: boolean, };
export type NativeThreadPinRequest = {
/**
 * True to pin the chat and false to unpin it.
 */
pinned: boolean, };
export type NativeThreadFoldRequest = {
/**
 * True to fold the chat, which must be muted, and false to unfold it.
 */
folded: boolean, };
export type NativeTombstone = {
/**
 * ID of the removed resource.
 */
id: string,
/**
 * Always true, marking the resource as removed.
 */
deleted: true,
/**
 * Fingerprint of the saved profile data in which the resource is missing, the same value as
 * `sourceGeneration` on the page.
 */
version: string, };
export type NativePageItem<T> = T | NativeTombstone;
export type NativePage<T> = {
/**
 * The entries on this page, in list order.
 */
items: Array<NativePageItem<T>>,
/**
 * Pass it as `cursor` with the same query to get the next page. Null on the last page.
 */
nextCursor: string | null,
/**
 * Which saved databases the read covered, as `partial` (true when some could not be read) and
 * `databases` (each one with its state). It describes local data, not completeness on WeChat's
 * servers.
 */
coverage: unknown,
/**
 * Fingerprint of the saved profile data the page was read from. It changes when the profile
 * files change.
 */
sourceGeneration: string,
/**
 * Event cursor that was current when the list was first read. Resume the event stream from it
 * to catch changes made after the read.
 */
asOfEventCursor?: string,
/**
 * For streaming message search, `true` when all older matching history has been scanned and
 * `false` when older history remains (pass `nextCursor` with the same query to scan older
 * messages, even if this page returned fewer than `limit` items after reaching the scan
 * budget). Omitted on non-streaming list routes.
 */
scanComplete?: boolean, };
export type NativeOperation = {
/**
 * Operation ID.
 */
id: string,
/**
 * ID of the account the operation belongs to.
 */
accountId: string,
/**
 * What the operation does, such as `login`, `logout`, `sync`, `metadata`, `group_mutation`,
 * `message_recall` or `media-writeback`.
 */
kind: string,
/**
 * Where the operation stands, such as `queued`, `running`, `succeeded`, `failed` or
 * `cancelled`. Some kinds report more states, for example `needs_review`, or `awaiting_scan`
 * and `awaiting_approval` during a login.
 */
state: string,
/**
 * Details of the outcome. Its fields depend on `kind`, and it is empty until the operation has
 * something to report.
 */
result: unknown,
/**
 * When the operation was created, as an RFC 3339 time.
 */
createdAt: string,
/**
 * When the operation last changed, as an RFC 3339 time.
 */
updatedAt: string, };
export type NativeSendIntent = {
/**
 * Send ID, used to look the send up or cancel it.
 */
id: string,
/**
 * ID of the account that is sending.
 */
accountId: string,
/**
 * ID of the chat the message is sent to.
 */
destination: string,
/**
 * `queued`, `submitting`, `accepted` (WeChat took it), `failed` (WeChat refused it),
 * `needs_review` (the outcome is unknown, so check the chat before sending again) or
 * `cancelled`.
 */
state: string,
/**
 * ID the daemon gave the message when it submitted it to WeChat.
 */
clientId: string | null,
/**
 * WeChat's ID of the message once it was accepted, as a string. Null until then.
 */
serverId: string | null,
/**
 * Why the send failed or needs review. Null otherwise.
 */
errorCode: string | null,
/**
 * WeChat's own result code when it refused the send (`service_rejected`), such as -24.
 * Omitted otherwise.
 */
serviceCode?: number,
/**
 * ID of the saved message that represents this send, once it appears in the profile. Omitted
 * until then.
 */
localMessageId?: string,
/**
 * When the send was created, as an RFC 3339 time.
 */
createdAt: string, };
export type NativeEvent = {
/**
 * Position of the event in the log, a decimal number written as a string that only increases.
 * Pass the last one you handled as `after` to resume.
 */
cursor: string,
/**
 * Kind of event, such as `message.committed`, `message.updated`, `thread.updated`,
 * `group.updated`, `operation.updated` or `send.updated`. `interfaces/http/events.txt` lists
 * every kind; a kind not listed there may appear in a newer daemon.
 */
kind: string,
/**
 * Details of the event. The fields depend on `kind`: `interfaces/http/events.txt` lists them
 * for each consumer kind, and `NativeEventOf` types them in TypeScript.
 */
data: Record<string, unknown>,
/**
 * When the event was recorded, as an RFC 3339 time.
 */
createdAt: string, };
export type NativeIdentity = {
/**
 * Product name, `agent-wechat`.
 */
product: string,
/**
 * Backend in use, normally `native`.
 */
backend: string,
/**
 * Version of the daemon.
 */
version: string,
/**
 * Version of this HTTP API, currently 1.
 */
apiVersion: number,
/**
 * Platform the daemon was built for, as a Rust target triple such as
 * `x86_64-unknown-linux-gnu`.
 */
target?: string,
/**
 * Names of the features this daemon supports, such as `text-send` and `events`.
 */
capabilities: Array<string>, };
export type NativeStatus = {
/**
 * ID of this daemon's data directory. It is created once and kept across restarts.
 */
serverId: string,
/**
 * Path of the data directory on the daemon's host.
 */
dataDir: string,
/**
 * Process ID of the daemon.
 */
pid: number,
/**
 * Random ID created each time the daemon starts. A shutdown request must repeat it.
 */
ownershipGeneration: string,
/**
 * Identity and build of the daemon.
 */
version: NativeIdentity,
/**
 * Daemon state. It is `ready` while the daemon is serving requests.
 */
state: string,
/**
 * Capabilities and identity of the bearer token authenticating this request.
 */
auth?: NativeAuthContext, };
export type AccountSettings = {
/**
 * Largest advertised size in bytes that the daemon downloads automatically for this account,
 * from 0 to 536870912. Thumbnails and voice notes are always downloaded, and 0 limits
 * automatic downloads to those; the default is 52428800.
 */
autoDownloadMaxBytes: number, };
export type StorageUsage = {
/**
 * Total allocated size of `control.sqlite` in bytes.
 */
fileBytes: number,
/**
 * Unused freelist bytes inside `control.sqlite`.
 */
freeBytes: number,
/**
 * Per-table row and byte counts, largest first.
 */
tables: Array<StorageCount>,
/**
 * The largest runtime key families, by stored bytes.
 */
runtimeFamilies: Array<StorageCount>,
/**
 * Records retention keeps whole until they finish or expire.
 */
unresolved: Record<string, number>,
/**
 * Status and system controls (AddMsg types 51 and 10002) recorded by an
 * earlier version as keeping sync batches blocked, by form. Such
 * controls are now skipped (see `skipped_controls`), so this only lists
 * batches no retry has reached yet. Batches waiting on local work, such
 * as a group refresh, aren't listed.
 */
blockedControls: Array<BlockedControlCount>,
/**
 * Commands this build couldn't apply and skipped as handled, by form.
 * Retained samples are capped at the 32 newest per command form, 512 total,
 * and 30 days (owner decision 2026-12-10).
 */
skippedControls: Array<SkippedControlCount>,
/**
 * Number of retired idempotency key and operation ID digests kept to prevent replay.
 */
retiredKeys: number, };
export type TokenScope = "read" | "media" | "send" | "read-state" | "login" | "calls" | "admin" | "unsafe-rpc" | "unsafe-read" | "unsafe-save";
export type NativeTokenKind = "owner" | "scoped";
export type NativeAuthContext = {
/**
 * Whether this request uses the hub's owner token or a scoped API token.
 */
kind: NativeTokenKind,
/**
 * True when this token may list, create and revoke API tokens (`/v1/tokens`).
 */
canManageTokens: boolean,
/**
 * Stable ID of the scoped token. Omitted for the owner token.
 */
tokenId?: string,
/**
 * Human-readable label of the scoped token. Omitted for the owner token.
 */
tokenName?: string,
/**
 * Account IDs this token may access, or `["*"]` for every account.
 */
accounts: Array<string>,
/**
 * Permission scopes granted to this token (all standard scopes for the owner token,
 * excluding opt-in `unsafe-*` scopes).
 */
scopes: Array<TokenScope>,
/**
 * Unix time in seconds when this token expires. Omitted when it does not expire.
 */
expiresAt?: number, };
export type TokenRequest = {
/**
 * A label for the token (1 to 128 UTF-8 bytes, trimmed, no control characters).
 */
name: string,
/**
 * Account IDs the token can use, or `["*"]` for every account.
 */
accounts: Array<string>,
/**
 * Scopes the token grants: `read`, `media`, `send`, `read-state`, `login`, `calls`, `admin`,
 * or the opt-in unsafe scopes `unsafe-rpc`, `unsafe-read` and `unsafe-save`. Only the owner
 * token may mint tokens (including unsafe scopes), so refusing the owner token on `/unsafe/*`
 * is an accident guard rather than a security boundary against a holder of the owner token.
 */
scopes: Array<TokenScope>,
/**
 * Unix time in seconds when the token stops working. Omit it for no expiry.
 */
expiresAt?: number, };
export type NativeAccessToken = {
/**
 * Stable token identifier (UUID).
 */
id: string,
/**
 * Human-readable label for the token.
 */
name: string,
/**
 * Non-secret leading characters of the token for identification, when recorded.
 */
tokenPrefix?: string,
/**
 * Account IDs the token may access, or `["*"]` for every account.
 */
accounts: Array<string>,
/**
 * Permission scopes granted to this token.
 */
scopes: Array<TokenScope>,
/**
 * Unix time in seconds when the token was created, when recorded.
 */
createdAt?: number,
/**
 * Unix time in seconds when the token expires, or null if it does not expire.
 */
expiresAt: number | null,
/**
 * Unix time in seconds when the token was last accepted by the hub, when recorded.
 */
lastUsedAt?: number,
/**
 * True once the token has been revoked.
 */
revoked: boolean,
/**
 * Unix time in seconds when the token was revoked, when recorded.
 */
revokedAt?: number, };
export type NativeAccessTokenList = {
/**
 * Issued API tokens, active newest first.
 */
items: Array<NativeAccessToken>, };
export type NativeIssuedAccessToken = {
/**
 * Secret bearer token value. Returned only in this response and never stored in plaintext.
 */
token: string,
/**
 * Metadata for the newly created token.
 */
grant: NativeAccessToken, };
export type NativeRevokedAccessToken = {
/**
 * True when a token with this ID existed and is now revoked; false when no token matched.
 */
revoked: boolean, };
export type MomentsQuery = {
/**
 * List this WeChat ID's album (the account's own included) instead of the feed.
 */
author?: string,
/**
 * Continue below this post ID: the previous page's `next`.
 */
before?: string,
/**
 * Return at most this many posts, 1 to 100 (default 20).
 */
limit?: number,
/**
 * Read this page from WeChat again even when its posts are stored. The
 * first page is always read from WeChat. Cannot be combined with `search`.
 */
refresh?: boolean,
/**
 * List only the posts `author` pinned to the top of their album, newest
 * first. The first page is read from WeChat. Needs `author` and cannot be
 * combined with `search`.
 */
pinned?: boolean,
/**
 * Search saved Moments locally in `sns.db` without contacting WeChat (up
 * to 256 bytes; whitespace-separated terms must all match). Cannot be
 * combined with `refresh` or `pinned`. The name `query` is accepted too.
 */
search?: string, };
export type MomentQuery = {
/**
 * Read the post from WeChat again even when it is stored.
 */
refresh?: boolean, };
export type MomentMediaQuery = {
/**
 * `thumb` for the thumbnail (a video's cover), `full` for the photo or video (default).
 */
variant?: MomentMediaVariant,
/**
 * Short-lived multi-use stream ticket from `POST /v1/accounts/{a}/media-tickets`
 * for callers that cannot send an `Authorization` header.
 */
ticket?: string,
/**
 * When true or `1`, respond with `Content-Disposition: attachment` for saving to disk.
 */
download?: boolean,
/**
 * Optional safe attachment basename used when `download` is enabled.
 */
filename?: string, };
export type MomentMediaVariant = "thumb" | "full";
export type ContentRepresentation = "original" | "preview";
export type NativeMediaTicketRequest = { "kind": "asset",
/**
 * Media asset identifier from `/media` or `/media/lookup`.
 */
assetId: string,
/**
 * Which representation to serve (`original` or `preview`). Defaults to `original`.
 */
representation?: ContentRepresentation, } | { "kind": "moment",
/**
 * Decimal Moments post identifier.
 */
postId: string,
/**
 * Zero-based media item index (`0..64`).
 */
index: number,
/**
 * Which variant to serve (`full` or `thumb`). Defaults to `full`.
 */
variant?: MomentMediaVariant, } | { "kind": "favorite_channels",
/**
 * Positive favorite identifier from `/favorites`.
 */
favoriteId: number,
/**
 * Which variant to serve (`full` or `thumb`). Defaults to `full`.
 */
variant?: MomentMediaVariant, };
export type NativeMediaTicket = {
/**
 * 64-character lowercase hexadecimal ticket passed in `?ticket=`.
 */
ticket: string,
/**
 * Relative content URL path including `?ticket=<ticket>` and variant or representation.
 */
url: string,
/**
 * RFC 3339 UTC timestamp when this ticket expires.
 */
expiresAt: string, };
export type StorageCount = {
/**
 * Table name or runtime key family prefix.
 */
name: string,
/**
 * Number of stored rows in this table or family.
 */
rows: number,
/**
 * Stored payload bytes across those rows.
 */
bytes: number, };
export type BlockedControlCount = {
/**
 * AddMsg type, such as 51 (status) or 10002 (system).
 */
messageType: number | null,
/**
 * Status operation IDs, as a JSON array.
 */
operationIds: string | null,
/**
 * System message kind, such as `dynacfg`.
 */
systemKind: string | null,
/**
 * `group`, `excluded`, `classified` or `ordinary`.
 */
peerKind: string | null,
/**
 * Why the command is blocked.
 */
reason: string | null,
/**
 * Number of blocked commands matching this form.
 */
commands: number,
/**
 * Number of distinct sync batches blocked by this form.
 */
batches: number, };
export type SkippedControlCount = {
/**
 * Sync command ID, such as 5 (AddMsg) or 44.
 */
commandId: number | null,
/**
 * AddMsg type, such as 51 (status) or 10002 (system).
 */
messageType: number | null,
/**
 * What kind of command it was, such as `status_notification`.
 */
classification: string | null,
/**
 * Status operation IDs, as a JSON array.
 */
operationIds: string | null,
/**
 * System message kind, such as `dynacfg`.
 */
systemKind: string | null,
/**
 * `group`, `excluded`, `classified` or `ordinary`.
 */
peerKind: string | null,
/**
 * Why this build can't apply it.
 */
reason: string | null,
/**
 * Number of skipped commands matching this form.
 */
commands: number,
/**
 * Number of distinct sync batches containing this skipped form.
 */
batches: number, };
export type NativeAccountRemovalRequest = {
/**
 * Must repeat the account ID from the URL, to confirm the removal.
 */
confirmAccountId: string, };
export type NativeAccountRemoval = {
/**
 * ID of the account that was removed.
 */
accountId: string,
/**
 * True when the account was removed.
 */
removed: boolean,
/**
 * True when the account's local files were kept. They are always kept.
 */
filesRetained: boolean, };
export type NativeUploadRelease = {
/**
 * True when this request deleted the upload; false when it was already gone.
 */
released: boolean, };
export type QuotePartialSelection = {
/**
 * Exact substring of the quoted message to quote. Must be non-empty and shorter than the
 * full quoted message text.
 */
text: string,
/**
 * Zero-based occurrence index of `text` within the quoted message. Optional when `text`
 * appears once; required when `text` appears more than once.
 */
occurrence?: number, };
export type QuoteSendReference = {
/**
 * ID of the saved message to quote, copied from `id` on the message. Optional when
 * `serverId` is given.
 */
messageId?: string,
/**
 * Exact server ID of the quoted message, copied as a string from `serverId`. Optional when
 * `messageId` is given; when both are given, the request is refused if they do not match.
 */
serverId?: string,
/**
 * Optional substring selection within a text-bearing quoted message. Supported on text,
 * photo, video, media-batch, and sticker replies; rejected on voice replies.
 */
partial?: QuotePartialSelection, };
export type TextMentionPosition = {
/**
 * UTF-16 offset in the text where the mention starts, at the `@` character.
 */
start: number,
/**
 * UTF-16 offset just past the end of the mention. The mention includes its closing space
 * character (U+2005).
 */
end: number,
/**
 * Which `userIds` entry this mention stands for, counting from 0. Use 0 when mentioning
 * everyone.
 */
index: number, };
export type TextMentions = {
/**
 * IDs of the members to mention, at most 128 and without repeats. Leave out when `all` is
 * true.
 */
userIds?: Array<string>,
/**
 * True to mention everyone. Only the group owner and administrators can do this.
 */
all?: boolean,
/**
 * Where each mention sits inside `text`, so it shows inline. Without positions the names are
 * placed before the text, and when given, every mentioned member needs at least one position.
 */
positions?: Array<TextMentionPosition>, };
export type NativeTextSendRequest = {
/**
 * ID of the chat to send to.
 */
threadId: string,
/**
 * The message text. A quote reply can hold up to 16 KiB and other text up to 64 KiB, including
 * mention names.
 */
text: string,
/**
 * The saved message this text replies to. The token also needs the `read` scope.
 */
quote?: QuoteSendReference,
/**
 * Group members to mention. Only allowed when sending to a group.
 */
mentions?: TextMentions, };
export type ShareSendRequest = { "kind": "share",
/**
 * ID of the chat to send to.
 */
threadId: string,
/**
 * Card title. It must not be blank.
 */
title: string,
/**
 * Address the card opens. It must be an http or https address.
 */
url: string,
/**
 * Text shown under the title. Optional.
 */
description?: string,
/**
 * Address of a preview image for the card. It must be an http or https address without a
 * port or fragment.
 */
thumbnailUrl?: string, } | { "kind": "music" } & MusicSendRequest;
export type MusicSendRequest = {
/**
 * ID of the chat to send to.
 */
threadId: string,
/**
 * `3` for a song card (the default) or `76` for a music-video card. The official Linux
 * client can't send or show a music-video card, so how one looks to the recipient is
 * unverified.
 */
subtype?: number,
/**
 * Card title. It must not be blank.
 */
title: string,
/**
 * Address the card opens. It must be an http or https address.
 */
url: string,
/**
 * Singer. Optional.
 */
singer?: string,
/**
 * Album name. Optional.
 */
album?: string,
/**
 * Cover image address: an http or https address without a port, a fragment or a private IP
 * address. It is also the card's thumbnail address. Optional.
 */
coverUrl?: string,
/**
 * Audio stream the card plays. Optional.
 */
dataUrl?: string,
/**
 * Lower-bitrate audio stream. Optional.
 */
lowDataUrl?: string,
/**
 * Lower-bandwidth page address. Optional.
 */
lowUrl?: string,
/**
 * App ID (letters, digits, `_` and `-`). WeChat shows the icon and name registered under it
 * below the card, and no footer without one. Optional.
 */
appId?: string,
/**
 * Song ID in the source app. Optional.
 */
mid?: string,
/**
 * Song length, written as given to the card's `musicDuration`. Its unit is set by the source
 * app and has not been verified. Optional.
 */
duration?: number,
/**
 * Lyrics. Optional.
 */
lyric?: string,
/**
 * Channels object ID of the music video. Required on a music-video card.
 */
mvObjectId?: string,
/**
 * Channels nonce ID of the music video. Required on a music-video card.
 */
mvNonceId?: string,
/**
 * Channels nickname of the music video's maker. Optional.
 */
mvMakerNickname?: string,
/**
 * Channels username of the music video's maker. Optional.
 */
mvMakerUsername?: string,
/**
 * Address that operates the music video. Optional.
 */
mvOperationUrl?: string, };
export type ContactCardSendRequest = { "kind": "contact_card",
/**
 * ID of the chat to send to.
 */
threadId: string,
/**
 * Contact username to share (`"self"` for the signed-in account, a `wxid_*` contact,
 * or a `gh_*` Official Account).
 */
contactId: string, };
export type LocationSendRequest = { "kind": "location",
/**
 * ID of the chat to send to.
 */
threadId: string,
/**
 * Latitude in degrees, from -90 to 90.
 */
latitude: number,
/**
 * Longitude in degrees, from -180 to 180.
 */
longitude: number,
/**
 * The system the coordinates are in, `wgs84` when left out. Numbers copied from WeChat,
 * Tencent Maps or Amap are `gcj02` and are sent unchanged; WGS-84 ones in mainland China
 * are converted, so the pin lands on the same spot.
 */
coordinateSystem?: LocationCoordinateSystem,
/**
 * Place name shown on the pin, one line of at most 4096 bytes.
 */
name: string,
/**
 * Address line shown below the name, one line of at most 4096 bytes. The name is shown
 * there too when this is left out.
 */
address?: string, };
export type PatSendRequest = { "kind": "pat",
/**
 * ID of the chat.
 */
threadId: string,
/**
 * Account ID of the member to pat. Your own ID pats yourself.
 */
userId: string,
/**
 * Saved message whose sender you are patting, as when you right-click
 * its avatar. Defaults to that member's latest message in the chat.
 */
referenceMessageId?: string, };
export type MessageForwardMode = "separate" | "combine";
export type MessageForwardRequest = {
/**
 * Target chat ID (`wxid_*`, `@chatroom`, `filehelper`, etc.).
 */
destination: string,
/**
 * Ordered, non-empty list of local opaque message IDs to forward (1..=100, unique).
 */
messageIds: Array<string>,
/**
 * Optional source chat ID guard. When provided, every referenced message must belong to this thread.
 */
sourceThreadId?: string,
/**
 * Forwarding mode (`separate` or `combine`).
 */
mode: MessageForwardMode,
/**
 * Optional chat-history title override for `combine` mode. Rejected when `mode` is `separate`.
 */
title?: string,
/**
 * Optional trailing comment message sent after the forwarded message(s).
 */
note?: string, };
export type MessageForwardItemOutcome = {
/**
 * Zero-based sequential step index within this forward operation.
 */
index: number,
/**
 * Step kind: `message`, `combined_record`, or `note`.
 */
kind: string,
/**
 * Source message IDs represented by this outgoing step (empty for a trailing `note`).
 */
sourceMessageIds: Array<string>,
/**
 * Current item state: `queued`, `submitting`, `accepted`, `failed`, `cancelled`, or `needs_review`.
 */
state: string,
/**
 * Persisted client message identifier used for submission and correlation.
 */
clientId: string,
/**
 * Server-assigned message ID once WeChat accepts the step, or null until accepted.
 */
serverId: string | null,
/**
 * Projected local message ID in the official profile once written, or null until projected.
 */
localMessageId: string | null,
/**
 * Machine-readable error code when this item failed or needs review, or null otherwise.
 */
errorCode: string | null, };
export type MessageForwardResult = {
/**
 * Target chat ID that received or will receive the forwarded message(s).
 */
destination: string,
/**
 * Source chat ID guard or resolved source thread when all messages share one thread.
 */
sourceThreadId: string | null,
/**
 * Forwarding mode (`separate` or `combine`).
 */
mode: MessageForwardMode,
/**
 * Ordered source message IDs requested for forwarding.
 */
messageIds: Array<string>,
/**
 * True when some steps were accepted while a later step failed, was cancelled, or needs review.
 */
partial: boolean,
/**
 * Aggregate remote submission state: `not_attempted`, `unknown`, `accepted`, `partial`, or `rejected`.
 */
remoteOutcome: string,
/**
 * Official-profile writeback status: `pending`, `complete`, `partial`, or `not_applicable`.
 */
profileProjection: string,
/**
 * Optional machine-readable error or status code for the overall operation.
 */
code?: string,
/**
 * True when a `needs_review` operation was expired by retention without further network I/O.
 */
reviewExpired?: boolean,
/**
 * Ordered per-step outcomes matching each outgoing message and optional trailing note.
 */
items: Array<MessageForwardItemOutcome>, };
export type DownloadQuality = "original" | "standard";
export type DownloadPackaging = "single_file" | "zip";
export type DownloadBundleState = "preparing" | "ready" | "failed" | "cancelled";
export type DownloadBundleReason = "no_downloadable_items" | "download_finalize_failed";
export type DownloadItemKind = "text" | "image" | "video" | "file" | "voice" | "sticker";
export type DownloadVariant = "text" | "original" | "standard" | "normal" | "thumbnail" | "encoded";
export type DownloadItemState = "ready" | "needs_fetch" | "queued" | "downloading" | "fallback_ready" | "skipped" | "failed" | "cancelled";
export type DownloadItemReason = "media_expired" | "media_not_cached" | "media_disconnected" | "unsupported_media" | "media_unavailable" | "media_transfer_failed" | "media_integrity_failed" | "media_cancelled";
export type DownloadFallbackReason = "original_not_offered" | "original_expired" | "original_failed" | "original_not_cached" | "standard_unavailable";
export type MessageDownloadRequest = {
/**
 * Ordered, unique opaque local message IDs to download (1..=100).
 */
messageIds: Array<string>,
/**
 * Optional source chat ID guard. When provided, every referenced message must belong to this chat.
 */
sourceThreadId?: string,
/**
 * Preferred quality (`original` by default, with automatic fallback; or `standard`).
 */
quality?: DownloadQuality,
/**
 * When true, never start WeChat media transfers; use only rendered text and already-cached bytes.
 */
cachedOnly?: boolean, };
export type MessageDownloadItem = {
/**
 * Opaque local message ID.
 */
messageId: string,
/**
 * Logical message kind.
 */
kind: DownloadItemKind,
/**
 * Entry path inside the ZIP archive (or raw filename for single-file downloads), or null when skipped/failed.
 */
archivePath: string | null,
/**
 * Variant requested under the chosen quality policy.
 */
requestedVariant: DownloadVariant,
/**
 * Variant actually selected or used, or null when no downloadable copy exists.
 */
resolvedVariant: DownloadVariant | null,
/**
 * Why a fallback variant was chosen, or null when the requested variant was used.
 */
fallbackReason: DownloadFallbackReason | null,
/**
 * Current state of this item.
 */
state: DownloadItemState,
/**
 * Known or advertised size in bytes, or null when the sender omitted size metadata.
 */
estimatedBytes: number | null,
/**
 * True when `estimatedBytes` is known; false when the size is unknown until retrieved.
 */
sizeKnown: boolean,
/**
 * Exact verified size in bytes once ready, or null until ready.
 */
actualBytes: number | null,
/**
 * Bytes transferred so far for this item.
 */
completedBytes: number,
/**
 * Media asset ID backing this item when it is a media attachment.
 */
assetId: string | null,
/**
 * Active or finished media transfer job ID when a transfer was started.
 */
jobId: string | null,
/**
 * Machine-readable reason when skipped or failed, or null otherwise.
 */
reason: DownloadItemReason | null, };
export type MessageDownloadSummary = {
/**
 * Total selected messages inspected.
 */
totalItems: number,
/**
 * Number of items that will be or were included in the download.
 */
includedItems: number,
/**
 * Number of items skipped because they are expired, unsupported, or uncached under `cachedOnly`.
 */
skippedItems: number,
/**
 * Number of items that failed retrieval with no usable fallback.
 */
failedItems: number,
/**
 * Number of items using a fallback variant instead of the requested variant.
 */
fallbackItems: number,
/**
 * Sum of bytes already cached locally (plus rendered text).
 */
cachedBytes: number,
/**
 * Sum of known advertised bytes that must be retrieved from WeChat.
 */
fetchBytes: number,
/**
 * Number of included items whose size is unknown until retrieved.
 */
unknownSizeCount: number,
/**
 * Number of items that require a WeChat media transfer.
 */
fetchCount: number, };
export type DownloadOriginalUpgrade = {
/**
 * Number of selected items that offer a higher-quality original copy.
 */
upgradableCount: number,
/**
 * Additional known bytes required by choosing `original` over `standard`.
 */
additionalBytes: number,
/**
 * Number of upgradable originals whose advertised size is unknown.
 */
unknownSizeCount: number, };
export type MessageDownloadPreview = {
/**
 * Suggested filename for the downloaded file or ZIP archive.
 */
suggestedFilename: string,
/**
 * Whether this download will stream one raw file or a ZIP archive.
 */
packaging: DownloadPackaging,
/**
 * Effective quality policy used to build this preview.
 */
quality: DownloadQuality,
/**
 * Whether `messages.txt` will be included when `packaging` is `zip`.
 */
includesTextFile: boolean,
/**
 * Aggregate counts and estimated byte totals.
 */
summary: MessageDownloadSummary,
/**
 * Precomputed upgrade delta for toggling original files on or off.
 */
originalUpgrade: DownloadOriginalUpgrade,
/**
 * Ordered per-message preview items in chronological order.
 */
items: Array<MessageDownloadItem>, };
export type MessageDownload = {
/**
 * Opaque ephemeral download bundle ID.
 */
id: string,
/**
 * ID of the account this download belongs to.
 */
accountId: string,
/**
 * Current bundle lifecycle state.
 */
state: DownloadBundleState,
/**
 * Output packaging (`single_file` or `zip`).
 */
packaging: DownloadPackaging,
/**
 * Requested quality policy.
 */
quality: DownloadQuality,
/**
 * Suggested filename for saving the downloaded response.
 */
suggestedFilename: string,
/**
 * Exact byte length of `/content` once `state` is `ready`, or null beforehand.
 */
contentBytes: number | null,
/**
 * MIME type of `/content` once `state` is `ready`, or null beforehand.
 */
contentType: string | null,
/**
 * Aggregate bytes ready or transferred so far across all included items.
 */
completedBytes: number,
/**
 * Aggregate known total bytes across included items, or null if any included item size is unknown.
 */
totalBytes: number | null,
/**
 * Aggregate item and byte summary.
 */
summary: MessageDownloadSummary,
/**
 * Ordered per-message progress and resolution records.
 */
items: Array<MessageDownloadItem>,
/**
 * Machine-readable error code when `state` is `failed`, or null otherwise.
 */
reason: DownloadBundleReason | null,
/**
 * When the download bundle was created, as an RFC 3339 timestamp.
 */
createdAt: string,
/**
 * When the download bundle last changed, as an RFC 3339 timestamp.
 */
updatedAt: string,
/**
 * When this ephemeral bundle expires if unused, as an RFC 3339 timestamp.
 */
expiresAt: string, };
export type NativeRecallRequest = {
/**
 * The message's `serverId`, copied as a string. The recall is refused if it does not match the
 * message in the URL.
 */
serverId: string, };
export type RecallTarget = {
/**
 * ID of the saved message.
 */
messageId: string,
/**
 * The message's `serverId`, copied as a string. The recall is refused if it does not match the
 * saved message.
 */
serverId: string, };
export type NativeRecallBatchRequest = {
/**
 * The messages to recall, all in the same chat: 1 to 100, each named once. If any of them can't
 * be found or its `serverId` doesn't match, nothing is recalled.
 */
messages: Array<RecallTarget>, };
export type NativeRecallBatch = {
/**
 * One operation per message, in the order of the request. Poll each one: messages of the same
 * batch can end differently.
 */
items: Array<NativeOperation>, };
export type TransferActionOutcome = "done" | "refused" | "settled" | "unknown";
export type TransferActionResult = {
/**
 * The transfer message the action was for.
 */
messageId: string,
/**
 * How the action ended.
 */
outcome: TransferActionOutcome,
/**
 * Whether the accept or refuse request was sent to WeChat.
 */
sent: boolean,
/**
 * The transfer's status from WeChat's last answer. Omitted when no status
 * query was answered.
 */
transferStatus?: TransferStatus,
/**
 * Why WeChat refused, for a `refused` outcome. Omitted otherwise.
 */
refusal?: TransferRefusal,
/**
 * WeChat's base result code when it refused the action there, for example
 * a sign-in problem. Omitted otherwise.
 */
serviceCode?: number,
/**
 * WeChat's result code for a refused action. Omitted otherwise.
 */
retcode?: string,
/**
 * WeChat's message for a refused action, in the account's language.
 * Omitted when WeChat sent none.
 */
errorMessage?: string, };
export type TransferRefusal = "real_name_required" | "other";
export type RedPacketKind = "direct" | "lucky_draw" | "exclusive" | "other";
export type RedPacketOpenOutcome = "done" | "settled" | "refused" | "unknown";
export type RedPacketRefusal = "real_name_required" | "intercepted" | "phone_required" | "other";
export type RedPacketQuery = {
/**
 * When true, fetch receipt details (`qrydetailwxhb`) instead of stopping
 * at the cover check.
 */
detail?: boolean,
/**
 * Record offset for loading another page of claim records.
 */
offset?: number,
/**
 * Opaque server timestamp from the previous page's `beforeTimestamp`,
 * required when `offset` is set.
 */
beforeTimestamp?: string,
/**
 * Maximum number of claim records to request (1 to 50; defaults to 11).
 */
limit?: number, };
export type RedPacketClaimRecord = {
/**
 * Recipient display name returned by WeChat.
 */
recipientName: string,
/**
 * Recipient WeChat username when supplied by WeChat.
 */
recipientUsername?: string,
/**
 * Claimed amount in fen (1/100 yuan).
 */
amountCents: number,
/**
 * Claim timestamp text returned by WeChat.
 */
receivedAtText?: string,
/**
 * Server badge text such as luckiest draw when present.
 */
gameTips?: string,
/**
 * Optional greeting answer when present.
 */
answer?: string, };
export type RedPacketDetail = {
/**
 * Amount received by this account in fen (1/100 yuan), or 0 if not claimed.
 */
amountCents: number,
/**
 * Number of red packets claimed so far.
 */
receivedCount: number,
/**
 * Total amount claimed so far in fen (1/100 yuan).
 */
receivedAmountCents: number,
/**
 * Total number of red packets in this envelope.
 */
totalCount: number,
/**
 * Total red packet amount in fen (1/100 yuan), or 0 when hidden.
 */
totalAmountCents: number,
/**
 * Summary heading returned by WeChat, when present.
 */
headTitle?: string,
/**
 * Deposit destination wording returned by WeChat, when present.
 */
changeWording?: string,
/**
 * Claim records on this page.
 */
records: Array<RedPacketClaimRecord>,
/**
 * Next record offset when more claim records can be loaded.
 */
nextOffset?: number,
/**
 * Opaque server timestamp to send with `nextOffset` to load more records.
 */
beforeTimestamp?: string, };
export type RedPacketView = {
/**
 * The red packet message ID.
 */
messageId: string,
/**
 * Red packet kind (`direct`, `lucky_draw`, `exclusive`, or `other`).
 */
kind: RedPacketKind,
/**
 * Current display status derived from WeChat's reply.
 */
redPacketStatus: RedPacketStatus,
/**
 * Whether this account can currently open the red packet.
 */
canOpen: boolean,
/**
 * Whether receipt details can be viewed for this red packet.
 */
canViewDetails: boolean,
/**
 * Whether this account sent the red packet.
 */
isSender: boolean,
/**
 * Sender display name returned by WeChat, when present.
 */
senderName?: string,
/**
 * Sender WeChat username when supplied by WeChat.
 */
senderUsername?: string,
/**
 * Red packet greeting, when present.
 */
wishing?: string,
/**
 * Server status wording shown on the cover, when present.
 */
statusMessage?: string,
/**
 * Extra cover wording returned by WeChat, when present.
 */
extraMessage?: string,
/**
 * Receipt totals and claim records when details were requested or the
 * cover was skipped (for example already opened or own direct red packet).
 */
detail?: RedPacketDetail, };
export type RedPacketOpenResult = {
/**
 * The red packet message ID.
 */
messageId: string,
/**
 * How the open attempt ended.
 */
outcome: RedPacketOpenOutcome,
/**
 * Whether `openwxhb` was actually sent to WeChat.
 */
sent: boolean,
/**
 * Red packet kind when known.
 */
kind?: RedPacketKind,
/**
 * Red packet status from WeChat's latest answer, when known.
 */
redPacketStatus?: RedPacketStatus,
/**
 * Sender display name when present.
 */
senderName?: string,
/**
 * Sender WeChat username when present.
 */
senderUsername?: string,
/**
 * Red packet greeting when present.
 */
wishing?: string,
/**
 * Server status message when present.
 */
statusMessage?: string,
/**
 * Plain-text system notice returned by WeChat after claiming, when present.
 */
systemMessage?: string,
/**
 * Receipt totals and claim records when available.
 */
detail?: RedPacketDetail,
/**
 * Why WeChat refused, for a `refused` outcome.
 */
refusal?: RedPacketRefusal,
/**
 * Outer WeChat service code when non-zero.
 */
serviceCode?: number,
/**
 * Inner WeChat Pay `retcode` when non-zero.
 */
retcode?: number,
/**
 * WeChat's refusal message, in the account's language, when present.
 */
errorMessage?: string, };
export type MessageReminder = {
/**
 * ID WeChat gave the reminder.
 */
id: string,
/**
 * ID of the chat the message is in.
 */
threadId: string,
/**
 * Name of the chat, or null when WeChat didn't send one.
 */
threadName: string | null,
/**
 * The message's `serverId`.
 */
serverId: string,
/**
 * The line of text the reminder shows for the message.
 */
text: string,
/**
 * When it reminds, as an RFC 3339 time.
 */
remindAt: string,
/**
 * When it was set, as an RFC 3339 time. Null for one that was just added.
 */
createdAt: string | null, };
export type MessageReminderList = {
/**
 * Reminders set on this account from any device.
 */
items: Array<MessageReminder>, };
export type MessageReminderRemoval = {
/**
 * ID of the reminder that was removed.
 */
id: string, };
export type MessageReminderRequest = {
/**
 * ID of the message to be reminded of.
 */
messageId: string,
/**
 * When to remind, as an RFC 3339 time more than five minutes ahead.
 */
remindAt: string, };
export type MessageTranslationRequest = {
/**
 * Language to translate to: `zh_CN`, `zh_TW`, `zh_HK`, `en`, `id`, `ms`, `es`, `ko`, `it`,
 * `ja`, `pt`, `ru`, `th`, `vi`, `ar`, `tr`, `de` or `fr`. Any other is refused.
 */
to: string, };
export type MessageTranslation = {
/**
 * Who made the translation: `wechat` for WeChat's own. Accept values you don't know, because
 * others may be added.
 */
provider: "wechat" | (string & {}),
/**
 * The translated text.
 */
text: string,
/**
 * Language of `text`, as WeChat names it, such as `en` or `zh_CN`. Empty when the saved
 * message doesn't say.
 */
to: string, };
export type MessageTranslationRemoval = {
/**
 * ID of the message.
 */
messageId: string, };
export type MessageSecurityCheck = {
/**
 * WeChat's `fold-reduce` value. It is 1 for a shared link that WeChat wants shown folded.
 * Omitted when WeChat sent none.
 */
foldReduce?: number,
/**
 * WeChat's `block-range` value. Omitted when WeChat sent none.
 */
blockRange?: number,
/**
 * WeChat's `risk-file-flag` value, set for a file WeChat flags as risky. Only 0 has been seen
 * live; omitted when WeChat sent none.
 */
riskFileFlag?: number,
/**
 * Page with WeChat's warning about the message. Only empty values have been seen live;
 * omitted when empty or absent.
 */
riskWarningUrl?: string, };
export type TranscriptStatus = "done" | "failed";
export type MessageTranscript = {
/**
 * Who made the transcript: `wechat` for WeChat's own transcription. Accept values you don't
 * know, because others may be added.
 */
provider: "wechat" | (string & {}),
/**
 * `done` when `text` is what the note says. `failed` when there is no text: no speech was
 * heard, or the last attempt failed. It can be asked for again.
 */
status: TranscriptStatus,
/**
 * The recognised text. Empty when `status` is `failed`.
 */
text: string, };
export type NativeTransferQuery = {
/**
 * Only transfers this account sent, or only those sent to it.
 */
direction: TransferDirection | null, };
export type NativeTransfer = {
/**
 * Whether this account sent the transfer or received it.
 */
direction: TransferDirection,
/**
 * When the transfer stops being claimable and goes back to the payer. Null when unknown.
 */
expiresAt: string | null,
/**
 * The transfer's request message, with its amount and memo in the summary. Accept or refuse a
 * received transfer through this message's ID.
 */
message: NativeMessage, };
export type NativeTransferPage = {
/**
 * The pending transfers.
 */
items: Array<NativeTransfer>, };
export type TransferDirection = "sent" | "received";
export type NativeReadRequest = {
/**
 * The chat's `readStateVersion` from when you read it. The request is refused if the chat has
 * changed since.
 */
expectedVersion: string, };
export type ThreadUnreadSyncState = "accepted" | "rejected" | "failed";
export type ThreadUnreadMark = {
/**
 * ID of the chat.
 */
threadId: string,
/**
 * True: the chat is marked unread in the profile.
 */
markedUnread: boolean,
/**
 * The chat's new read-state version, to send when marking it read.
 */
readStateVersion: string,
/**
 * Outcome of telling the account's other devices.
 */
remoteSync: ThreadUnreadSyncState,
/**
 * WeChat's service code for the notification, or null when there was no reply.
 */
serviceCode: number | null, };
export type TypingMode = "typing" | "recording";
export type TypingSendRequest = {
/**
 * True to start or refresh the indicator; false to clear it immediately.
 */
active: boolean,
/**
 * Indicator kind: `typing` (default) or `recording`.
 */
mode?: TypingMode, };
export type TypingDeliveryStatus = "sent" | "unsupported_thread" | "ticket_unavailable" | "disconnected";
export type TypingUpdate = {
/**
 * Target conversation ID.
 */
threadId: string,
/**
 * Whether the request asked to show (`true`) or clear (`false`) the indicator.
 */
active: boolean,
/**
 * Indicator mode that was requested.
 */
mode: TypingMode,
/**
 * True when the typing frame was submitted to WeChat.
 */
delivered: boolean,
/**
 * Outcome status explaining delivery or why the request was skipped.
 */
status: TypingDeliveryStatus, };
export type NativeForgetRequest = {
/**
 * Must be true. It confirms that the credentials should be deleted.
 */
confirm: boolean, };
export type NativeMediaWritebackRequest = {
/**
 * How many saved media records to repair in this request, from 1 to 100.
 */
limit: number, };
export type NativeMediaJobRetryRequest = {
/**
 * True to reuse the upload a send job already finished instead of uploading again. The
 * retry-completed-upload route requires true here.
 */
reuseCompletedUpload?: boolean, };
export type OfficialProfileRequest = {
/**
 * Absolute path on the daemon's host to a home folder containing `xwechat_files`, to that
 * folder, or to one account's folder. When omitted, the daemon searches only its own home
 * folder.
 */
path: string | null,
/**
 * ID of the account expected to own this profile. The request is refused if the profile is not
 * already attached to that account.
 */
accountId: string | null, };
export type OfficialProfileSelection = {
/**
 * ID of the account that uses the profile.
 */
accountId: string,
/**
 * Path of the attached profile on the daemon's host.
 */
profilePath: string,
/**
 * `official`, meaning the profile is used in place and not copied.
 */
storageMode: string,
/**
 * True when the profile holds saved login details that can sign in without a QR code.
 */
savedDeviceLoginAvailable: boolean, };
export type LoginStrategy = "auto" | "saved-device" | "qr";
export type QrRefreshMode = "auto" | "manual";
export type QrRefresh = {
/**
 * Whether an expired QR code that nobody scanned is replaced automatically. The default is
 * `auto`.
 */
mode: QrRefreshMode,
/**
 * How many times to replace an expired QR code automatically, from 0 to 3. The default is 3.
 */
maxRefreshes: number, };
export type LoginRequest = {
/**
 * How to sign in. The default is `auto`.
 */
strategy: LoginStrategy,
/**
 * How an expired QR code is replaced.
 */
qrRefresh: QrRefresh,
/**
 * Whether a QR code may be shown. When false, only a saved login can be used. The default is
 * true.
 */
allowQr: boolean,
/**
 * True to skip the saved login and use a QR code, the same as strategy `qr`. The default is
 * false.
 */
forceQr: boolean,
/**
 * How long to wait for the sign-in to finish, from 10 to 900 seconds. The default is 300.
 */
timeoutSeconds: number,
/**
 * Deprecated and ignored; set `computerName` in `server/config.toml` or
 * `AGENT_WECHAT_COMPUTER_NAME` on the daemon instead.
 */
computerName?: string, };
export type MediaKind = "image" | "file" | "video" | "voice" | "sticker";
export type MediaVariant = "best" | "thumbnail" | "standard" | "original" | "normal" | "encoded";
export type VideoSendQuality = "normal" | "original";
export type ImageSendQuality = "standard" | "original";
export type MediaTransferRequest = {
/**
 * ID of the message to download from. It must match the message ID in the URL.
 */
messageId: string,
/**
 * ID of the specific attachment to download. When null, the daemon picks the attachment that
 * matches `quality`.
 */
assetId: string | null,
/**
 * Which copy to download. The default is `best`.
 */
quality: MediaVariant, };
export type FavoriteMediaTransferRequest = {
/**
 * ID of the specific attachment to download. When null, the daemon picks the attachment that
 * matches `quality`.
 */
assetId: string | null,
/**
 * Which copy to download. The default is `best`.
 */
quality: MediaVariant, };
export type MediaSendRequest = {
/**
 * ID of the chat to send to.
 */
threadId: string,
/**
 * What to send. Stickers cannot be sent.
 */
kind: MediaKind,
/**
 * ID of the uploaded source to send, as returned by the upload route.
 */
sourceId: string,
/**
 * ID of an uploaded JPEG to use as the standard-size copy of an image instead of generating
 * one. Only valid for image sends.
 */
standardSourceId: string | null,
/**
 * ID of an uploaded JPEG to use as the thumbnail instead of generating one. Only valid for
 * image and video sends.
 */
thumbnailSourceId: string | null,
/**
 * Length of a video in seconds, from 1 to 3600. Optional, because the daemon measures the
 * video itself.
 */
playSeconds: number | null,
/**
 * Length of a voice note in milliseconds. Optional, because the daemon measures the audio
 * itself.
 */
durationMs: number | null,
/**
 * How to send a video, `normal` by default or `original`. Only valid for video sends.
 */
videoQuality?: VideoSendQuality,
/**
 * `original` includes a full-resolution original; `standard`, the default, offers only
 * compressed standard and thumbnail copies. Only valid for image sends.
 */
imageQuality?: ImageSendQuality,
/**
 * Reply to an earlier saved message in the same chat. Valid for image, video and voice sends.
 */
quote?: QuoteSendReference, };
export type MediaBatchSendKind = "media_batch";
export type MediaBatchSendRequest = {
/**
 * Must be `media_batch`.
 */
kind: MediaBatchSendKind,
/**
 * ID of the chat to send to.
 */
threadId: string,
/**
 * Show the items together as one set, as WeChat's option to show photos merged after
 * sending does. Needs at least 3 items. False when omitted.
 */
asSet?: boolean,
/**
 * Reply to an earlier saved message in the same chat. Only the first item carries the reply
 * reference, as in the official client.
 */
quote?: QuoteSendReference,
/**
 * The images and videos to send, 2 to 99, in the order they are sent.
 */
items: Array<MediaBatchItem>, };
export type MediaBatchItem = {
/**
 * `image` or `video`.
 */
kind: MediaKind,
/**
 * ID of the uploaded source to send, as returned by the upload route.
 */
sourceId: string,
/**
 * ID of an uploaded JPEG to use as the standard-size copy of an image instead of generating
 * one. Only valid for images.
 */
standardSourceId?: string,
/**
 * ID of an uploaded JPEG to use as the thumbnail instead of generating one.
 */
thumbnailSourceId?: string,
/**
 * Length of a video in seconds, from 1 to 3600. Optional, because the daemon measures the
 * video itself.
 */
playSeconds?: number,
/**
 * How to send a video, `normal` by default or `original`. Only valid for videos.
 */
videoQuality?: VideoSendQuality,
/**
 * `original` includes a full-resolution original; `standard`, the default, offers only
 * compressed standard and thumbnail copies. Only valid for images.
 */
imageQuality?: ImageSendQuality, };
export type MediaBatchResult = {
/**
 * IDs of the messages sent so far, in item order.
 */
messageIds: Array<string>,
/**
 * The set the items are shown in, when the batch was sent with `asSet`. Null otherwise.
 */
mediaGroup: MediaBatchGroup | null,
/**
 * What happened to each item, in request order.
 */
items: Array<MediaBatchItemOutcome>, };
export type MediaBatchGroup = {
/**
 * ID that every item of the set carries.
 */
id: string,
/**
 * Number of items in the set.
 */
count: number, };
export type MediaBatchItemOutcome = {
/**
 * Position of the item in the request, from 0.
 */
index: number,
/**
 * `image` or `video`.
 */
kind: MediaKind,
/**
 * ID of the uploaded source the item sends.
 */
sourceId: string,
/**
 * ID of the item's own `send` job. Null until the item is queued.
 */
jobId: string | null,
/**
 * Where the item stands.
 */
state: MediaBatchItemState,
/**
 * WeChat's ID of the sent message once WeChat accepted it. Null until then.
 */
serverMessageId: string | null,
/**
 * ID of the sent message in the profile, once it is there. Null until then.
 */
messageId: string | null,
/**
 * Error code when the item failed, was cancelled or needs review. Null otherwise.
 */
reason: string | null,
/**
 * True when retrying the batch sends this item again.
 */
retryable: boolean, };
export type MediaBatchItemState = "pending" | "sending" | "accepted" | "failed" | "cancelled" | "needs_review";
export type MediaImagePreview = {
/**
 * SHA-256 of the original image bytes this preview was made from.
 */
sourceSha256: string,
/**
 * MIME type of the preview.
 */
contentType: string,
/**
 * Size of the preview in bytes.
 */
byteLength: number,
/**
 * SHA-256 of the preview bytes, as lowercase hex.
 */
sha256: string,
/**
 * File name of the preview.
 */
filename: string,
/**
 * Path on the daemon to fetch the preview from.
 */
contentUrl: string, };
export type MediaAsset = {
/**
 * Attachment ID, used to fetch or request this copy.
 */
id: string,
/**
 * ID of the account the attachment belongs to.
 */
accountId: string,
/**
 * ID of the message the attachment belongs to. Null when it is not tied to a message.
 */
messageId: string | null,
/**
 * ID of the favorite the attachment belongs to, when it belongs to a favorite item.
 * Omitted for other attachments.
 */
favoriteId?: number,
/**
 * ID of the chat-history item or favorite data item (`dataId`) the attachment belongs to.
 * Omitted for other attachments.
 */
itemId?: string,
/**
 * What kind of attachment this is.
 */
kind: MediaKind,
/**
 * Which copy this is, as advertised by the message.
 */
variant: MediaVariant,
/**
 * Which copy the cached bytes really are, once checked. Null until bytes are cached.
 */
actualVariant: MediaVariant | null,
/**
 * `pending` (not downloaded yet, or its download is queued or running), `available`
 * (downloaded and checked), `failed` or `cancelled` (its last download ended without bytes),
 * `expired` (WeChat no longer has it) or `unsupported`.
 */
state: string,
/**
 * MIME type of the cached bytes. Null until they are cached.
 */
contentType: string | null,
/**
 * Size in bytes of the cached bytes that were checked. Null until they are cached.
 */
byteLength: number | null,
/**
 * Size in bytes the sender advertised, which can differ from the checked size. Omitted when
 * the sender gave none, which does not mean the file is empty.
 */
advertisedByteLength?: number,
/**
 * True when the account's current download setting allows this copy to be downloaded
 * automatically.
 */
autoDownloadAllowed?: boolean,
/**
 * SHA-256 of the cached bytes, as lowercase hex. Null until they are cached.
 */
sha256: string | null,
/**
 * File name of the attachment, when it has one. Null otherwise.
 */
filename: string | null,
/**
 * When WeChat's copy expires, as Unix time in seconds. Null when WeChat gave no expiry.
 */
expiresAt: number | null,
/**
 * Machine-readable code explaining the state, such as `media_expired`. Null when there is
 * nothing to explain.
 */
reason: string | null,
/**
 * True when asking for the download again can still succeed. A failed image, voice note or
 * sticker is retryable: a new transfer request starts a fresh download.
 */
retryable: boolean,
/**
 * ID of the job downloading or sending this attachment. Null when there is none.
 */
jobId: string | null,
/**
 * Path on the daemon to fetch the cached bytes from. Null until the attachment is available.
 */
contentUrl: string | null,
/**
 * Number of frames when the attachment is an animated image. Null otherwise.
 */
animationFrames: number | null,
/**
 * Whether the downloaded copy was also saved into the official profile's own media folders:
 * `complete`, `pending`, `blocked`, or `unsupported` for media that is never saved there.
 */
officialWriteback: string, preview?: MediaImagePreview, };
export type NativeMediaBatchRequest = {
/**
 * IDs of the messages to look up, from 1 to 40 per request.
 */
messageIds: Array<string>, };
export type NativeMediaBatchItem = {
/**
 * ID of the message that was looked up.
 */
messageId: string,
/**
 * Attachments of the message. Empty when `error` is set.
 */
assets: Array<MediaAsset>,
/**
 * Error code when this message's attachments could not be listed, otherwise null.
 */
error: string | null, };
export type NativeMediaAssets = {
/**
 * Each copy, with whether its bytes are available. Empty when there is no attachment.
 */
items: Array<MediaAsset>, };
export type NativeMediaBatch = {
/**
 * One entry for each requested message.
 */
items: Array<NativeMediaBatchItem>, };
export type MediaJob = {
/**
 * Job ID.
 */
id: string,
/**
 * ID of the account the job belongs to.
 */
accountId: string,
/**
 * `send`, `send_batch`, `download`, `sticker_prepare`, `sticker_saved`, `sticker_pack`,
 * `sticker_acquire` or `sticker_send`.
 */
kind: string,
/**
 * Where the job stands: `queued`, `running`, `available` (operation finished), `accepted`
 * (WeChat took the send), `partial` (WeChat took some items of a `send_batch` but not all),
 * `needs_review` (the outcome is unknown, so check before sending again), `cancelled`,
 * `expired`, `unsupported` or `failed`.
 */
state: string,
/**
 * Current step: `queued`, `preparing`, `downloading`, `reserving`, `uploading`, `submitting`,
 * `readback`, `projecting` or `completed`.
 */
phase: string,
/**
 * How many times the job has been started, not counting a batch's automatic retries. A failed
 * job can be retried only while this is below 3.
 */
attempts: number,
/**
 * True when a cancel has been requested for the job.
 */
cancelRequested: boolean,
/**
 * True when the job can be retried.
 */
retryable: boolean,
/**
 * Error code of the last failure. Null when there has been none.
 */
reason: string | null,
/**
 * ID of the attachment being downloaded. Null for sends.
 */
assetId: string | null,
/**
 * ID of the uploaded source being sent. Null for downloads.
 */
sourceId: string | null,
/**
 * ID of the chat a send goes to. Null for downloads.
 */
threadId: string | null,
/**
 * WeChat's ID of the sent message once WeChat accepted it. Null until then.
 */
serverMessageId: string | null,
/**
 * Bytes transferred so far.
 */
completedBytes: number,
/**
 * Total bytes to transfer, when known. Null otherwise.
 */
totalBytes: number | null,
/**
 * Details of the outcome. Its fields depend on the job, and it is null until there is
 * something to report. When WeChat refused a media or sticker send, `result.serviceCode`
 * holds WeChat's own result code. A `send_batch` job reports a `MediaBatchResult`.
 */
result: unknown,
/**
 * When the job was created, as an RFC 3339 time.
 */
createdAt: string,
/**
 * When the job last changed, as an RFC 3339 time.
 */
updatedAt: string, };
export type OwnedMediaSource = {
/**
 * Source ID. Pass it as `sourceId` when sending.
 */
id: string,
/**
 * File name given at upload.
 */
name: string,
/**
 * MIME type given at upload.
 */
mediaType: string,
/**
 * Size of the file in bytes.
 */
byteLength: number,
/**
 * SHA-256 of the file's bytes, as lowercase hex.
 */
sha256: string,
/**
 * When the upload was stored, as an RFC 3339 time.
 */
createdAt: string, };
export type UnsafeRpcTransport = "short" | "long";
export type UnsafeRpcBaseRequestMode = "caller" | "prepend_field_1";
export type UnsafeRpcRequest = {
/**
 * Transport to use (`short` only; `long` returns `400 unsupported_transport`).
 */
transport?: UnsafeRpcTransport,
/**
 * Non-zero WeChat command number for the authenticated short-link envelope.
 */
cgi: number,
/**
 * Short-link path starting with `/` (ASCII printable, no query, fragment or `..`, max 256 bytes).
 */
path: string,
/**
 * Standard base64-encoded request payload bytes (max 512 KiB decoded). Never logged or stored.
 */
bodyBase64: string,
/**
 * Whether the caller provides protobuf field 1 (`caller`) or asks the daemon to prepend `BaseRequest` (`prepend_field_1`).
 */
baseRequest?: UnsafeRpcBaseRequestMode,
/**
 * Scene number placed inside the prepended `BaseRequest` when `baseRequest` is `prepend_field_1`. Defaults to `0`.
 */
baseRequestScene?: number,
/**
 * Per-request transport timeout in seconds (`1..=60`, default `30`).
 */
timeoutSeconds?: number, };
export type UnsafeRpcResponse = {
/**
 * Transport that carried the exchange.
 */
transport: UnsafeRpcTransport,
/**
 * Command number echoed from the request.
 */
cgi: number,
/**
 * Short-link path echoed from the request.
 */
path: string,
/**
 * Standard base64-encoded decrypted reply payload bytes (max 4 MiB decoded). Never logged or stored.
 */
replyBase64: string,
/**
 * Byte length of the decoded reply payload.
 */
replyBytes: number,
/**
 * True when the verified outer envelope carried a non-empty updated session cookie that was saved.
 */
cookieUpdated: boolean, };
export type MomentPostRequest = {
/**
 * What the post holds.
 */
content: MomentContent,
/**
 * Who may see it; everyone when absent, as the official composer starts.
 */
visibility?: MomentVisibility,
/**
 * WeChat IDs of up to 10 people to mention. Not allowed with `only_me`.
 */
mentions?: Array<string>, };
export type MomentContent = { "kind": "text",
/**
 * The post text; not empty.
 */
text: string, } | { "kind": "images",
/**
 * The post text; may be empty.
 */
text?: string,
/**
 * IDs of the photos uploaded with `POST /uploads`, in post order.
 */
sources: Array<string>, } | { "kind": "video",
/**
 * The post text; may be empty.
 */
text?: string,
/**
 * ID of the video uploaded with `POST /uploads`.
 */
source: string, } | { "kind": "link",
/**
 * The post text; may be empty.
 */
text?: string,
/**
 * The card's title; not empty.
 */
title: string,
/**
 * The page's `https://` or `http://` address.
 */
url: string,
/**
 * The card's cover; none shows the card without an image.
 */
cover?: MomentCover,
/**
 * The WeChat app ID of the app sharing the page, shown as the card's
 * source; usually absent.
 */
appId?: string, } | { "kind": "article",
/**
 * The post text; may be empty.
 */
text?: string,
/**
 * The article's title; not empty.
 */
title: string,
/**
 * The article's `https://` or `http://` address.
 */
url: string,
/**
 * The Official Account's WeChat ID (`gh_…`), written as the post's
 * source. The official client leaves it empty when the article view
 * gives none.
 */
account?: string,
/**
 * The Official Account's name.
 */
accountName?: string,
/**
 * The account's brand type (`publicBrandContactType`) as the article
 * view reports it; 6 is a public photo account.
 */
brandType?: number,
/**
 * The article's cover.
 */
cover?: MomentCover,
/**
 * For a photo-set article, its photo count and photo-set cover. Give
 * `cover` too: clients show the photo set only when the post has
 * both images, and a plain article card otherwise.
 */
photoSet?: MomentPhotoSet,
/**
 * The WeChat app ID of the app sharing the article; usually absent.
 */
appId?: string, } | { "kind": "channels_video",
/**
 * The post text; may be empty.
 */
text?: string,
/**
 * The Channels post's object ID.
 */
objectId: string,
/**
 * The Channels post's object nonce ID.
 */
objectNonceId: string,
/**
 * Channels feed type.
 */
feedType?: number,
/**
 * The author's Channels name.
 */
nickname?: string,
/**
 * The author's avatar address.
 */
avatar?: string,
/**
 * The Channels post's description.
 */
description?: string,
/**
 * How many photos or videos the Channels post has.
 */
mediaCount?: number,
/**
 * The author's live stream ID, when live.
 */
liveId?: string,
/**
 * The author's Channels ID (`…@finder`).
 */
username?: string,
/**
 * The author's linked Official Account.
 */
bizUsername?: string,
/**
 * The author's verification icon type.
 */
authIconType?: bigint,
/**
 * The author's verification icon address.
 */
authIconUrl?: string,
/**
 * The Channels post's videos or photos.
 */
media?: Array<MomentChannelsMedia>, } | { "kind": "channels_live",
/**
 * The post text; may be empty.
 */
text?: string,
/**
 * The live stream's ID (`finderLiveID`).
 */
liveId: string,
/**
 * The host's Channels ID (`finderUsername`).
 */
username: string,
/**
 * The live stream's object ID (`finderObjectID`).
 */
objectId: string,
/**
 * The live stream's nonce ID (`finderNonceID`).
 */
nonceId: string,
/**
 * The live stream's cover address.
 */
coverUrl?: string,
/**
 * The host's Channels name.
 */
nickname?: string,
/**
 * The host's avatar address.
 */
headUrl?: string,
/**
 * The live stream's title.
 */
description?: string,
/**
 * The live status as the player reports it.
 */
liveStatus?: number,
/**
 * The host's verification icon address.
 */
authIconUrl?: string,
/**
 * The cover's width in pixels.
 */
width?: number,
/**
 * The cover's height in pixels.
 */
height?: number, } | { "kind": "lite_app",
/**
 * The post text; may be empty.
 */
text?: string,
/**
 * The card's title; not empty.
 */
title: string,
/**
 * The page's `https://` or `http://` web address.
 */
url?: string,
/**
 * The LiteApp's ID.
 */
liteAppId: string,
/**
 * The page path inside the LiteApp.
 */
path?: string,
/**
 * The page's query string.
 */
query?: string,
/**
 * The LiteApp source value (`<liteApp><source>`). Named apart from
 * the video kind's `source` upload ID.
 */
liteAppSource?: string,
/**
 * The lowest LiteApp version that opens the page.
 */
minVersion?: string,
/**
 * The WeChat app ID shown as the card's source.
 */
appId?: string,
/**
 * The card's cover.
 */
cover?: MomentCover, } | { "kind": "note",
/**
 * The post text; may be empty.
 */
text?: string,
/**
 * The note's title; not empty.
 */
title: string,
/**
 * The note's Favorites ID (`favlocalid`).
 */
favoriteId: number,
/**
 * The note's items, at most 200.
 */
items: Array<MomentNoteItem>,
/**
 * The note's author.
 */
author?: string,
/**
 * Who last edited the note.
 */
editor?: string,
/**
 * When the note was last edited, in Unix seconds.
 */
editTime?: bigint,
/**
 * The WeChat ID that last edited the note.
 */
editUser?: string,
/**
 * The card's cover.
 */
cover?: MomentCover, };
export type MomentCover = {
/**
 * ID of an image (JPEG, PNG or BMP) uploaded with `POST /uploads`.
 */
source?: string,
/**
 * An `https://` image address (JPEG, PNG or BMP) on a public host, of at
 * most 8 MiB. An `http://` address is fetched as `https://`.
 */
url?: string, };
export type MomentPhotoSet = {
/**
 * How many photos the article has; at least 1.
 */
count: number,
/**
 * The photo set's cover.
 */
cover: MomentCover, };
export type MomentChannelsMedia = {
/**
 * Channels media type (`mediaType`), such as 4 for a video.
 */
mediaType?: number,
/**
 * Media address.
 */
url?: string,
/**
 * Thumbnail address.
 */
thumbUrl?: string,
/**
 * Width in pixels.
 */
width?: number,
/**
 * Height in pixels.
 */
height?: number,
/**
 * Cover address.
 */
coverUrl?: string,
/**
 * Full-size cover address.
 */
fullCoverUrl?: string,
/**
 * Play length in seconds (`videoPlayDuration`).
 */
duration?: number, };
export type MomentNoteItem = {
/**
 * Favorites item type (`datatype`), such as 1 for text and 2 for an image.
 */
dataType: number,
/**
 * Item ID (`dataid`).
 */
dataId?: string,
/**
 * Source item ID (`datasourceid`).
 */
dataSourceId?: string,
/**
 * The note's HTML element ID (`htmlid`).
 */
htmlId?: string,
/**
 * The item's values by Favorites field name, such as `datadesc`,
 * `datafmt`, `cdndataurl`, `cdndatakey`, `cdnthumburl`, `cdnthumbkey`,
 * `fullmd5` and `datasize`. Only the official note serializer's plain
 * fields are accepted; nested records are not.
 */
fields?: { [key in string]?: string }, };
export type MomentVisibility = { "kind": "everyone" } | { "kind": "only_me" } | { "kind": "visible_to",
/**
 * WeChat IDs.
 */
users: Array<string>,
/**
 * Contact label IDs, from `GET /contact-labels`.
 */
labelIds: Array<number>, } | { "kind": "hidden_from",
/**
 * WeChat IDs.
 */
users: Array<string>,
/**
 * Contact label IDs, from `GET /contact-labels`.
 */
labelIds: Array<number>, };
export type MomentDeletion = {
/**
 * The deleted post's ID.
 */
id: string,
/**
 * Why the profile could not be updated after WeChat deleted the post;
 * null when it was. The next album read updates it.
 */
profileError: string | null, };
export type MomentPostJob = {
/**
 * Operation ID; `GET /account-operations/{id}` reads the job again.
 */
id: string,
/**
 * The account posting.
 */
accountId: string,
/**
 * Always `moment_post`.
 */
kind: string,
/**
 * Where the job stands.
 */
state: MomentPostState,
/**
 * What it reports.
 */
result: MomentPostResult,
/**
 * When it was created, as an RFC 3339 time.
 */
createdAt: string,
/**
 * When it last changed, as an RFC 3339 time.
 */
updatedAt: string, };
export type MomentPostState = "queued" | "running" | "succeeded" | "failed" | "needs_review" | "expired";
export type MomentPostResult = {
/**
 * Where the job stands.
 */
phase: MomentPostPhase,
/**
 * The new post's ID, an unsigned 64-bit number in decimal, once WeChat
 * accepted it.
 */
momentId?: string,
/**
 * Photos or video uploaded so far.
 */
uploaded: number,
/**
 * Photos or video the post holds.
 */
media: number,
/**
 * Whether WeChat may have the post.
 */
remoteOutcome: MomentPostOutcome,
/**
 * Why the job failed or needs review.
 */
code?: string,
/**
 * WeChat's result code when it refused the post.
 */
serviceCode?: number,
/**
 * Why the profile could not be updated after WeChat accepted the post;
 * the next feed read updates it.
 */
profileError?: string,
/**
 * True once an unknown outcome expired from review.
 */
reviewExpired?: boolean, };
export type MomentPostPhase = "pending" | "uploading" | "posting" | "done" | "failed" | "needs_review";
export type MomentPostOutcome = "not_attempted" | "rejected" | "unknown" | "accepted";
export type Moment = {
/**
 * Post ID, an unsigned 64-bit number written in decimal.
 */
id: string,
/**
 * Author's WeChat ID.
 */
author: string,
/**
 * Author's display name as stored with the post, when known.
 */
authorName: string | null,
/**
 * Creation time in Unix seconds.
 */
createdAt: bigint,
/**
 * Post text; empty when the post has none.
 */
text: string,
/**
 * What the post holds.
 */
kind: MomentKind,
/**
 * Photos or the video, in post order. Their content is at
 * `/moments/{id}/media/{index}/content`.
 */
media: Array<MomentMediaItem>,
/**
 * What the post shares, for a post that shares something: a link, an
 * article, a Channels post or live stream, a song, a Ting item, a Mini
 * Program, a LiteApp or a note.
 */
share: MomentShare | null,
/**
 * Where the post was made, when it names a place or city.
 */
location: MomentLocation | null,
/**
 * Likes, oldest first.
 */
likes: Array<MomentLike>,
/**
 * Comments, oldest first; deleted comments are left out.
 */
comments: Array<MomentComment>,
/**
 * Whether this account likes the post, read from the like list.
 */
likedByMe: boolean,
/**
 * Whether the author pinned the post to the top of their album, as WeChat
 * last said: with the post for one of this account's own, or with its
 * author's album or pinned posts for anyone else's.
 */
pinned: boolean,
/**
 * Whether the post is known to be deleted: this account deleted it, or
 * WeChat says it was deleted. Only a read by ID returns such a post;
 * lists leave it out and its media are not served.
 */
deleted: boolean, };
export type MomentKind = "text" | "images" | "video" | "link" | "article" | "channels" | "music" | "ting_listen" | "ting_category" | "channels_live" | "mini_program" | "lite_app" | "note" | "other";
export type MomentMediaItem = {
/**
 * Position in the post, used in the content route.
 */
index: number,
/**
 * Photo or video.
 */
kind: MomentMediaKind,
/**
 * Width in pixels, when advertised.
 */
width: number | null,
/**
 * Height in pixels, when advertised.
 */
height: number | null,
/**
 * Video length in seconds, when advertised.
 */
durationSeconds: number | null,
/**
 * Whether the full photo or video is offered. False for a share card's
 * media, which the official client shows only as its thumbnail: ask for
 * the thumbnail, as the full file answers `moment_media_full_not_offered`.
 * A share card with no thumbnail address falls back to its full
 * address, which the image server may refuse.
 */
full: boolean, };
export type MomentMediaKind = "image" | "video";
export type MomentShare = {
/**
 * What is shared.
 */
kind: MomentShareKind,
/**
 * Title, or the Channels post's or live stream's text.
 */
title: string,
/**
 * The account or Channels author it comes from, when given.
 */
source: string | null,
/**
 * The page address, http or https; article addresses keep only their
 * public parameters. Absent for Channels posts and live streams, Ting
 * items and notes, which open in WeChat rather than at an address.
 */
url: string | null,
/**
 * A second line: a song's singer, or the shared item's description.
 */
subtitle?: string,
/**
 * A song's album.
 */
album?: string,
/**
 * A song's audio address, http or https.
 */
audioUrl?: string,
/**
 * A song's low-bandwidth audio address, http or https.
 */
lowAudioUrl?: string,
/**
 * A cover image address given by the card itself, http or https. Photos
 * stored with the post are served by the media route instead.
 */
coverUrl?: string,
/**
 * The app: a song's app ID, a Mini Program's user name or a LiteApp's ID.
 */
appId?: string,
/**
 * The shared item's ID: a Ting item or category ID, or a Channels live
 * stream ID.
 */
itemId?: string,
/**
 * Live-stream status carried on a Channels live share card, when stored.
 */
liveStatus?: ChannelsLiveStatus, };
export type MomentShareKind = "link" | "article" | "channels" | "music" | "ting_listen" | "ting_category" | "channels_live" | "mini_program" | "lite_app" | "note";
export type MomentLocation = {
/**
 * Place name.
 */
name: string | null,
/**
 * Place address.
 */
address: string | null,
/**
 * City.
 */
city: string | null,
/**
 * WGS-84 latitude in degrees, when given.
 */
latitude: number | null,
/**
 * WGS-84 longitude in degrees, when given.
 */
longitude: number | null,
/**
 * Latitude as the post has it: for most places in mainland China it is GCJ-02.
 * Put back in order when the post has latitude and longitude exchanged and its latitude is impossible.
 */
wechatLatitude: number | null,
/**
 * Longitude as the post has it, in the same system as `wechatLatitude`.
 */
wechatLongitude: number | null, };
export type MomentLike = {
/**
 * Who liked the post.
 */
user: string,
/**
 * Their display name, when given.
 */
name: string | null,
/**
 * When, in Unix seconds.
 */
at: bigint, };
export type MomentComment = {
/**
 * Comment ID, written in decimal.
 */
id: string,
/**
 * Who commented.
 */
user: string,
/**
 * Their display name, when given.
 */
name: string | null,
/**
 * Comment text.
 */
text: string,
/**
 * The comment this one replies to.
 */
replyTo: MomentReplyTo | null,
/**
 * When, in Unix seconds.
 */
at: bigint,
/**
 * Number of photos in the comment.
 */
imageCount: number,
/**
 * Stickers in the comment.
 */
stickers: Array<MomentSticker>, };
export type MomentReplyTo = {
/**
 * Its comment ID, written in decimal.
 */
id: string,
/**
 * Its author.
 */
user: string, };
export type MomentSticker = {
/**
 * Sticker MD5.
 */
md5: string,
/**
 * Width, when given.
 */
width: number | null,
/**
 * Height, when given.
 */
height: number | null, };
export type MomentPage = {
/**
 * Posts, newest first.
 */
items: Array<Moment>,
/**
 * The `before` value for the next page, or null at the end.
 */
next: string | null,
/**
 * The server's footer text for an album that ends on this page, such as
 * a limit on what the author shows; null otherwise.
 */
notice: string | null,
/**
 * Set on `search` responses: `true` when the scan exhausted stored posts or
 * filled the page with an exact `next` cursor, `false` when it hit the per-page
 * row scan budget so `next` continues scanning older stored posts. Omitted on
 * unfiltered listings.
 */
scanComplete?: boolean,
/**
 * Set on `search` responses: count of stored listed posts in `sns.db`
 * within the requested scope (posts listed in `SnsMainTimeLineBreakFlag`
 * or `SnsUserTimeLineBreakFlagV2`, not posts fetched only by ID; includes
 * any deleted post whose album row awaits refresh). Omitted on unfiltered
 * listings.
 */
savedCount?: number,
/**
 * Set on `search` responses: `true` when local Moments storage may be
 * incomplete — always `true` when `author` is omitted; with `author`,
 * `true` when `sns.db` is missing, has break-flag gaps, or has not reached
 * the end of that album. Omitted on unfiltered listings.
 */
partial?: boolean, };
export type MomentNotice = {
/**
 * Notice ID: the row's own ID in the profile, written in decimal. It
 * stays the same for the notice's life and is never reused.
 */
id: string,
/**
 * What happened.
 */
kind: MomentNoticeKind,
/**
 * The post's ID, an unsigned 64-bit number written in decimal.
 */
momentId: string,
/**
 * Who did it.
 */
from: string,
/**
 * Their display name, when given.
 */
fromName: string | null,
/**
 * Comment text; empty for a like.
 */
text: string,
/**
 * The comment's ID, written in decimal, for a comment, reply or mention.
 */
commentId: string | null,
/**
 * The comment a reply answers; null for anything but a reply.
 */
replyTo: MomentNoticeReplyTo | null,
/**
 * When, in Unix seconds.
 */
at: bigint,
/**
 * Whether it is unread. Notices of a muted post arrive read.
 */
unread: boolean,
/**
 * Whether it concerns this account: a mention, a reply to one of its
 * comments, or one WeChat flags as concerning it.
 */
relatedToMe: boolean, };
export type MomentNoticeKind = "like" | "comment" | "reply" | "mention" | "other";
export type MomentNoticeReplyTo = {
/**
 * Its comment ID, written in decimal, or null when the notice does not
 * name it.
 */
id: string | null,
/**
 * Its author, or null when the notice does not name them.
 */
user: string | null, };
export type MomentNoticePage = {
/**
 * Notices, newest first.
 */
items: Array<MomentNotice>,
/**
 * The `before` value for the next page, or null at the end.
 */
next: string | null, };
export type MomentNoticeRemoved = {
/**
 * The notice's ID, as `moment_notice.committed` and the notice list gave
 * it.
 */
id: string,
/**
 * The post's ID, an unsigned 64-bit number written in decimal.
 */
momentId: string,
/**
 * The deleted comment's ID, written in decimal, when the notice names it.
 */
commentId: string | null, };
export type MomentNoticeReadSyncState = "not_needed" | "accepted" | "rejected" | "failed";
export type MomentNoticesRead = {
/**
 * How many stored unread notices were marked read in the profile.
 */
updated: number,
/**
 * Highest notice creation time in the profile, in Unix seconds, or null
 * when no notice with a positive timestamp is stored.
 */
upTo: number | null,
/**
 * Whether other devices were notified via `MomentsUnreadMsgStatus`.
 */
remoteSync: MomentNoticeReadSyncState,
/**
 * WeChat's `BaseResponse` status code when the notification received a
 * service reply, or null otherwise.
 */
serviceCode: number | null, };
export type MomentFeedIndicator = {
/**
 * Whether the latest observed friend post has not been marked read yet.
 */
hasUnread: boolean,
/**
 * Latest friend post ID observed in Moments sync, an unsigned 64-bit
 * number written in decimal. Multiple posts between syncs coalesce to this
 * latest ID.
 */
latestMomentId: string,
/**
 * Author's WeChat ID.
 */
author: string,
/**
 * Creation time of that latest post in Unix seconds.
 */
createdAt: bigint,
/**
 * Read-through cutoff in Unix seconds, or null when never marked read.
 */
lastReadAt: bigint | null, };
export type MomentsStatus = {
/**
 * Latest friend-post feed indicator from `SnsTopItem_1`, or null when
 * none has been observed yet.
 */
feed: MomentFeedIndicator | null,
/**
 * Number of unread interaction notices in `SnsMessage_tmp3`.
 */
unreadNoticeCount: number, };
export type MomentFeedReadSyncState = "not_needed" | "not_supported";
export type MomentFeedRead = {
/**
 * Whether the stored feed indicator changed from unread to read.
 */
cleared: boolean,
/**
 * Stored read-through cutoff in Unix seconds, or null when no feed
 * indicator is stored.
 */
upTo: number | null,
/**
 * Whether other devices were notified.
 */
remoteSync: MomentFeedReadSyncState, };
export type MomentCommentResult = {
/**
 * The post's ID, written in decimal.
 */
momentId: string,
/**
 * The ID of the comment this one replies to, when it is a reply.
 */
replyTo: string | null,
/**
 * The new comment's ID, written in decimal, once WeChat accepted it and
 * its reply named it.
 */
commentId: string | null,
/**
 * The new comment as the profile stores it, only in the response to a
 * `POST .../comments` made after the comment succeeded (a repeat with
 * the same key). The operation read under `/account-operations` carries
 * only `commentId`; read the post with `GET .../moments/{id}` for the
 * comment itself.
 */
comment: MomentComment | null,
/**
 * Whether WeChat has the comment.
 */
remoteOutcome: MomentCommentOutcome,
/**
 * The error code when the comment failed or needs review.
 */
code: string | null, };
export type MomentCommentOutcome = "not_attempted" | "unknown" | "accepted" | "rejected";
export type MomentNoticesQuery = {
/**
 * Continue below this notice ID: the previous page's `next`.
 */
before?: string,
/**
 * Return at most this many notices, 1 to 100 (default 20).
 */
limit?: number,
/**
 * Only unread notices.
 */
unread?: boolean, };
export type MomentFeedReadRequest = {
/**
 * Positive read-through cutoff in Unix seconds (`1..=2147483646`),
 * clamped locally to the stored feed indicator's post timestamp so a fast
 * client clock cannot hide later posts; omit to mark up to the latest
 * observed friend post time.
 */
upTo?: number, };
export type MomentCommentBody = {
/**
 * Comment text.
 */
text: string,
/**
 * Reply to this comment of the post, by the ID the post's comments give
 * it. Replying to the comment of someone who is not a friend is refused.
 */
replyTo?: string, };
export type MomentUpdate = {
/**
 * True to pin the post to the top of this account's album, false to take
 * its pin away.
 */
pinned: boolean, };
export type MomentCommentOperation = {
/**
 * Operation ID, to look the operation up under `/account-operations`.
 */
id: string,
/**
 * ID of the account the operation belongs to.
 */
accountId: string,
/**
 * Always `moment_comment`.
 */
kind: string,
/**
 * `queued`, `running`, `succeeded`, `failed`, `needs_review` (WeChat may
 * have the comment; it is never sent again) or `expired`.
 */
state: string,
/**
 * The comment's progress.
 */
result: MomentCommentResult,
/**
 * When the operation was created, as an RFC 3339 time.
 */
createdAt: string,
/**
 * When the operation last changed, as an RFC 3339 time.
 */
updatedAt: string, };
export type MessageArticleQuery = {
/**
 * Zero-based index of the article to read in a multi-article Official Account push (default 0, the cover article).
 */
item?: number, };
export type ArticleUnavailableReason = "authorization_invalid" | "destination_not_allowed" | "timeout" | "response_too_large" | "fetch_failed" | "redirect_not_allowed" | "too_many_redirects" | "http_status" | "body_missing" | "body_empty";
export type ArticleMediaKind = "image" | "video" | "audio";
export type ArticleMediaSourceKind = "direct" | "player" | "reference";
export type ArticleMedia = {
/**
 * Whether this item is an image, video, or audio entry.
 */
kind: ArticleMediaKind,
/**
 * Whether `url` is a direct media resource, an embedded player, or absent (`reference`).
 */
sourceKind: ArticleMediaSourceKind,
/**
 * Normalized `http://` or `https://` media or player URL declared on the element.
 * Omitted when the page gives only a media ID.
 */
url?: string,
/**
 * Declared image or media format (for example `gif`, `png`, `jpeg`, `webp`, `mp4`, `mp3`),
 * when the element or its URL declares one.
 */
format?: string,
/**
 * Normalized `http://` or `https://` poster or cover image URL declared on the element.
 */
posterUrl?: string,
/**
 * Alternative text declared on an image (`alt`), if non-empty.
 */
alt?: string,
/**
 * Title or name declared on the media element, if non-empty.
 */
title?: string,
/**
 * Declared pixel width, when the element specifies a positive integer pixel width.
 */
width?: number,
/**
 * Declared pixel height, when the element specifies a positive integer pixel height.
 */
height?: number,
/**
 * Declared playback duration in whole seconds, when the element specifies one.
 */
durationSeconds?: number,
/**
 * Media identifier declared on the element (such as `voice_encode_fileid`, `vid`, `mid`,
 * or `data-mpvid`), if any.
 */
mediaId?: string, };
export type MessageArticle = {
/**
 * The article's address as the message carries it.
 */
url: string,
/**
 * Article title. Empty when the page has none.
 */
title: string,
/**
 * Author named on the article. Omitted when the page names none.
 */
author?: string,
/**
 * Name of the Official Account that published the article. Omitted when the page
 * names none.
 */
accountName?: string,
/**
 * When the article was published, as an RFC 3339 time. Omitted when the page does
 * not say.
 */
publishedAt?: string,
/**
 * The article body as Markdown: headings, paragraphs, emphasis, links, lists, quotes,
 * code blocks, simple tables and images by address. Scripts, styles and embedded
 * players are left out; may be empty for a media-only article (see `media`).
 */
markdown: string,
/**
 * Visible media items declared in `#js_content` in document order: images, videos,
 * embedded players and ID-only media references. Omitted when the article has none.
 */
media?: Array<ArticleMedia>, };
export type MiniProgramSubpackage = {
/**
 * Root path inside the package.
 */
root: string,
/**
 * MD5 of the part's own package. Omitted when WeChat doesn't give it.
 */
md5?: string,
/**
 * Size of the part's own package in bytes. Omitted when WeChat doesn't give it.
 */
sizeBytes?: number,
/**
 * Whether the part can run without the main part.
 */
independent: boolean, };
export type MiniProgramRelease = {
/**
 * WeChat's version number.
 */
version: number,
/**
 * The developer's own version text. Omitted when there is none.
 */
label?: string,
/**
 * MD5 of the whole package, in lowercase hex.
 */
md5: string,
/**
 * Size of the whole package in bytes. Omitted when WeChat doesn't give it.
 */
sizeBytes?: number,
/**
 * Parts the program loads on demand. The whole package contains them too.
 */
subpackages: Array<MiniProgramSubpackage>, };
export type MiniProgramDomains = {
/**
 * HTTPS requests.
 */
request: Array<string>,
/**
 * WebSocket connections.
 */
webSocket: Array<string>,
/**
 * Uploads.
 */
upload: Array<string>,
/**
 * Downloads.
 */
download: Array<string>,
/**
 * Pages the program may show in a web view.
 */
webView: Array<string>, };
export type MiniProgram = {
/**
 * Public AppID.
 */
appId: string,
/**
 * WeChat username, `gh_…@app`.
 */
username: string,
/**
 * Display name.
 */
name: string,
/**
 * The developer's description. May be empty.
 */
description: string,
/**
 * Address of the icon. Omitted when the program has none.
 */
iconUrl?: string,
/**
 * The released version. Omitted when nothing is released.
 */
release?: MiniProgramRelease,
/**
 * Addresses the program may connect to.
 */
domains: MiniProgramDomains, };
export type OfficialAccountKind = "subscription" | "service" | "other";
export type OfficialAccountMenuItemKind = "group" | "click" | "view" | "mini_program" | "other";
export type OfficialAccountSubMenuItem = {
/**
 * Server-assigned menu button identifier, when present.
 */
id?: string,
/**
 * Display label shown on the button.
 */
name: string,
/**
 * Interaction kind of this button.
 */
kind: OfficialAccountMenuItemKind,
/**
 * Click key submitted for `click` buttons. Omitted for other kinds.
 */
key?: string,
/**
 * Target URL for `view` buttons when valid `http` or `https`. Omitted otherwise.
 */
url?: string, };
export type OfficialAccountMenuItem = {
/**
 * Server-assigned menu button identifier, when present.
 */
id?: string,
/**
 * Display label shown on the button.
 */
name: string,
/**
 * Interaction kind of this button.
 */
kind: OfficialAccountMenuItemKind,
/**
 * Click key submitted for `click` buttons. Omitted for other kinds.
 */
key?: string,
/**
 * Target URL for `view` buttons when valid `http` or `https`. Omitted otherwise.
 */
url?: string,
/**
 * Child menu buttons when `kind` is `group`. Omitted when empty.
 */
subItems?: Array<OfficialAccountSubMenuItem>, };
export type OfficialAccount = {
/**
 * WeChat username of the Official Account (for example `gh_…` or a verified system ID).
 */
id: string,
/**
 * Display name shown in lists (local remark, nickname, alias, or ID).
 */
displayName: string,
/**
 * Account nickname when present.
 */
nickname?: string,
/**
 * Public WeChat alias (ID handle) when present.
 */
alias?: string,
/**
 * Whether this is a Subscription Account, Service Account, or other type.
 */
kind: OfficialAccountKind,
/**
 * True when the signed-in account currently follows this Official Account (`flag & 1`).
 */
followed: boolean,
/**
 * True when WeChat's Official Account verification bit is set (`verify_flag & 8`).
 */
verified: boolean,
/**
 * Verification authority or organization description when available.
 */
verifyInfo?: string,
/**
 * Account introduction / signature when available.
 */
signature?: string,
/**
 * True when the account is starred (`flag & 0x40`).
 */
starred: boolean,
/**
 * True when notifications from this account are muted (`flag & 0x200`).
 */
muted: boolean,
/**
 * True when this account's chat is pinned (`flag & 0x800`).
 */
pinned: boolean,
/**
 * True when the account advertises custom menu buttons in stored metadata.
 */
hasMenu: boolean,
/**
 * Total count of custom menu buttons (including nested child buttons).
 */
menuItemCount: number,
/**
 * True when an avatar can be fetched through the contact avatar route.
 */
avatarAvailable: boolean,
/**
 * Last attribute sync version stored in `biz_info.sync_version`, when present.
 */
syncVersion?: string, };
export type OfficialAccountList = {
/**
 * Followed Official Accounts on this page.
 */
items: Array<OfficialAccount>,
/**
 * Opaque continuation token for the next page, when more accounts match.
 */
nextCursor?: string,
/**
 * Total number of followed Official Accounts matching the filter.
 */
total: number, };
export type OfficialAccountsQuery = {
/**
 * Optional local text filter matched case-insensitively (with full-width
 * folding and Chinese pinyin matching) against name, remark, alias, ID,
 * signature and verification text. Also accepts `search` and `query` as
 * aliases.
 */
q?: string,
/**
 * Filter by Official Account kind (`subscription`, `service`, `other`).
 */
kind?: OfficialAccountKind,
/**
 * Filter by starred state when provided.
 */
starred?: boolean,
/**
 * Maximum number of accounts to return (1 to 200; default 50).
 */
limit?: number,
/**
 * Opaque pagination cursor from an earlier page's `nextCursor`.
 */
cursor?: string, };
export type OfficialAccountFeedItem = {
/**
 * Message ID to pass to `GET /messages/{id}/article?item=<N>` to read an article.
 */
messageId: string,
/**
 * Username of the Official Account that sent this push.
 */
accountId: string,
/**
 * Display name of the Official Account.
 */
accountName: string,
/**
 * Category of the Official Account (`subscription`, `service`, `other`).
 */
accountKind: OfficialAccountKind,
/**
 * When the push message was created, as an RFC 3339 timestamp.
 */
createdAt?: string,
/**
 * Articles contained in this push in order (`0` is the cover article; `1..N-1` are secondary articles).
 */
articles: Array<OfficialAccountArticleItem>, };
export type OfficialAccountFeed = {
/**
 * Article pushes on this page, newest first.
 */
items: Array<OfficialAccountFeedItem>,
/**
 * Opaque continuation token for the next page, when older pushes exist.
 */
nextCursor?: string,
/**
 * Populated when `search` is set: `true` if every saved push was scanned or
 * the page filled cleanly, `false` if the per-request scan limit was reached
 * before filling `limit` so `nextCursor` continues scanning older pushes.
 * Omitted when `search` is absent.
 */
scanComplete?: boolean, };
export type OfficialAccountFeedQuery = {
/**
 * Restrict the feed to one Official Account username. Omit for all followed Official Accounts.
 */
accountId?: string,
/**
 * Optional local text filter matched case-insensitively (with full-width
 * folding and publisher pinyin matching) against saved article titles,
 * digests, URLs and publisher metadata. Whitespace-separated terms use AND
 * semantics. Also accepts `q` and `query` as aliases.
 */
search?: string,
/**
 * Maximum number of pushes to return (1 to 200; default 50).
 */
limit?: number,
/**
 * Opaque pagination cursor from an earlier page's `nextCursor`.
 */
cursor?: string, };
export type OfficialAccountSearchRequest = {
/**
 * Exact public WeChat ID / alias of the Official Account to look up.
 */
query: string, };
export type OfficialAccountSearchResult = {
/**
 * Submitted discovery query.
 */
query: string,
/**
 * Display name returned by WeChat (nickname, alias, or query).
 */
displayName: string,
/**
 * Account nickname when returned.
 */
nickname?: string,
/**
 * Public WeChat alias when returned.
 */
alias?: string,
/**
 * Category of the Official Account (`subscription`, `service`, `other`).
 */
kind: OfficialAccountKind,
/**
 * True when WeChat's Official Account verification bit is set (`verify_flag & 8`).
 */
verified: boolean,
/**
 * Verification authority or organization description when returned.
 */
verifyInfo?: string,
/**
 * Account introduction / signature when returned.
 */
signature?: string,
/**
 * True when the account advertises custom menu buttons.
 */
hasMenu: boolean,
/**
 * Total count of advertised custom menu buttons.
 */
menuItemCount: number,
/**
 * True when this Official Account already matches a followed account in the profile.
 */
followed: boolean,
/**
 * Existing local Official Account username (`gh_…`) when `followed` is true.
 */
existingAccountId?: string,
/**
 * Account- and session-bound opaque token to pass to `POST /official-accounts` to follow.
 * Omitted if WeChat did not issue a follow ticket.
 */
targetRef?: string,
/**
 * Unix timestamp in seconds when `targetRef` expires.
 */
expiresAt: number, };
export type FollowOfficialAccountRequest = {
/**
 * Direct Official Account username (for example `gh_…`). Mutually exclusive with `targetRef`.
 */
id?: string,
/**
 * Opaque `targetRef` returned by `POST /official-accounts/search`. Mutually exclusive with `id`.
 */
targetRef?: string, };
export type OfficialAccountStarRequest = {
/**
 * True to star the Official Account; false to remove the star.
 */
starred: boolean, };
export type OfficialAccountMenu = {
/**
 * WeChat username of the Official Account.
 */
accountId: string,
/**
 * Display name of the Official Account.
 */
displayName: string,
/**
 * True when the saved metadata advertises at least one custom menu button.
 */
hasMenu: boolean,
/**
 * Top-level custom menu buttons (and their nested child items).
 */
buttons: Array<OfficialAccountMenuItem>,
/**
 * Last attribute sync version stored in `biz_info.sync_version`, when present.
 */
syncVersion?: string, };
export type OfficialAccountMenuClickRequest = {
/**
 * Server-assigned button identifier from `GET /official-accounts/{id}/menu`.
 */
buttonId: number,
/**
 * Event key of the `click` button from `GET /official-accounts/{id}/menu`.
 */
key: string, };
export type OfficialAccountNoticeTemplate = {
/**
 * Server-assigned template identifier.
 */
templateId: string,
/**
 * Human-readable template title.
 */
title: string,
/**
 * Raw setting status code reported by WeChat.
 */
settingStatus: number,
/**
 * True when notifications for this template are enabled.
 */
isOpen: boolean,
/**
 * True when this template is banned.
 */
isBan: boolean, };
export type OfficialAccountNotices = {
/**
 * WeChat username of the Official Account.
 */
accountId: string,
/**
 * Master subscribe-message open state reported by WeChat (`field 11 != 0`).
 */
isOpen: boolean,
/**
 * Localized wording returned by WeChat, when present.
 */
wording?: string,
/**
 * Official Account display name returned by WeChat, when present.
 */
accountName?: string,
/**
 * Official Account icon URL returned by WeChat, when present.
 */
accountIconUrl?: string,
/**
 * Raw notify switch status code reported by WeChat, when present.
 */
notifySwitchStatus?: number,
/**
 * Authorized subscribe-message templates for this account.
 */
items: Array<OfficialAccountNoticeTemplate>, };
export type EventKind = "message.committed" | "message.updated" | "message.recalled" | "thread.updated" | "thread.read-state" | "group.updated" | "contact.updated" | "friend_request.updated" | "contacts.labels.updated" | "account.updated" | "account.connection" | "account.settings_updated" | "operation.updated" | "send.updated" | "job.updated" | "media.ready" | "favorites.sync" | "sticker-collections.changed" | "metadata.changed" | "moment_notice.committed" | "moment_notice.removed" | "moment_notice.read" | "moment_feed.updated" | "moment_feed.read" | "moment.published" | "account.push" | "projection.blocked" | "group.refresh_blocked";
export type MessageDirection = "incoming" | "outgoing";
export type MessageChange = "file_upload_completed" | "file_upload_removed" | "payment_status_changed" | "voice_note_finished" | "chat_history_expanded" | "security_checked";
export type ContactChangeSource = "remote_sync" | "openim";
export type ThreadReadEffect = {
/**
 * When the chat was last marked read, as Unix seconds.
 */
lastClearUnreadTimestamp: number,
/**
 * How many unread markers were removed.
 */
removedUnreadRows: number,
/**
 * True when the chat is in the chat list.
 */
sessionPresent: boolean,
/**
 * Unread count after the change.
 */
unreadCountAfter: number,
/**
 * Unread count before the change.
 */
unreadCountBefore: number,
/**
 * True when the whole chat was marked read.
 */
wholeThread: boolean, };
export type ProfileProjection = "complete" | "partial";
export type ConnectionState = "renewed" | "auth_required" | "connection_unavailable";
export type RenewalOutcome = "accepted" | "rejected" | "failed" | "not_sent" | "already_renewed";
export type RenewalReport = {
/**
 * How the renewal ended.
 */
outcome: RenewalOutcome,
/**
 * The code WeChat answered the renewal with, when it rejected it. Null otherwise.
 */
serviceCode: number | null, };
export type FavoritesReport = {
/**
 * Tags saved.
 */
tagsSaved: number,
/**
 * Tags deleted.
 */
tagsDeleted: number,
/**
 * Favorites added.
 */
itemsAdded: number,
/**
 * Favorites changed.
 */
itemsUpdated: number,
/**
 * Favorites deleted.
 */
itemsDeleted: number,
/**
 * Sync commands this build does not apply; their bytes are kept.
 */
skippedCommands: number,
/**
 * Sync pages saved.
 */
pagesStored: number,
/**
 * Favorites whose full details were saved.
 */
detailsApplied: number,
/**
 * Favorites still waiting for their details.
 */
detailsPending: number,
/**
 * True when the run stopped at its page limit; another run continues.
 */
pageLimitReached: boolean,
/**
 * True when the run stopped at its detail limit; another run continues.
 */
detailLimitReached: boolean,
/**
 * How the Favorites search index was rebuilt, when it was. Null otherwise.
 */
searchReindex: string | null,
/**
 * Error code from reading the Favorites storage usage, when that failed. Null otherwise.
 */
usageError: string | null,
/**
 * Error code from fetching details, when that failed. Null otherwise.
 */
detailsError: string | null, };
export type StickerCollectionId = "saved" | "packs";
export type MetadataKind = "contacts" | "group_catalog" | "contact_catalog" | "members" | "group_detail" | "avatar";
export type MomentNoticeReadOrigin = "local" | "remote";
export type MomentFeedReadOrigin = "local" | "remote";
export type MomentPublishedOrigin = "local" | "remote";
export type MessageCommittedEvent = {
/**
 * Whether the message was received or sent.
 */
direction: MessageDirection,
/**
 * ID of the saved message.
 */
messageId: string,
/**
 * How the message arrived, such as `live`, `catchup`, `local_send` or `contact_sync`.
 */
origin: string,
/**
 * ID of the chat the message is in.
 */
threadId: string, };
export type MessageUpdatedEvent = {
/**
 * Why the message changed, when the daemon reports it. Omitted otherwise; read the message
 * again to see what changed.
 */
change?: MessageChange,
/**
 * Whether the message was received or sent.
 */
direction: MessageDirection,
/**
 * ID of the message.
 */
messageId: string,
/**
 * How the change arrived, such as `live` or `catchup`.
 */
origin: string,
/**
 * ID of the chat the message is in.
 */
threadId: string, };
export type MessageRecalledEvent = {
/**
 * ID of the recalled message, when it is saved here. Omitted otherwise.
 */
messageId?: string,
/**
 * When the daemon saw the recall, as an RFC 3339 time.
 */
observedAt: string,
/**
 * How the recall arrived, such as `live`, `catchup` or `local_recall`.
 */
origin: string,
/**
 * When the message was recalled, as an RFC 3339 time, when WeChat said. Omitted otherwise.
 */
recalledAt?: string,
/**
 * True when the message's row was deleted rather than replaced by a recall notice, as for a
 * pat. Omitted otherwise.
 */
removed?: boolean,
/**
 * WeChat's ID of the recalled message, as a string.
 */
serverId: string,
/**
 * ID of the chat.
 */
threadId: string, };
export type ThreadUpdatedEvent = {
/**
 * ID of the operation that changed the chat, when one did. Omitted otherwise.
 */
operationId?: string,
/**
 * How the change arrived, such as `native_mutation`, `contact_sync`, `live` or `catchup`.
 * Omitted when `source` says it.
 */
origin?: string,
/**
 * True when the chat was marked unread by hand, here or on another device. Omitted otherwise;
 * a `thread.read-state` event reports that the chat was read, which removes the mark.
 */
markedUnread?: boolean,
/**
 * The chat's new pin setting, when that changed. Omitted otherwise.
 */
pinned?: boolean,
/**
 * True when the chat must be read again to see the change. Omitted otherwise.
 */
refetchRequired?: boolean,
/**
 * What changed the chat, such as `remote_sync`, `metadata_refresh` or `pat_recall`.
 * Omitted for changes made here.
 */
source?: string,
/**
 * ID of the chat.
 */
threadId: string, };
export type ThreadReadStateEvent = {
/**
 * False when a sync command marked only part of the chat read. Omitted otherwise.
 */
completeControl?: boolean,
/**
 * IDs of the messages marked read, when particular messages were. Omitted otherwise.
 */
messageIds?: Array<string>,
/**
 * Where the read came from, such as `remote_read`, when another device marked the chat read.
 * Omitted for reads made here.
 */
origin?: string,
/**
 * What the change did in the profile, when another device marked the chat read. Null when
 * nothing was recorded.
 */
projection?: ThreadReadEffect | null,
/**
 * `thread` when the whole chat up to `throughTime` was marked read. Omitted otherwise.
 */
readScope?: string,
/**
 * Messages up to this time, in Unix seconds, were marked read. Omitted when particular
 * messages were.
 */
throughTime?: number,
/**
 * ID of the chat.
 */
threadId: string,
/**
 * The chat's new `readStateVersion`, when the read was made here. Omitted otherwise.
 */
version?: string, };
export type GroupUpdatedEvent = {
/**
 * The change an operation made, such as `rename` or `add_members`, when an operation made
 * it. Omitted otherwise.
 */
action?: string,
/**
 * Whether the group's announcement was fetched again, after a sync. Omitted otherwise.
 */
announcementRefreshed?: boolean,
/**
 * ID of the group. Null only when an operation finished before WeChat named the group.
 */
groupId: string | null,
/**
 * Whether the group's members were fetched again. Omitted when that was not attempted.
 */
membersRefreshed?: boolean,
/**
 * ID of the operation that changed the group, when one did. Omitted otherwise.
 */
operationId?: string,
/**
 * How the change arrived, such as `live`, `catchup` or `contact_sync`. Omitted when
 * `source` says it.
 */
origin?: string,
/**
 * Whether the whole change reached the profile.
 */
profileProjection: ProfileProjection,
/**
 * How many of the operation's steps WeChat answered, for an operation. Omitted otherwise.
 */
receiptCount?: number,
/**
 * `accepted_steps` when WeChat accepted an operation's steps. Omitted otherwise.
 */
remoteOutcome?: string,
/**
 * What changed the group: `native_mutation`, `remote_sync`, `remote_sync_refresh` or
 * `metadata_refresh`.
 */
source: string, };
export type ContactUpdatedEvent = {
/**
 * The change an operation made, such as `update_remark` or `mute`, when an operation made
 * it. Omitted otherwise.
 */
action?: string,
/**
 * ID of the contact. Null only when an operation did not record it.
 */
contactId: string | null,
/**
 * ID of the operation that changed the contact, when one did. Omitted otherwise.
 */
operationId?: string,
/**
 * How the change arrived: `live`, `catchup` or `contact_sync` when it came from WeChat,
 * `native_mutation` for a mute set here, `lookup` when a lookup that gave up released the
 * contact's saved settings. Omitted for other edits made here.
 */
origin?: string,
/**
 * The contact's new relationship to this account, such as `removed`, when that changed.
 * Omitted otherwise.
 */
relationship?: string,
/**
 * ID of a friend request the operation recorded, for an edit operation such as
 * `update_remark`. Null when it recorded none; omitted for other changes.
 */
requestId?: string | null,
/**
 * Where the change came from, for a change WeChat sent. Omitted otherwise.
 */
source?: ContactChangeSource, };
export type FriendRequestUpdatedEvent = {
/**
 * The change an operation made, such as `accept_friend`, when an operation made it.
 * Omitted otherwise.
 */
action?: string,
/**
 * ID of the contact the operation recorded, for an operation. Null when it recorded none;
 * omitted otherwise.
 */
contactId?: string | null,
/**
 * ID of the operation that changed the request, when one did. Omitted otherwise.
 */
operationId?: string,
/**
 * ID of the friend request. Null only when an operation did not record it.
 */
requestId: string | null,
/**
 * What changed the request: `contact_sync` or `remote_sync`. Omitted for operations.
 */
source?: string, };
export type ContactLabelsUpdatedEvent = {
/**
 * How many labels the account has now.
 */
labelCount: number, };
export type AccountUpdatedEvent = {
/**
 * ID of the account.
 */
accountId: string,
/**
 * The account's new sign-in state, such as `logged_out` or `saved_unvalidated`, when it
 * changed. Omitted otherwise.
 */
authentication?: string,
/**
 * True when signing out also stopped the saved sign-in from being used again. Omitted
 * otherwise.
 */
autoLoginSuppressed?: boolean,
/**
 * The account's new connection state, `disconnected`, when it changed. Omitted otherwise.
 */
connection?: string, };
export type AccountConnectionEvent = {
/**
 * `logged_out` when the account was signed out. Omitted otherwise.
 */
authentication?: string,
/**
 * The renewal tried before signing out, when one was. Omitted otherwise.
 */
renewal?: RenewalReport,
/**
 * WeChat's service code, `-13` when it rejected the session. Null when the session was
 * missing rather than rejected; omitted when unrelated to a rejection.
 */
serviceCode?: number | null,
/**
 * The kind of request WeChat rejected. Omitted when unrelated to a rejection.
 */
source?: string,
/**
 * What happened.
 */
state: ConnectionState, };
export type AccountSettingsUpdatedEvent = {
/**
 * ID of the account.
 */
accountId: string,
/**
 * The settings as they were saved.
 */
settings: AccountSettings, };
export type OperationUpdatedEvent = {
/**
 * ID of the operation. Read it with the operations route for its result.
 */
id: string,
/**
 * Kind of operation, such as `login`, `logout`, `recall`, `group_mutation` or `moment_post`.
 */
kind: string,
/**
 * The operation's new state, such as `running`, `succeeded`, `failed` or `needs_review`.
 */
state: string, };
export type SendUpdatedEvent = NativeSendIntent | JobUpdatedEvent;
export type JobUpdatedEvent = {
/**
 * ID of the account the job belongs to.
 */
accountId: string,
/**
 * ID of the attachment being downloaded. Null for sends.
 */
assetId: string | null,
/**
 * How many times the job has been started, not counting a batch's automatic retries.
 */
attempts: number,
/**
 * True when a cancel has been requested for the job.
 */
cancelRequested: boolean,
/**
 * Bytes transferred so far, when the job reports progress.
 */
completedBytes: number | null,
/**
 * When the job was created, as an RFC 3339 time.
 */
createdAt: string,
/**
 * Job ID.
 */
id: string,
/**
 * Job ID again, under the name other events use.
 */
jobId: string,
/**
 * Kind of job, such as `send`, `download` or `sticker_prepare`.
 */
kind: string,
/**
 * Current step, such as `queued`, `uploading`, `submitting` or `completed`.
 */
phase: string,
/**
 * Error code of the last failure. Null when there has been none.
 */
reason: string | null,
/**
 * Details of the outcome. Its fields depend on the job; null until there is something to
 * report.
 */
result: unknown,
/**
 * True when the job can be retried.
 */
retryable: boolean,
/**
 * WeChat's ID of the sent message once WeChat accepted it.
 */
serverMessageId: string | null,
/**
 * ID of the uploaded source being sent. Null for downloads.
 */
sourceId: string | null,
/**
 * Where the job stands, such as `queued`, `running`, `available`, `accepted`, `failed` or
 * `needs_review`.
 */
state: string,
/**
 * ID of the chat a send goes to. Null for downloads.
 */
threadId: string | null,
/**
 * Total bytes to transfer, when known.
 */
totalBytes: number | null,
/**
 * When the job last changed, as an RFC 3339 time.
 */
updatedAt: string, };
export type MediaReadyEvent = {
/**
 * ID of the account.
 */
accountId: string,
/**
 * ID of the attachment whose bytes can now be read.
 */
assetId: string,
/**
 * ID of the job that fetched it. Null when no job did, such as bytes found in the profile.
 */
jobId: string | null, };
export type FavoritesSyncEvent = { "state": "complete",
/**
 * What the run saved.
 */
report: FavoritesReport,
/**
 * Why the run started.
 */
scene: "opened" | "notified" | "login", } | { "state": "failed",
/**
 * Error code of the failure, when it has one. Null otherwise.
 */
errorCode: string | null,
/**
 * Why the run started.
 */
scene: "opened" | "notified" | "login", };
export type StickerCollectionsChangedEvent = {
/**
 * Which collection changed.
 */
collectionId: StickerCollectionId,
/**
 * The collection's new revision.
 */
revision: string, };
export type MetadataChangedEvent = {
/**
 * How many fetched items could not be saved.
 */
failedItems: number,
/**
 * What was fetched.
 */
kind: MetadataKind,
/**
 * Whether everything fetched was saved.
 */
profileProjection: ProfileProjection,
/**
 * ID of the fetch.
 */
receiptId: string,
/**
 * How many records were saved.
 */
recordCount: number, };
export type MomentNoticeReadEvent = {
/**
 * Where the read came from: `local` or `remote`.
 */
origin: MomentNoticeReadOrigin,
/**
 * Read-through cutoff in Unix seconds: for `local` reads, the highest
 * `create_time` across stored notices (or null when none has a positive
 * timestamp); for `remote` reads, the cutoff sent by the other device (or
 * null when the remote control omitted one to clear all unread notices).
 */
upTo: number | null,
/**
 * How many stored unread notices were marked read.
 */
updated: number, };
export type MomentFeedUpdatedEvent = {
/**
 * Latest friend post ID observed in Moments sync, an unsigned 64-bit
 * number written in decimal.
 */
latestMomentId: string,
/**
 * Author's WeChat ID.
 */
author: string,
/**
 * Author's display name from the sync object, when given.
 */
authorName: string | null,
/**
 * Creation time of that latest post in Unix seconds.
 */
createdAt: bigint, };
export type MomentFeedReadEvent = {
/**
 * Where the read came from: `local` or `remote`.
 */
origin: MomentFeedReadOrigin,
/**
 * Read-through cutoff in Unix seconds: for `local` reads, the value
 * stored in `SnsTopItem_1` (or null when no feed indicator row is
 * stored); for `remote` reads, the cutoff sent by the other device (or
 * the outer status notification timestamp when `<arg>` carried none).
 */
upTo: number | null,
/**
 * Whether the stored feed indicator changed from unread to read.
 */
cleared: boolean, };
export type MomentPublishedEvent = {
/**
 * Post ID, an unsigned 64-bit number written in decimal.
 */
momentId: string,
/**
 * This account's own WeChat ID.
 */
author: string,
/**
 * Author's display name from WeChat's post object, when given.
 */
authorName: string | null,
/**
 * Creation time of the post in Unix seconds.
 */
createdAt: bigint,
/**
 * Where the publish was first observed: `local` when recorded from this
 * daemon's publish reply, or `remote` when first observed in Moments sync
 * (usually from another device, though a post sent through this daemon can
 * occasionally arrive this way).
 */
origin: MomentPublishedOrigin,
/**
 * ID of the `moment_post` operation when `origin` is `local`. Omitted
 * when `origin` is `remote`.
 */
operationId?: string, };
/** The data of each documented event kind. */
export type NativeEventDataMap = {
  "message.committed": MessageCommittedEvent;
  "message.updated": MessageUpdatedEvent;
  "message.recalled": MessageRecalledEvent;
  "thread.updated": ThreadUpdatedEvent;
  "thread.read-state": ThreadReadStateEvent;
  "group.updated": GroupUpdatedEvent;
  "contact.updated": ContactUpdatedEvent;
  "friend_request.updated": FriendRequestUpdatedEvent;
  "contacts.labels.updated": ContactLabelsUpdatedEvent;
  "account.updated": AccountUpdatedEvent;
  "account.connection": AccountConnectionEvent;
  "account.settings_updated": AccountSettingsUpdatedEvent;
  "operation.updated": OperationUpdatedEvent;
  "send.updated": SendUpdatedEvent;
  "job.updated": JobUpdatedEvent;
  "media.ready": MediaReadyEvent;
  "favorites.sync": FavoritesSyncEvent;
  "sticker-collections.changed": StickerCollectionsChangedEvent;
  "metadata.changed": MetadataChangedEvent;
  "moment_notice.committed": MomentNotice;
  "moment_notice.removed": MomentNoticeRemoved;
  "moment_notice.read": MomentNoticeReadEvent;
  "moment_feed.updated": MomentFeedUpdatedEvent;
  "moment_feed.read": MomentFeedReadEvent;
  "moment.published": MomentPublishedEvent;
};
/** An event kind documented for consumers, with a typed payload. */
export type NativeConsumerEventKind = keyof NativeEventDataMap;
/** An event kind kept for diagnosis. Its data is untyped and may change or disappear without notice. */
export type NativeDiagnosticEventKind = Exclude<EventKind, NativeConsumerEventKind>;
/** A `NativeEvent` of consumer kind `K`, with its typed data. */
export type NativeEventOf<K extends NativeConsumerEventKind> = Omit<NativeEvent, "kind" | "data"> & { kind: K; data: NativeEventDataMap[K] };
/** A `NativeEvent` of a kind this SDK knows, which narrows on `kind`. */
export type NativeKnownEvent = { [K in NativeConsumerEventKind]: NativeEventOf<K> }[NativeConsumerEventKind] | (Omit<NativeEvent, "kind"> & { kind: NativeDiagnosticEventKind });
/** Every consumer event kind. */
export const NATIVE_CONSUMER_EVENT_KINDS = ["message.committed", "message.updated", "message.recalled", "thread.updated", "thread.read-state", "group.updated", "contact.updated", "friend_request.updated", "contacts.labels.updated", "account.updated", "account.connection", "account.settings_updated", "operation.updated", "send.updated", "job.updated", "media.ready", "favorites.sync", "sticker-collections.changed", "metadata.changed", "moment_notice.committed", "moment_notice.removed", "moment_notice.read", "moment_feed.updated", "moment_feed.read", "moment.published"] as const;
/** Every diagnostic event kind. */
export const NATIVE_DIAGNOSTIC_EVENT_KINDS = ["account.push", "projection.blocked", "group.refresh_blocked"] as const;
