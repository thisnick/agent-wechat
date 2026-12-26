# @agent-wechat/shared

## 3.14.0

### Minor Changes

- [#1511](https://github.com/thisnick/agent-wechat/pull/1511) [`c1676fb`](https://github.com/thisnick/agent-wechat/commit/c1676fb5a3ce03c35c8570f3d10b0a5d6ed2e555) Thanks [@thisnick](https://github.com/thisnick)! - Add desktop UI support for group pinned messages (dismissible top strip, Conversation details Pinned messages list, Pin/Unpin in the message menu with confirmation and 5-pin replace-earliest prompt) and group administration (Owner/Admin member badges, Join approval toggle/status, and the owner-only Administrators dialog). Also promote the message overflow menu to the browser top layer with viewport-aware upward flipping so it is never covered by the composer on the last message or in a short window.

- [#1515](https://github.com/thisnick/agent-wechat/pull/1515) [`752c5a4`](https://github.com/thisnick/agent-wechat/commit/752c5a45577e880bbb3d171cb8091f438720e67c) Thanks [@thisnick](https://github.com/thisnick)! - Expose read-only Mini Program card (`49/33` and `49/36`) link details in an optional `miniProgram` object (`appId`, `appUsername`, `pagePath`, and `hasShareToken`) on single-message reads (`GET /v1/accounts/{account}/messages/{id}` and `wx messages get`) without returning raw share tokens. `summary` stays identical between list and single-message reads, and `miniProgram` is omitted from message and chat lists, search, exports, events, quoted/combined cards, and OpenClaw inbound model text.

- [#1516](https://github.com/thisnick/agent-wechat/pull/1516) [`3ae5f83`](https://github.com/thisnick/agent-wechat/commit/3ae5f834f043be82cfa783463374a8e453f9c482) Thanks [@thisnick](https://github.com/thisnick)! - Add desktop UI support for pinning your own Moments posts to the top of your album (overflow menu action, `Pinned` pill, pinned-first ordering in Feed view, dedicated Pinned section in Grid view, and read-only pinned display on friend albums) and starring Favorites (detail topbar `Star`/`Starred` toggle with honest unknown state, sidebar star indicator, and a **Starred** filter pill backed by a new `GET /v1/accounts/{account}/favorites?starred=true|false` query parameter, `wx favorites list --starred` CLI flag, and `favorites(..., { starred })` SDK option).

- [#1490](https://github.com/thisnick/agent-wechat/pull/1490) [`c0f8c70`](https://github.com/thisnick/agent-wechat/commit/c0f8c7097f61dda255105064a946cf1d40686db3) Thanks [@thisnick](https://github.com/thisnick)! - Add support for viewing, setting, clearing, and listing active icons for your own 24-hour WeChat personal status across `wechat-protocol`, the daemon HTTP API (`/v1/accounts/{account}/profile/status` and `/icons`), `wx me status`, the TypeScript SDK, and the Me Hub UI with explicit visibility selection and audience preview (building on `#1457` by `@teest114514`).

- [#1524](https://github.com/thisnick/agent-wechat/pull/1524) [`b918f78`](https://github.com/thisnick/agent-wechat/commit/b918f784f5a31ac4325c92d056279b2e2f566234) Thanks [@thisnick](https://github.com/thisnick)! - Add the opt-in `allowUnsafeProtocol` server configuration switch, the dedicated `unsafe-rpc` token scope (which refuses the owner token and `admin` directly as an accident guard), the hidden `POST /v1/accounts/{account}/unsafe/rpc` route and `wx unsafe rpc` CLI command for raw authenticated short-link requests with body-free idempotency receipts and zero body logging, simulator support, and an OpenClaw gateway facade block on `/unsafe/*`.

  Rollback note: earlier releases reject unknown keys in `server/config.toml` (`deny_unknown_fields`). If you add `allowUnsafeProtocol` (even `= false`) to `server/config.toml`, remove that line before downgrading to a previous version.

## 3.13.0

### Minor Changes

- [#1413](https://github.com/thisnick/agent-wechat/pull/1413) [`55d341b`](https://github.com/thisnick/agent-wechat/commit/55d341bdf46ed3909e5337d000f38fcaca4f3503) Thanks [@thisnick](https://github.com/thisnick)! - Recall up to 100 messages of one chat together with `wx messages recall ID... --server-id SERVER_ID...` or `POST /v1/accounts/{account}/messages/recall`. WeChat gets one request for all of them, and the result has one entry per message, because messages of the same batch can end differently. If one of them is too old to recall, nothing is recalled and the error names the messages that are too old. `wechat-protocol` gets `recall_messages` for the same request. Thanks @teest114514 for the original implementation.

- [#1410](https://github.com/thisnick/agent-wechat/pull/1410) [`4667130`](https://github.com/thisnick/agent-wechat/commit/4667130183f4181818ef511debac2badc8d0c3e0) Thanks [@thisnick](https://github.com/thisnick)! - Mark a chat unread with `wx chats unread`, `PUT /threads/{thread}/unread-mark` or `markUnread()` in the TypeScript SDK. The mark is saved in the WeChat profile and sent to your other devices, and a mark made on another device arrives here. Chats now report `markedUnread` and `badgeCount`, and marking a chat read also removes the mark. Opening a chat on your phone now also marks it read here when the phone's notice doesn't name its last message; before, such a notice was skipped. `wechat-protocol` adds `NativeClient::notify_session_mark` and `parse_remote_thread_unread`; `wechat-profile` adds `apply_thread_unread_mark`. Thanks to @teest114514.

- [#1436](https://github.com/thisnick/agent-wechat/pull/1436) [`1f3abb6`](https://github.com/thisnick/agent-wechat/commit/1f3abb60d8e1b3aadd9bbbbb67049b90f1749d6c) Thanks [@thisnick](https://github.com/thisnick)! - Set WeChat reminders about messages: `wx messages reminders add|list|remove`, or `GET` and `POST /v1/accounts/{account}/message-reminders` and `DELETE` on one of them. WeChat keeps the reminders, so the list has those set on a phone too. `wechat-protocol` gets `create_message_reminder`, `message_reminders` and `remove_message_reminder` for the requests behind it. Thanks @teest114514 for the original implementation.

- [#1441](https://github.com/thisnick/agent-wechat/pull/1441) [`304ce3f`](https://github.com/thisnick/agent-wechat/commit/304ce3fbef5e3426fd59db89640fc426496fcc51) Thanks [@thisnick](https://github.com/thisnick)! - Translate a message with WeChat's own translation: `wx messages translate MESSAGE_ID --to en` or `POST /v1/accounts/{account}/messages/{message}/translation`. It works for a text message, the text of a reply, and a voice note that was turned into text. The translation is saved with the message, as the official app does, and the message then has it as `translation`, with the `provider` that made it. Another language replaces it, and `--clear` or `DELETE` on the same route removes it. `wechat-protocol` gets `translate_texts` and `detect_text_language` for the requests behind it. Thanks @teest114514 for the original implementation.

- [#1404](https://github.com/thisnick/agent-wechat/pull/1404) [`9a14a0e`](https://github.com/thisnick/agent-wechat/commit/9a14a0e11be9dd73b67588fc3e1bf6458b3d3afe) Thanks [@thisnick](https://github.com/thisnick)! - Look up a Mini Program by its AppID with `wx miniprogram info` (name, description, icon, released version, subpackages and allowed addresses), and download its released package with `wx miniprogram fetch`, as a `.wxapkg` file or unpacked into a new directory. The package is checked against WeChat's MD5 and never run. The API adds `GET /v1/accounts/{account}/mini-programs/{app}` and `GET /v1/accounts/{account}/mini-programs/{app}/packages/{version}/whole`, and `wechat-protocol` adds the matching requests. Thanks to @teest114514.

- [#1416](https://github.com/thisnick/agent-wechat/pull/1416) [`7251e52`](https://github.com/thisnick/agent-wechat/commit/7251e528494a6db6ab45faa6bc4a84c8834214d4) Thanks [@thisnick](https://github.com/thisnick)! - Send a location pin with `wx messages send CHAT_ID --location LAT,LON --title NAME` or `kind: "location"` on `POST /v1/accounts/{account}/sends`. The pin is saved to your own chat history like other messages. Coordinates are WGS-84, as GPS gives them, and are converted for mainland China, where WeChat uses GCJ-02; add `--coordinate-system gcj02` to send numbers copied from WeChat, Tencent Maps or Amap unchanged.

  Locations you read are now WGS-84 too: for a pin or favorite in mainland China, `latitude` and `longitude` change by up to about 700 meters, and `coordinateSystem` is `wgs84` instead of `unknown`. The place of a Moments post is converted in the same way. WeChat's own numbers are in the new `wechatLatitude` and `wechatLongitude`. Elsewhere the numbers stay the same.

  `wechat-protocol` gets `location::static_location_xml`, which builds the pin's message XML, and `wechat-profile` gets `ProfileReader::moment_place_ids`. Thanks @teest114514 for the original implementation.

- [#1440](https://github.com/thisnick/agent-wechat/pull/1440) [`e055972`](https://github.com/thisnick/agent-wechat/commit/e055972d9202cfedae78e853dd3fbf86eb959703) Thanks [@thisnick](https://github.com/thisnick)! - Turn a voice note into text with WeChat's own transcription: `wx messages transcribe MESSAGE_ID` or `POST /v1/accounts/{account}/messages/{message}/transcript`. The daemon downloads the note if needed, sends its audio to WeChat and saves the text with the message, as the official app does. The message then has it as `transcript`, with the `provider` that made it, and asking again returns the saved text. OpenClaw's own voice transcription is unchanged. `wechat-protocol` gets the requests behind it as `check_voice_trans`, `upload_voice_for_trans` and `get_voice_trans_result`. `wechat-profile` reads and saves these results with `Message::saved_transcript`, `Message::saved_translation` and `apply_message_result`, and a recall now removes them, as in the official app. Thanks @teest114514 for the original implementation.

### Patch Changes

- [#1430](https://github.com/thisnick/agent-wechat/pull/1430) [`ca5f539`](https://github.com/thisnick/agent-wechat/commit/ca5f5395b0f5b061b46690fa2d95923a9443a21a) Thanks [@thisnick](https://github.com/thisnick)! - The place of a Moments post whose saved latitude and longitude are exchanged is now read in the right order, when the saved latitude is beyond 90 degrees and so can't be one. Other exchanged pairs can't be recognized and stay as saved.

## 3.12.0

### Minor Changes

- [#1375](https://github.com/thisnick/agent-wechat/pull/1375) [`7ba95d2`](https://github.com/thisnick/agent-wechat/commit/7ba95d28e977ddfcafcb8e521d67759993c00b22) Thanks [@thisnick](https://github.com/thisnick)! - Add the `moment.published` consumer SSE event so clients listening on `/v1/accounts/{account}/events/stream` know when the account owner publishes a Moments post, while keeping `SnsTopItem_1`, `GET /v1/accounts/{account}/moments/status`, and `moment_feed.updated` strictly friend-only.

  - **Local publish:** When `POST /v1/accounts/{account}/moments` is accepted, the daemon atomically transitions the `moment_post` operation to `done` and emits `moment.published` with `origin: "local"` and `operationId`.
  - **Moments sync:** Self-authored posts observed in Moments sync (`CmdId 45`) emit `moment.published` with `origin: "remote"` (omitting `operationId`), skipping album cover updates (`contentStyle == 7`) and posts with a local deletion receipt. Both paths share the `event:moment-published:{momentId}` once-only receipt so a local publish followed by a sync echo or replay emits at most once.
  - **SDK & docs:** Export `MomentPublishedEvent` and `MomentPublishedOrigin` in `@agent-wechat/shared` (`knownEvent` / `isEventKind` narrow on `"moment.published"`) and clarify friend-only vs self-published Moments event semantics in the English docs.

## 3.11.0

### Minor Changes

- [#1327](https://github.com/thisnick/agent-wechat/pull/1327) [`d8babe8`](https://github.com/thisnick/agent-wechat/commit/d8babe8ee2fa3054132162e312607df35b5e1a3c) Thanks [@thisnick](https://github.com/thisnick)! - Expose Moments feed update wakeups (`SnsTopItem_1`) across the event stream, HTTP API, SDK, CLI, and client UI.

  - **SSE events:** `moment_feed.updated` fires once per newly observed unread friend post ID (`latestMomentId`, `author`, `authorName`, `createdAt`) when Moments sync (`CmdId 45`) updates `SnsTopItem_1`, deduplicated so server re-delivery of the same top post on later notice syncs does not re-emit. Because WeChat delivers ordinary friend posts on periodic heartbeat/sync and coalesces bursts to the latest post, consumers should fetch page 1 via `GET /moments` on wakeup. `moment_feed.read` fires when the feed indicator is marked read locally or from another device (`MomentsTimelineStatus`, AddMsg type 51 opcode 9).
  - **HTTP API, SDK & CLI:** Added `GET /v1/accounts/{a}/moments/status` (local `sns.db` read returning `feed` indicator and `unreadNoticeCount` without querying WeChat) and `POST /v1/accounts/{a}/moments/read` (`read-state` scope, idempotent, no `Idempotency-Key`), with SDK methods `momentsStatus()` and `markMomentsRead()`, and CLI commands `wx moments status` and `wx moments read [--up-to]`.
  - **Client UI:** Added the Moments left-rail dot (shown when unread friend posts exist with 0 unread notices; numeric notice badge retains precedence), `Feed` tab dot, and a non-disruptive in-feed wakeup pill ("New posts · Latest from … · Refresh") that refreshes page 1 and marks the feed read on click, clearing immediately on remote `moment_feed.read`.
  - **Published Rust crates:** `wechat-protocol` adds `RemoteMomentFeedRead` and `parse_remote_moment_feed_read` (`MomentsTimelineStatus`, opcode 9). `wechat-profile` adds `MomentFeedIndicatorRecord`, `MomentFeedRead`, `ProfileReader::moment_feed_indicator`, `ProfileReader::unread_moment_notice_count`, and `apply_moment_feed_read`.

- [#1328](https://github.com/thisnick/agent-wechat/pull/1328) [`0ce3ba8`](https://github.com/thisnick/agent-wechat/commit/0ce3ba8cd9aa2bd81a704c93ef449172ec0b45bf) Thanks [@thisnick](https://github.com/thisnick)! - Add scoped access key (API token) management in **Settings → Access keys** across the desktop and web UI, backed by registry schema v5 token metadata (`tokenPrefix`, `createdAt`, `lastUsedAt`, `revokedAt`), `wxk_`-prefixed token generation, typed `/v1/tokens` HTTP/SDK contracts, `GET /v1/status` caller `auth` capability metadata, human-readable `wx tokens list` table output, and protected `0600` token file export on desktop.

## 3.10.1

### Patch Changes

- [#1315](https://github.com/thisnick/agent-wechat/pull/1315) [`2a5f2ce`](https://github.com/thisnick/agent-wechat/commit/2a5f2ce925de6fb05c31ded9e250dd086e73926f) Thanks [@muzi-xiaoren](https://github.com/muzi-xiaoren)! - Preserve PNG avatars within the 10 MiB upload limit (stripping source metadata and falling back to JPEG if PNG output exceeds 10 MiB) and raise the prepared avatar edge limit to 2560 pixels across `wechat-media` and the desktop crop dialog without enlarging smaller crops. Lower CGI 157 avatar upload chunks to 192 KiB with mid-stream transport fallback to 60 KiB / 8 KiB (excluding server rejections), automatically retry once as a 1440 px JPEG if WeChat rejects a PNG or >1440 px upload with `ret = -2`, project validated server-returned PNG or JPEG avatars (within 2 MiB, with bounded JPEG fallback) into `head_image.db`, preserve explicit binary `Content-Type` headers in `@agent-wechat/shared`, and keep Moments covers on the existing JPEG path. Thanks @muzi-xiaoren!

## 3.10.0

### Minor Changes

- [#1298](https://github.com/thisnick/agent-wechat/pull/1298) [`bdd36f0`](https://github.com/thisnick/agent-wechat/commit/bdd36f09f47f8de24b8be8c6431752fe58b48796) Thanks [@thisnick](https://github.com/thisnick)! - Distinguish factual `article_unavailable` reasons and extract structured visible media from Official Account articles (#1282).

  - HTTP 502 `article_unavailable` responses now include an optional factual `reason` (`authorization_invalid`, `destination_not_allowed`, `timeout`, `response_too_large`, `fetch_failed`, `redirect_not_allowed`, `too_many_redirects`, `http_status`, `body_missing`, or `body_empty`) and, for `http_status`, an integer `upstreamStatus` (`100..=599`). Raw transport errors, authorized URLs, request headers, and page HTML are discarded and never returned. `wx` (human and `--json` output) and `NativeApiError` in `@agent-wechat/shared` surface `reason` and `upstreamStatus`.
  - `MessageArticle` adds an optional `media` list of visible images, videos, audio items, embedded players, and ID-only references declared inside `#js_content` in document order (distinguishing `direct`, `player`, and `reference` without synthesizing playback URLs). Media-only articles now succeed with empty `markdown` and populated `media`, and `wx` and the client UI article reader render them cleanly. Thanks to @yingjvwairen for the proposal.

- [#1293](https://github.com/thisnick/agent-wechat/pull/1293) [`4575bdc`](https://github.com/thisnick/agent-wechat/commit/4575bdcfa8cdc2870b15428df4bbe225138640b8) Thanks [@thisnick](https://github.com/thisnick)! - Send a photo, video, media batch or sticker as a reply to an earlier saved message. `wx messages send` accepts `--quote-message-id` and `--quote-server-id` with `--image` and `--video` (including multi-item batches and `--as-set`, where only the first item carries the reply reference), and `wx stickers send` accepts the same quote flags. The HTTP `POST /v1/accounts/{account}/sends` route and TypeScript SDK accept an optional `quote` on `image`, `video`, `media_batch` and `sticker` sends (requiring both `read` and `send` scope), and refuse `quote` on files, voice notes and other unsupported kinds with `unsupported_quote_send_kind`. `wechat-protocol` adds `MediaQuote`, `MediaSendOptions`, `send_image_with_options`, `send_video_with_options` and `send_sticker_chunk_with_quote_raw`.

- [#1293](https://github.com/thisnick/agent-wechat/pull/1293) [`d0b5243`](https://github.com/thisnick/agent-wechat/commit/d0b5243909bcdc14a611dcffb5c233e1caad5614) Thanks [@thisnick](https://github.com/thisnick)! - Send a voice note as a reply to an earlier saved message. `wx messages send --voice` accepts `--quote-message-id` and `--quote-server-id`, and `POST /v1/accounts/{account}/sends` with `kind: "voice"` accepts an optional `quote` (requiring both `read` and `send` scope). Each upload piece of a quoted voice note carries `<extcommoninfo><refermsg>` in CGI 127 field 24, and when audio longer than 60 seconds is split into multiple voice notes, only the first note carries the reply. `wechat-protocol` adds `VoiceUpload::with_quote`, `VoiceUpload::quote` and `send_voice_with_quote`.

- [#1302](https://github.com/thisnick/agent-wechat/pull/1302) [`8290529`](https://github.com/thisnick/agent-wechat/commit/82905295d00eeb625e6f47ea747f682fbd08b2ee) Thanks [@thisnick](https://github.com/thisnick)! - Accept either `messageId`, `serverId`, or both in quote/reply references across `POST /v1/accounts/{account}/sends` (`text`, `image`, `video`, `voice`, `media_batch`, and `sticker`), `wx messages send`, `wx stickers send`, and the TypeScript SDK. Supplying both fields continues to cross-check the saved row's server ID and preserves existing idempotency request hashes and `wx` receipt bindings; supplying only `messageId` reads the saved row's server ID (refusing rows without one as `quote_target_unavailable`), and supplying only `serverId` looks up the unique message in the target chat.

## 3.9.0

### Minor Changes

- [#1270](https://github.com/thisnick/agent-wechat/pull/1270) [`4cb89da`](https://github.com/thisnick/agent-wechat/commit/4cb89da91c848cd7c4b4128bb38fc6a3ccb8d4ca) Thanks [@thisnick](https://github.com/thisnick)! - Send 2 to 99 images and videos in one go, one after another in order, and optionally have WeChat show them together as one set. `wx messages send` takes repeated `--image` and `--video` flags and `--as-set`; the HTTP API takes a `media_batch` send (`client.sendMediaBatch` in the TypeScript SDK), returns one `send_batch` job, keeps sending past a failed item and ends `partial`, and its retry sends again only the items that can be retried. `wechat-protocol` adds `MediaGroup`, `send_image_with_group` and `send_video_with_group`. Thanks to @muzi-xiaoren for the original image grouping work (#1258).

## 3.8.0

### Minor Changes

- [#1201](https://github.com/thisnick/agent-wechat/pull/1201) [`ef73d81`](https://github.com/thisnick/agent-wechat/commit/ef73d812e4f3e14091e041e5f1c9d608cbf3409b) Thanks [@thisnick](https://github.com/thisnick)! - Add Favorites media preview/download and rich note editing, Moments Channels video playback with HTTP Range streaming, progressive image loading, unified media downloads, and matching `wx moments` CLI commands.

  - **Favorites media & rich notes (`client-ui`):** Show sidebar thumbnails, photo previews and lightbox, inline video/Sight playback, file downloads, sanitized `WeNoteHtmlFile` rendering, `#1202` rich note creation/editing (`note.blocks`), and clean handling of `image_size_limit` (>25 MB).
  - **Moments Channels & HTTP Range streaming (`wechat-protocol`, `wechat-core`, `wechat-api`, `shared`, `desktop`, `client-ui`):** Stream Moments Channels videos (including videos larger than 512 MiB) and cached Moments videos with HTTP `Range` (`206 Partial Content`), add `POST /v1/accounts/{account}/media-tickets` short-lived stream tickets, add Tauri desktop `wxmedia` Range streaming and streaming save-dialog support for media/Moments paths, and render Moments Channels posts with the shared chat `ChannelsVideoCard` and `ChannelsLiveCard`.
  - **Progressive loading & unified downloads (`client-ui`):** Show shared minimal shimmer/spinner loading indicators, thumbnail-to-full progressive image loading, retryable failed states, and a unified download action across Chat, Favorites, and Moments (including `MediaLightbox` and post overflow `"Download"` / `"Download all"`).
  - **CLI (`wx`):** Add `wx moments notices read`, add `wx moments download <ID>... [--output] [--format zip|dir] [--thumb] [--dry-run]` reusing the shared download bundler and exit codes, and stream `wx moments media` directly to disk (including Channels videos and covers).

- [#1201](https://github.com/thisnick/agent-wechat/pull/1201) [`9fc31e0`](https://github.com/thisnick/agent-wechat/commit/9fc31e0bbab92644f84b159d01f30473d62a89a6) Thanks [@thisnick](https://github.com/thisnick)! - Sync Moments notice read state across devices.

  - **HTTP API & SDK:** Add `POST /v1/accounts/{account}/moment-notices/read` (`read-state` scope, no `Idempotency-Key`) and `NativeWeChatClient.markMomentNoticesRead()` to mark unread rows read in `sns/sns.db` (`SnsMessage_tmp3.is_unread = 0`), emit a `moment_notice.read` consumer event (`origin: "local" | "remote"`, `upTo`, `updated`), and send WeChat's `StatusNotify` (CGI 251) opcode 7 `MomentsUnreadMsgStatus` notification with the latest notice's `create_time`.
  - **Incoming cross-device sync:** Handle incoming `AddMsg` type 51 (`StatusNotify` opcode 7, `MomentsUnreadMsgStatus`) during NewSync, clearing unread notices up to the reported cutoff (or all unread notices when empty or `0`) in `sns/sns.db` and emitting `moment_notice.read` once per receipt.
  - **Rust crates:** Add `MomentNoticesReadNotification`, `NativeClient::notify_moment_notices_read`, `AsyncAccountRequest::notify_moment_notices_read`, `read_control::RemoteMomentNoticesRead`, and `read_control::parse_remote_moment_notices_read` to `wechat-protocol`, and `MomentNoticesRead` and `apply_moment_notices_read` to `wechat-profile`.

- [#1201](https://github.com/thisnick/agent-wechat/pull/1201) [`da833be`](https://github.com/thisnick/agent-wechat/commit/da833bef2925171472f98504af65caa8bb4f0ea6) Thanks [@thisnick](https://github.com/thisnick)! - Add the Favorites two-pane workspace (`Chats · Contacts · Favorites`), item detail views, tags management, cloud quota bar, distraction-free new note and text snippet creation, and the chat message `Favorite` action, along with simulator Favorites support and the `isFavoritableMessage` helper in `@agent-wechat/shared`.

## 3.7.0

### Minor Changes

- [#1164](https://github.com/thisnick/agent-wechat/pull/1164) [`e40f381`](https://github.com/thisnick/agent-wechat/commit/e40f381a25edcc6bcff8541289bc979bd896c4cc) Thanks [@thisnick](https://github.com/thisnick)! - **Breaking change on the event stream:** the daemon no longer sends `contacts.updated`. A contact record changed by a sync with WeChat is now announced as `contact.updated`, with the same `contactId` and `origin` and a new `source` field set to `remote_sync`; a mute set here on a contact's chat is `contact.updated` with `operationId`, `action` `mute` and `origin` `native_mutation`. A client that listened for `contacts.updated` must listen for `contact.updated` instead, and can tell a contact-sync burst apart by `source`. Events stored before the upgrade keep their old kind, so replaying from an older cursor can still return `contacts.updated` rows. The SDK drops `ContactsUpdatedEvent` and adds `ContactChangeSource`.

  `message.updated` now says why a message changed in more cases: `change` is `payment_status_changed` when a transfer or red packet changes status, `voice_note_finished` when a voice note that was still being recorded finishes, and `chat_history_expanded` when a forwarded chat history's full content is saved. Upload notices keep `file_upload_completed` and `file_upload_removed`; `change` is still omitted when the daemon doesn't know why. The SDK's `NATIVE_MESSAGE_CHANGE` lists the new values.

- [#1162](https://github.com/thisnick/agent-wechat/pull/1162) [`9e5b383`](https://github.com/thisnick/agent-wechat/commit/9e5b38351076076eb4b557291cda21d66b31b815) Thanks [@thisnick](https://github.com/thisnick)! - Document the account event log. Every event kind is now declared once in the daemon, and `interfaces/http/events.txt` lists each kind as `consumer` (documented, with typed data) or `diagnostic` (untyped data that may change without notice), with every field of each consumer kind's data. The SDK adds a payload type for each consumer kind, `NativeEventOf<K>` and `NativeKnownEvent`, which narrow on `kind`, the `NATIVE_CONSUMER_EVENT_KINDS` and `NATIVE_DIAGNOSTIC_EVENT_KINDS` lists, and the `knownEvent` and `isEventKind` helpers; `NativeEvent` is unchanged. Event kinds, field names and values on the wire are unchanged.

- [#1180](https://github.com/thisnick/agent-wechat/pull/1180) [`ffb7993`](https://github.com/thisnick/agent-wechat/commit/ffb7993e6568e52c8e27887035c6720cb199e9a5) Thanks [@thisnick](https://github.com/thisnick)! - Keep more diagnostic events out of the account event log. `GET /v1/accounts/{account}/events` and `/events/stream` no longer carry `account.control_observed`, `media.auto-download`, `contacts.sync`, `contacts.openim_sync`, `contacts.openim_job`, `contacts.lookup`, `credentials.projected`, `media.writeback_examined`, `profile.recovery-pending`, `profile.wal-conversion` or `profile.wal-conversion-skipped`, and these kinds are removed from `EventKind` and `NATIVE_DIAGNOSTIC_EVENT_KINDS`. A `metadata` operation (a contact, avatar, label or group refresh or sync started through `POST .../refresh`, `.../avatar/refresh`, `.../labels/refresh` or the contact and group sync routes) now announces only its final state in `operation.updated` (`succeeded`, `failed` and the other final states); its `queued` and `running` steps are no longer appended. A caller waiting for such an event still hears when it finishes, and `GET /v1/accounts/{account}/account-operations/{id}` still returns every step. `metadata.changed` still announces saved changes. `account.push` (`connected` and `reconnecting`), `projection.blocked` and `group.refresh_blocked` stay in the event log. Operators can read the counts for the removed diagnostic work from the development hub's `/wx-dev/counts` (`sync` list).

- [#1156](https://github.com/thisnick/agent-wechat/pull/1156) [`e599643`](https://github.com/thisnick/agent-wechat/commit/e5996433cf47fe684f95a7e2e836de51e4091652) Thanks [@thisnick](https://github.com/thisnick)! - Announce Moments notices on the account event stream (#1139). When the Moments sync saves a like, comment, reply or mention in the profile, the stream carries a `moment_notice.committed` event whose `data` is the notice exactly as `GET /v1/accounts/{account}/moment-notices` returns it, with the same `id`. When a deleted comment takes a notice off the list, a `moment_notice.removed` event carries its `id`, `momentId` and `commentId`. Both are appended after the `sns.db` write commits, once per notice (keyed by the notice's content, not its row ID), so they resume with the usual cursor and `Last-Event-ID`, and applying a staged Moments reply again after a restart adds a missing event without repeating one. The SDK adds the `MomentNoticeRemoved` type. `wechat-profile` adds `ProfileReader::moment_sync_notices` and `MomentSyncNotices`, which read back the notices a Moments sync write stored or deleted; `apply_moments_sync` is unchanged.

- [#1169](https://github.com/thisnick/agent-wechat/pull/1169) [`8125141`](https://github.com/thisnick/agent-wechat/commit/81251410aab09fa8b7aa568d71da9fcc23e8cb75) Thanks [@thisnick](https://github.com/thisnick)! - Share links, Official Account articles, Channels posts and live streams, LiteApp pages and Favorites notes to Moments, as the official Linux client shares them. `POST /v1/accounts/{account}/moments` takes six more `content` kinds: `link` (title, address, optional cover), `article` (title, address, optional Official Account ID, name, brand type and cover; with `photoSet` a photo-set article with its photo count and set cover), `channels_video` and `channels_live` (the Channels IDs and the player's values, kept as given; nothing is uploaded), `lite_app` (title, LiteApp ID, path, query and optional cover) and `note` (title, Favorites ID and items, with only the plain Favorites item fields accepted, and an optional cover). A cover is an upload ID or an `https://` image address, which the daemon downloads over HTTPS from a public host (an `http://` address is fetched as `https://`; at most 8 MiB, an image, no redirect) and uploads to the Moments CDN as a photo over the existing TLS-only uploader. A cover that can't be downloaded fails the job before anything is sent (`moment_cover_unavailable`); a bad cover address is refused (`invalid_moment_cover_url`, HTTP 400). Each kind runs the same `moment_post` job, with the same optional idempotency key and `needs_review` for an unknown outcome. Music, music share, Ting, Mini Program and Channels long-video posts are not offered: the official client can't publish them. The CLI's `wx moments post` gains `--link`, `--article` (with `--title`, `--account`, `--account-name`, `--brand-type`, `--photo-count`, `--photo-cover`), `--card FILE` for any shared kind, and `--cover`; the TypeScript SDK's `postMoment` takes the new kinds.

  `wechat-protocol`: `PostContent` gains `Link`, `PhotoArticle`, `ChannelsVideo`, `ChannelsLive`, `LiteApp` and `Note`, with `PostLink`, `PostPhotoArticle`, `PostChannelsVideo`, `PostChannelsMedia`, `PostChannelsLive`, `PostLiteApp`, `PostNote` and `PostNoteItem` and their constructors, and `CHANNELS_POST_TITLE`, `CHANNELS_POST_URL`, `PUBLIC_PHOTO_ACCOUNT_BRAND`, `NOTE_ITEM_FIELDS` and `MAX_NOTE_ITEMS`. `post_timeline_object` writes each shared kind with `contentDescScene` 3, its attribution, its subtrees in the official serializer's order and its covers as `<media>` photos; `post_client_id` uses each kind's composer type. The post request sets the same fields as a text post.

  Thanks @teest114514 for the first version of the rich post kinds and the API proposal, in #1086.

- [#1158](https://github.com/thisnick/agent-wechat/pull/1158) [`bc61597`](https://github.com/thisnick/agent-wechat/commit/bc615975fd73ca3bcaf59ab7532a5de8eb9c336a) Thanks [@thisnick](https://github.com/thisnick)! - Moments share cards (shared links, articles, songs, video links, notes, Mini Programs and LiteApps) offer only their cover's thumbnail, as the official client shows them. Asking for a full photo that isn't already saved answers `moment_media_full_not_offered` (404) without contacting WeChat, instead of a failed download; WeChat's image server refuses those addresses. Each listed media item has a new `full` field that says whether its full photo or video is offered. Official Account photo posts still download their full photos. A thumbnail request for a photo with no thumbnail address now downloads its full photo, as the official client does; for a share card, WeChat's image server may refuse it. `wechat-profile` adds `MomentMediaFiles` and `ProfileReader::moment_media_files`.

## 3.6.0

### Minor Changes

- [#1125](https://github.com/thisnick/agent-wechat/pull/1125) [`4173659`](https://github.com/thisnick/agent-wechat/commit/4173659756b3cbffc23738b5ce59f85c28f861b9) Thanks [@thisnick](https://github.com/thisnick)! - Star and block contacts the way the official client does. `PATCH /v1/accounts/{account}/contacts/{id}` takes `starred` or `blocked` (with `expectedVersion`), and `wx contacts set` takes `--starred true|false` and `--blocked true|false`. An ordinary contact's change is one full-contact write built from WeChat's current copy, and the new flag is saved once WeChat accepts (the official client saves it before WeChat replies); a WeCom contact's is a CGI 806 request that finishes when contact sync brings it. Groups can't be starred or blocked. Contacts now report `starred` and `blocked`, and `GET /v1/accounts/{account}/contacts?blocked=true|false` filters on it; blocked contacts stay in the list. A change already in place succeeds without sending anything. `wechat-protocol` adds `ContactMark` and `contact_mark_request`, and `wechat-profile` adds `apply_contact_flag_patch`.

- [#1140](https://github.com/thisnick/agent-wechat/pull/1140) [`ec8ab90`](https://github.com/thisnick/agent-wechat/commit/ec8ab90793fbfdf812c918b860c60d36686aee38) Thanks [@thisnick](https://github.com/thisnick)! - Post to Moments and delete your own posts, as the official Linux client does. `POST /v1/accounts/{account}/moments` publishes text (`{"content": {"kind": "text", "text"}}`), up to nine photos (`{"kind": "images", "text", "sources"}`, JPEG, PNG or BMP uploads) or one video of more than 1 and at most 30 seconds (`{"kind": "video", "text", "source"}`, MP4, MOV or 3GP), with `visibility` everyone, only me, visible to or hidden from chosen people and contact labels, and up to ten `mentions`. Photos are decoded upright, flattened onto white, scaled to fit 1440×1080 and written as JPEG; a video is transcoded to HEVC within 1280×720 at up to 30 frames per second with a JPEG cover. The post runs as a `moment_post` job and takes an optional idempotency key: the same key and body return the same job, another body under the key is a conflict, each request without a key starts a new job, and a post or upload whose outcome is unknown stops at `needs_review` and is never sent again. Once WeChat accepts it, the uploaded media is copied into the profile's Moments cache, the feed's first page is read again and the post's publish record is kept, in the official `sns.db` format. `DELETE /v1/accounts/{account}/moments/{id}` deletes your own post and takes no key. As in the official client, it removes the post's feed row and then reads your album's first page again, so lists stop showing it. A post read by ID that is known to be deleted comes back with `deleted: true` and its media aren't served. The daemon knows from its record of your deletion, kept 30 days; after that, from WeChat's answer when an unlisted post of yours is read. The CLI adds `wx moments post` (`--text`, `--image`, `--video`, visibility and `--mention` flags) and `wx moments delete`, and the TypeScript SDK `postMoment` and `deleteMoment`.

  `wechat-protocol` adds the post XML builder (`post_timeline_object`), the post request and reply (CGI 209, without the device report), the post client ID, post deletion as `ObjectOp::Delete` (CGI 218 operation 1, sent with `object_op_request` and `NativeClient::moments_object_op`), the Moments upload routes (`decode_sns_cdn_routes`, `NativeClient::moments_cdn_routes`: a matching `getcdndns` routing rule first, then the app and Moments groups) and `upload_sns`, which sends a photo as one binary stream frame and a video as the `/sns/apply`, `/sns/uploadblock` and `/sns/fin` steps, only ever over TLS (SNI `sni.wxapp.tc.qq.com`, port 443, the server certificate verified as for HTTPS) on the account's stream transport; unlike the official client, nothing falls back to plain TCP, so a route without TLS refuses the upload before sending. `StreamTransport` gains `connect_tls`, which the native transport implements with rustls and which by default fails with the new `TransportError::TlsUnsupported`; an upload the host or route can't send that way fails before anything is sent (`SnsCarrierUnsupported`, job code `moment_upload_unsupported`), and reports a CDN reply's non-200 HTTP status as `CdnHttpStatus` (same message as before). `wechat-profile` adds `stage_publish_data`, `apply_moment_published`, `apply_moment_deleted` and `ProfileReader::moment_listed`. The account sidecar gets migration 18 (`moment_posts`).

  Breaking change in `wechat-protocol`: `wechat_protocol::moments::ObjectOp` is now `#[non_exhaustive]` and gains `Delete` (deleting your own post, sent with `moments_object_op`); exhaustive matches on it need a wildcard arm.

  Moments photo and video downloads now always use HTTPS with the certificate verified: `media_url` returns an HTTPS address for a video too. A server whose certificate isn't valid for its host name fails the download with `moments_media_certificate_mismatch` (HTTP 502), and the daemon log names the host and the certificate's names. As in the official client, a video or a video post's thumbnail on one of its 36 approved video hosts is downloaded through the Moments CDN when `getcdndns` has a download route: command 10005 stream frames in 256 KiB ranges to the route's addresses, never to the address's own host, only over TLS (SNI `wxapp.tc.qq.com`, certificate verified). A route without TLS, which the official client would use over plain TCP, falls back to HTTPS from the address's host; a CDN redirect to an `http://` address is refused and the download goes on through the CDN; QUIC is not used. `WX_MOMENTS_MEDIA_TRACE=1` logs every Moments media download's host, kind, carrier (`transport=cdn10005|https`, `route_tls`) and result. `wechat-protocol` adds `CertificateNameMismatch`, which the native HTTP transport attaches to such a failure, and `download_sns_video_cdn`, `sns_download_carrier`, `SnsDownloadCarrier`, `SnsDownloadTarget`, `SnsCdnDownloadNotes`, `SnsRouteStale` and `SNS_APPROVED_VIDEO_HOSTS`.

- [#1132](https://github.com/thisnick/agent-wechat/pull/1132) [`4e27399`](https://github.com/thisnick/agent-wechat/commit/4e2739906067969b8174a16f1d4c30aebd043579) Thanks [@thisnick](https://github.com/thisnick)! - Fold chats into "Minimized Groups" the way the official client does. `PUT /v1/accounts/{account}/threads/{id}/fold` takes `{"folded": true|false}` with no idempotency key, and `wx chats fold` and `wx chats unfold` call it. Only a muted chat can be folded (`fold_requires_mute`), and folding a pinned chat also unpins it. A direct chat's fold is one full-contact write built from WeChat's current copy; a group's is oplog opcode 74, followed by a full-contact write when the group was pinned; a WeCom (`@openim`) chat's is CGI 806 type 17, followed by an unpin only after WeChat accepts the fold, and finishes when contact sync brings it. WeCom groups (`@im.chatroom`) are refused. The new setting is saved once WeChat accepts it (the official client saves it before WeChat replies). Chats now report `folded`, `GET /v1/accounts/{account}/threads?folded=true|false` filters on it (`wx chats list --folded`), and chat lists leave out the official client's folded-chats holder row. The SDK adds `setThreadFolded` and `threads({ folded })`. Unmuting a folded direct chat now also unfolds it in the same write, as the official client does (a folded group already unfolded on unmute). `wechat-protocol` adds the `GroupMutation::Fold` variant (code that matches every variant of this enum needs an arm for it) and `contact_folding_requests`, and `contact_notification_request` clears the fold bit when unmuting a folded chat; `wechat-profile` adds `ProfileReader::thread_folded`, `apply_contact_fold_patch` and `ContactFoldWrite`.

## 3.5.0

### Minor Changes

- [#1089](https://github.com/thisnick/agent-wechat/pull/1089) [`d0a2bdf`](https://github.com/thisnick/agent-wechat/commit/d0a2bdf83961807e09422bdb1f01df923fb81fbb) Thanks [@teest114514](https://github.com/teest114514)! - Read Official Account articles as Markdown. `GET /v1/accounts/{account}/messages/{id}/article` (scope `read`), `wx messages article MESSAGE_ID` and the SDK's `messageArticle` return the article a saved message links to: its title, author, account name, publish time and the body as Markdown. The daemon asks WeChat to open the page for the account, fetches it over HTTPS without running scripts, and stores nothing; only `mp.weixin.qq.com` links are read, and redirects that leave that host are refused. The address WeChat authorizes is a credential for the account's web session, so it stays inside the daemon and is never returned. New error codes: `article_link_required` (409), `article_unavailable` (502) and `article_upstream_rejected` (502).

  `wechat-protocol` gains the `webview_a8key` module (the five `geta8key` requests, their route selection and the Linux web view's User-Agent) and `NativeClient::resolve_web_a8key`.

- [#1121](https://github.com/thisnick/agent-wechat/pull/1121) [`fd9e1bb`](https://github.com/thisnick/agent-wechat/commit/fd9e1bbb101cbbed264a078c2ae8c4018bb9d337) Thanks [@thisnick](https://github.com/thisnick)! - Contact edits, contact removal and deleting a friend request's local history no longer take an idempotency key, because repeating any of them leaves the same result. `PATCH` and `DELETE /v1/accounts/{account}/contacts/{id}` and `DELETE /v1/accounts/{account}/contact-requests/{id}` ignore an `Idempotency-Key` header, and each request is its own attempt. `wx contacts set`, `wx contacts remove` and `wx contacts requests delete` drop `--idempotency-key`, and `wx contacts set` no longer saves an intent file under `receipts/`. The TypeScript SDK's `updateContact`, `removeContact` and `deleteContactRequest` drop their `key` argument. The OpenClaw contact tools' `remove` and request `delete` actions no longer take `idempotencyKey`. If a reply is lost, send the change again: a removal of someone already removed, a delete of history already gone, and a privacy change already in place now succeed without sending anything. Sending and accepting friend requests still take a key. Intent files that earlier versions of `wx contacts set` left under `receipts/` (`contact-update-*.json` and `.lock`) are no longer read and can be deleted.

- [#1106](https://github.com/thisnick/agent-wechat/pull/1106) [`fdd8e10`](https://github.com/thisnick/agent-wechat/commit/fdd8e10563b5d8c5d98df2ad05c80612ee13a257) Thanks [@thisnick](https://github.com/thisnick)! - Moments notices, likes and comments. The daemon now runs the Moments sync (`mmsnssync`) when WeChat asks for it, as the official Linux client does: on a push or heartbeat whose selector has bit `0x100`, or a NewSync reply whose continue flag has it, once per trigger. Its key is the account's one sync key, shared with message sync; the reply's key is merged into the stored key and staged with the reply before anything is applied, so a message sync running at the same time never loses a key, and the profile's saved sync position waits until the reply is in the profile. A friend's newest post sets the feed's red-dot row, likes, comments, replies and mentions on your posts and comments become notices in the profile's `SnsMessage_tmp3`, deleted posts leave the feed and deleted comments' notices are marked deleted, all in the official `sns.db` format. A like or comment WeChat refuses is recorded in `SnsErrorMessage`, as the official client records it.

  New routes: `GET /v1/accounts/{account}/moment-notices` lists the notices newest first (`unread=true`, `before`, `limit`); `PUT` and `DELETE …/moments/{id}/like` like and unlike a post, and `DELETE …/moments/{id}/comments/{comment}` deletes your own comment, each returning the post and taking no idempotency key; `POST …/moments/{id}/comments` (`{"text", "replyTo"}`) comments or replies and returns a `moment_comment` operation; its idempotency key is optional, and without one a repeated request may post the comment twice. A comment is sent once: when the outcome is unknown the operation stops at `needs_review` and is never resent. Comment jobs are removed 7 days after they were made, whatever their state (a comment still queued or sending then is ended first); after that the operation reads as expired and reusing its key posts a new comment. Deleting a comment without a 32-bit ID, which the request can't name, is refused with `moment_comment_not_deletable`. Replying to the comment of someone who is not a friend is refused. The CLI adds `wx moments notices`, `like`, `unlike`, `comment` and `uncomment`, and the TypeScript SDK `momentNotices`, `likeMoment`, `unlikeMoment`, `commentMoment` and `deleteMomentComment`.

  `wechat-protocol` adds the Moments sync request and reply, the `SnsActionGroup` notice decoder, the like and comment request (CGI 213) and the unlike and comment-deletion request (CGI 218), with `NativeClient` methods; `Notification` and `SyncBatch` say whether they ask for message work or a Moments sync. `push::notification` can now return a command-24 notice whose selector has only the Moments bit (`0x100`), which asks for no message work: callers should check `Notification::requests_message_sync()` before running a message sync. `wechat-profile` adds `apply_moments_sync`, `stage_moment_notice`, `stage_moment_edit`, `stage_moment_error`, `apply_moment_error` and `ProfileReader::moment_notices` and `moment_content`. The account sidecar gets migration 17 (`moment_comments`).

- [#1115](https://github.com/thisnick/agent-wechat/pull/1115) [`4d8045f`](https://github.com/thisnick/agent-wechat/commit/4d8045fb2f02146ae95eeeb7e5875a29d1a1d8ec) Thanks [@thisnick](https://github.com/thisnick)! - Edit and remove WeCom (`@openim`) contacts the way the official client does. `PATCH /v1/accounts/{account}/contacts/{id}` sets or clears a WeCom contact's remark, `DELETE` removes the contact and keeps the chat history, and `PUT .../threads/{id}/pin` and `PUT .../threads/{id}/notifications` pin and mute a WeCom chat. Each sends one CGI 806 request, writes nothing locally, and finishes when contact sync brings the change; an edit replaced by a later edit of the same setting before sync finishes as `superseded`. The thread routes answer a WeCom chat with a contact operation carrying the same `action` and `targetId`, which `wx chats` and the TypeScript SDK accept. When sync pins or unpins a WeCom chat, its chat-list time moves to now, as in the official client, and WeCom chats now report `pinned` and `muted` in `GET /threads` and send `thread.updated` when either changes. WeCom contacts now return a `privacyVersion` for remark edits next to `privacyUnavailable`. WeCom contacts take no labels: setting them fails with `wecom_labels_unsupported` (400).

  `wechat-protocol` adds `openim::oplog_request` and `OpenImOplog` for the CGI 806 changes, and `wechat-profile` adds `apply_openim_pin_transition`.

- [#1070](https://github.com/thisnick/agent-wechat/pull/1070) [`4b37735`](https://github.com/thisnick/agent-wechat/commit/4b37735ed3275b493670dbca44edb1cd4af6de9c) Thanks [@teest114514](https://github.com/teest114514)! - The daemon syncs WeCom (`@openim`) contacts into the official profile and can add them. `POST /v1/accounts/{account}/search/contacts` takes an optional `groupId` (`wx contacts search ID --group GROUP`) to find a WeCom user who is a member of an `@chatroom` group; without it, an `@openim` query uses the ticket saved for that person and fails with `wecom_context_required` when none is saved, and `groupId` with any other query fails with `wecom_contact_required`. A WeCom result has `source: "wecom"`. A received WeCom contact card now has a `recipientRef` on single-message reads, like a personal card. `POST /contact-requests` with a WeCom reference sends WeChat's WeCom add request, which either adds the person or sends the greeting as a verification request; the operation's `result.wecomOutcome` is `added` or `request_sent`. WeCom requests offer only the `hideTheirPosts` privacy option; `chatsOnly` or `hideMyPosts` fails with `wecom_privacy_unsupported`. Incoming WeCom requests can be accepted with `POST /contact-requests/{id}/accept`; this hasn't been tested against WeChat yet. Contacts gain a `gender` field (`male`, `female` or null; filled for WeCom contacts), and a WeCom contact's `classification.openIm` gains `customInfo` (the custom lines their company shows on their profile) and `channelsUsername`. In the TypeScript SDK, `searchContacts` accepts `{ query, groupId }` in place of the query string.

## 3.4.0

### Minor Changes

- [#1085](https://github.com/thisnick/agent-wechat/pull/1085) [`2b1476c`](https://github.com/thisnick/agent-wechat/commit/2b1476ca4480150c5c35b4a5f8b396a7c1cea983) Thanks [@thisnick](https://github.com/thisnick)! - The TypeScript SDK now has a method for every daemon route, and a test keeps it that way: it calls each SDK method against a recording `fetch` and fails when a route in `interfaces/http/routes.txt` has no method, or a method sends a request no route answers. New methods: `contactLabels`, `refreshContactLabels`, `createContactLabel`, `renameContactLabel` and `deleteContactLabel`; `moments`, `moment` and `momentMediaContent`; `lookupGroup` (a live member list), `groupQrCode` (the image and its `X-QR-Code-Url` text), `setGroupRemark` and `setGroupSavedToContacts` (no idempotency key, like the other settings changes) and `publishGroupAnnouncement` (which needs one); `messageImage` (a saved image at a chosen quality); and, for administration, `health`, `tokens`, `issueToken`, `revokeToken`, `shutdownDaemon`, `storageUsage`, `profileSchema` and `recoverProjection`. The generated contracts now include `StorageUsage` and its row types, `TokenRequest`, and the Moments query types `MomentsQuery`, `MomentQuery` and `MomentMediaQuery`, which these methods take. The HTTP listings now name the SDK types of the storage, Moments and token routes. `POST /v1/accounts/{account}/disconnect` has no method of its own, because `disconnect()` already calls the equivalent `POST …/auth/disconnect`.

## 3.3.0

### Minor Changes

- [#943](https://github.com/thisnick/agent-wechat/pull/943) [`2f80e18`](https://github.com/thisnick/agent-wechat/commit/2f80e18e696f1c9524199a718d86c7236976214a) Thanks [@thisnick](https://github.com/thisnick)! - Download the images, videos and files inside a forwarded chat history (#828). Each item that carries one has its own media routes: `GET /v1/accounts/{account}/messages/{id}/items/{itemId}/media` lists its copies and `POST …/items/{itemId}/media-transfers` downloads one, using the item IDs from the message's `chatHistory`. Media assets of an item carry `itemId`. The CDN file types follow the official client: an image's original asks for file type 1 and, when the CDN answers -5103017, once more for 2, kept as the standard copy; a thumbnail asks for its `thumbfiletype` when that is 1–3 (else 1), then 3; a video 4; a file 5 up to 25 MiB and 7 above. The copies are kept in the daemon's media files only (`officialWriteback: unsupported`) and are not downloaded automatically.

  `GET /v1/accounts/{account}/messages/{id}/media` on a forwarded chat history now answers 409 `chat_history_item_required` instead of `unsupported_application_media`. `wx messages media` takes `--item <ID>`; without it, a chat history's message lists the items to choose from. The SDK adds `chatHistoryItemMedia` and `transferChatHistoryItemMedia`.

- [#943](https://github.com/thisnick/agent-wechat/pull/943) [`5e9989d`](https://github.com/thisnick/agent-wechat/commit/5e9989d6079bda7ddc9ae07a4bdfae5a1599b8ff) Thanks [@thisnick](https://github.com/thisnick)! - Show the messages inside a forwarded chat history as items (#828). A Combine and Forward message (`49/19`, or an expanded `49/40` stub) now carries `chatHistory`: its title, a `truncated` flag, and one item per forwarded message with an `id`, `kind`, `dataType`, sender name and ID, send time, title, text, file extension, advertised size, video length, link URL, and the items of a nested history. An item's ID is its position at each level joined by underscores, as the official client numbers them (`3_0` is the first message of the history nested as item `3`) and stays the same for the message. `wx messages get` prints the items as a tree with their IDs.

  The message's `body` text now labels items that have no text: `[Image]`, `[Video]`, `[File] report.pdf`, `[Sticker]` and so on instead of `[media]`, and a file shows its name after `[File]`.

- [#996](https://github.com/thisnick/agent-wechat/pull/996) [`576aa67`](https://github.com/thisnick/agent-wechat/commit/576aa67250c5cf83b3cb7c46eafd6d607350aba5) Thanks [@thisnick](https://github.com/thisnick)! - Read Group Notes (接龙, `49/53`) and Channels contact cards (`49/50`) (#399). A Group Note's `body` is its whole text as the sender wrote it, and its `summary` is `{kind: "group_note", noteId, title, format, extra, authorId, entries}` with up to 200 entries, each with its sender, text and time; a note whose data can't be read keeps its `body` and has no `summary`. A Channels card's `summary` is a `contact_card` with `cardKind: "channels"`, its nickname, account name, verification line and verified mark, and `GET /messages/{id}/card-avatar` serves its avatar. `wx messages show` lists a note's entries, and OpenClaw passes both to the model as text. The simulator's `receive_media` control takes `group_note`, `group_note_joined` and `channels_card`.

- [#997](https://github.com/thisnick/agent-wechat/pull/997) [`5b998a2`](https://github.com/thisnick/agent-wechat/commit/5b998a20b587814445cb14eb04e0dbf1bd53a478) Thanks [@thisnick](https://github.com/thisnick)! - Send Group Notes (接龙) (#399). `POST /v1/accounts/{a}/sends` takes `kind: "group_note"` with `threadId`, `text` and either `title` (plus optional `format` and `extra`) to start a note, or `joinMessageId` to add your entry to one. A join builds on the newest copy of that note in the chat and keeps every earlier entry as written. The daemon builds the note as the official client does and sends it as one app message; the sender gets no echo, so its own copy is stored from the reply. An uncertain outcome stops at `needs_review` and is never retried. Text containing `]]>` is refused. `wx messages send` gains `--group-note-title`, `--group-note-format`, `--group-note-extra` and `--group-note-join`, used with `--text`, and the shared client gains `sendGroupNote`. Account capabilities report `groupNoteSend`.

- [#1009](https://github.com/thisnick/agent-wechat/pull/1009) [`170646c`](https://github.com/thisnick/agent-wechat/commit/170646c72e055155d585e0d56f10b8a95934a416) Thanks [@thisnick](https://github.com/thisnick)! - Rename `wx jobs` to `wx media-jobs` and `wx operations` to `wx account-operations`, so each name says which IDs it takes. The daemon now serves the same routes at `/v1/accounts/{account}/media-jobs/{id}` (with `cancel`, `retry` and `retry-completed-upload`) and `/v1/accounts/{account}/account-operations/{id}` (with `qr`). The old command names and the old `/jobs` and `/operations` paths keep working, with no planned removal. The CLI and the TypeScript SDK, and so the desktop app, the client UI and OpenClaw, now call the new paths; with a daemon from before the rename they fall back to the old paths. Giving a job ID (`job_…`) to `wx account-operations`, or another ID to `wx media-jobs`, now fails with a pointer to the right command. `wx account-operations retry` and `wx auth attempts retry` are removed, because an operation is never retried: run the original command again with the same idempotency key. `wx messages voice` help now lists `retry`, which it already accepted.

- [#921](https://github.com/thisnick/agent-wechat/pull/921) [`a0095b4`](https://github.com/thisnick/agent-wechat/commit/a0095b45b84fbc5ffc1efbc921690a1876cb81b5) Thanks [@thisnick](https://github.com/thisnick)! - Add multi-select message download across the native daemon, HTTP API, `wx` CLI, shared SDK, Tauri desktop app, and client UI.

  - Daemon & HTTP API: add ephemeral `/v1/accounts/{account}/downloads/preview`, `/downloads`, `/downloads/{id}`, and `/downloads/{id}/content` routes (with `capabilities.messageDownload: true`) that keep zero state in `control.sqlite`, default to `original` quality with automatic fallback to the best available copy, stream single-item selections as raw files, and stream multi-item selections as ZIP archives (`messages.txt`, `manifest.json`, and numbered media files) in constant memory.
  - CLI: add `wx messages download` (`--dry-run`, `--standard`, `--cached-only`, `--format zip|dir`, `--output`, `--detach`, `--wait`) and `wx messages downloads <get|save|cancel>`.
  - Desktop & Client UI: generalize multi-select to allow selecting downloadable messages including voice notes and WeCom cards, add a Download button and Preview/Progress dialog (showing estimated or unknown sizes, original-file toggle ON by default, and automatic fallback notices), and stream ready downloads directly from the desktop hub to disk without buffering bytes in WebView memory.

- [#994](https://github.com/thisnick/agent-wechat/pull/994) [`c1ff5f0`](https://github.com/thisnick/agent-wechat/commit/c1ff5f0272e36335ebc16d405b81e5e86d9cc5db) Thanks [@thisnick](https://github.com/thisnick)! - A received file now replaces its upload notice in place, as the official client does, instead of showing as a second message. While the sender uploads, the notice reads `[File uploading] name` with `summary.size`, the chat list shows `[File] name`, and asking for its attachment returns `file_upload_pending` (409). When the file arrives, the same message ID becomes the file, the chat keeps its place and unread count, and the daemon emits `message.updated` with `change: "file_upload_completed"`. A notice whose file arrived first, or in the same sync, or that is delivered again after its file, is dropped; when the file was already saved or was recalled first, the notice is deleted and announced with `change: "file_upload_removed"`; a file that names a message that isn't a notice is skipped with its raw bytes kept; a recall aimed at the replaced notice within 300 seconds reaches the file. Only new messages are reconciled: notices already saved stay as they are.

  The client shows a file still uploading as a file card marked "Uploading…" with no actions, which turns into the normal file card. `wx messages list` prints the notice's size. OpenClaw never starts a turn for the notice and takes in the completed file as one incoming file.

  `wechat-profile` gains `apply_file_upload_completion` with `FileUploadCompletion`, which overwrites an upload-notice row with its file, and `apply_file_upload_notice_removal`.

### Patch Changes

- [#993](https://github.com/thisnick/agent-wechat/pull/993) [`7f88ff5`](https://github.com/thisnick/agent-wechat/commit/7f88ff5c57f5f42c98431774140e2bbc83c6e5c2) Thanks [@thisnick](https://github.com/thisnick)! - OpenClaw now gives the model a shared sticker (app message subtype 8) as an image, as it does for an ordinary sticker, instead of "[Unsupported WeChat app message subtype 8]"; `wechat_history` lists it as a sticker. The other upload-notice form (131), Relative Card records (2002) and the other transfer form (2011) never start a turn and are left out of group context, like upload notices, transfers and red packets already. `wx messages list` prints `[File]`, `[Sticker]`, `[Chat History]`, `[Mini Program]` or `[Channels]` for an app message with no text, instead of `[Shared content]`.

## 3.3.0-beta.1

### Minor Changes

- [#996](https://github.com/thisnick/agent-wechat/pull/996) [`576aa67`](https://github.com/thisnick/agent-wechat/commit/576aa67250c5cf83b3cb7c46eafd6d607350aba5) Thanks [@thisnick](https://github.com/thisnick)! - Read Group Notes (接龙, `49/53`) and Channels contact cards (`49/50`) (#399). A Group Note's `body` is its whole text as the sender wrote it, and its `summary` is `{kind: "group_note", noteId, title, format, extra, authorId, entries}` with up to 200 entries, each with its sender, text and time; a note whose data can't be read keeps its `body` and has no `summary`. A Channels card's `summary` is a `contact_card` with `cardKind: "channels"`, its nickname, account name, verification line and verified mark, and `GET /messages/{id}/card-avatar` serves its avatar. `wx messages show` lists a note's entries, and OpenClaw passes both to the model as text. The simulator's `receive_media` control takes `group_note`, `group_note_joined` and `channels_card`.

- [#997](https://github.com/thisnick/agent-wechat/pull/997) [`5b998a2`](https://github.com/thisnick/agent-wechat/commit/5b998a20b587814445cb14eb04e0dbf1bd53a478) Thanks [@thisnick](https://github.com/thisnick)! - Send Group Notes (接龙) (#399). `POST /v1/accounts/{a}/sends` takes `kind: "group_note"` with `threadId`, `text` and either `title` (plus optional `format` and `extra`) to start a note, or `joinMessageId` to add your entry to one. A join builds on the newest copy of that note in the chat and keeps every earlier entry as written. The daemon builds the note as the official client does and sends it as one app message; the sender gets no echo, so its own copy is stored from the reply. An uncertain outcome stops at `needs_review` and is never retried. Text containing `]]>` is refused. `wx messages send` gains `--group-note-title`, `--group-note-format`, `--group-note-extra` and `--group-note-join`, used with `--text`, and the shared client gains `sendGroupNote`. Account capabilities report `groupNoteSend`.

- [#1009](https://github.com/thisnick/agent-wechat/pull/1009) [`170646c`](https://github.com/thisnick/agent-wechat/commit/170646c72e055155d585e0d56f10b8a95934a416) Thanks [@thisnick](https://github.com/thisnick)! - Rename `wx jobs` to `wx media-jobs` and `wx operations` to `wx account-operations`, so each name says which IDs it takes. The daemon now serves the same routes at `/v1/accounts/{account}/media-jobs/{id}` (with `cancel`, `retry` and `retry-completed-upload`) and `/v1/accounts/{account}/account-operations/{id}` (with `qr`). The old command names and the old `/jobs` and `/operations` paths keep working, with no planned removal. The CLI and the TypeScript SDK, and so the desktop app, the client UI and OpenClaw, now call the new paths; with a daemon from before the rename they fall back to the old paths. Giving a job ID (`job_…`) to `wx account-operations`, or another ID to `wx media-jobs`, now fails with a pointer to the right command. `wx account-operations retry` and `wx auth attempts retry` are removed, because an operation is never retried: run the original command again with the same idempotency key. `wx messages voice` help now lists `retry`, which it already accepted.

- [#994](https://github.com/thisnick/agent-wechat/pull/994) [`c1ff5f0`](https://github.com/thisnick/agent-wechat/commit/c1ff5f0272e36335ebc16d405b81e5e86d9cc5db) Thanks [@thisnick](https://github.com/thisnick)! - A received file now replaces its upload notice in place, as the official client does, instead of showing as a second message. While the sender uploads, the notice reads `[File uploading] name` with `summary.size`, the chat list shows `[File] name`, and asking for its attachment returns `file_upload_pending` (409). When the file arrives, the same message ID becomes the file, the chat keeps its place and unread count, and the daemon emits `message.updated` with `change: "file_upload_completed"`. A notice whose file arrived first, or in the same sync, or that is delivered again after its file, is dropped; when the file was already saved or was recalled first, the notice is deleted and announced with `change: "file_upload_removed"`; a file that names a message that isn't a notice is skipped with its raw bytes kept; a recall aimed at the replaced notice within 300 seconds reaches the file. Only new messages are reconciled: notices already saved stay as they are.

  The client shows a file still uploading as a file card marked "Uploading…" with no actions, which turns into the normal file card. `wx messages list` prints the notice's size. OpenClaw never starts a turn for the notice and takes in the completed file as one incoming file.

  `wechat-profile` gains `apply_file_upload_completion` with `FileUploadCompletion`, which overwrites an upload-notice row with its file, and `apply_file_upload_notice_removal`.

### Patch Changes

- [#993](https://github.com/thisnick/agent-wechat/pull/993) [`7f88ff5`](https://github.com/thisnick/agent-wechat/commit/7f88ff5c57f5f42c98431774140e2bbc83c6e5c2) Thanks [@thisnick](https://github.com/thisnick)! - OpenClaw now gives the model a shared sticker (app message subtype 8) as an image, as it does for an ordinary sticker, instead of "[Unsupported WeChat app message subtype 8]"; `wechat_history` lists it as a sticker. The other upload-notice form (131), Relative Card records (2002) and the other transfer form (2011) never start a turn and are left out of group context, like upload notices, transfers and red packets already. `wx messages list` prints `[File]`, `[Sticker]`, `[Chat History]`, `[Mini Program]` or `[Channels]` for an app message with no text, instead of `[Shared content]`.

## 3.3.0-beta.0

### Minor Changes

- [#943](https://github.com/thisnick/agent-wechat/pull/943) [`2f80e18`](https://github.com/thisnick/agent-wechat/commit/2f80e18e696f1c9524199a718d86c7236976214a) Thanks [@thisnick](https://github.com/thisnick)! - Download the images, videos and files inside a forwarded chat history (#828). Each item that carries one has its own media routes: `GET /v1/accounts/{account}/messages/{id}/items/{itemId}/media` lists its copies and `POST …/items/{itemId}/media-transfers` downloads one, using the item IDs from the message's `chatHistory`. Media assets of an item carry `itemId`. The CDN file types follow the official client: an image's original asks for file type 1 and, when the CDN answers -5103017, once more for 2, kept as the standard copy; a thumbnail asks for its `thumbfiletype` when that is 1–3 (else 1), then 3; a video 4; a file 5 up to 25 MiB and 7 above. The copies are kept in the daemon's media files only (`officialWriteback: unsupported`) and are not downloaded automatically.

  `GET /v1/accounts/{account}/messages/{id}/media` on a forwarded chat history now answers 409 `chat_history_item_required` instead of `unsupported_application_media`. `wx messages media` takes `--item <ID>`; without it, a chat history's message lists the items to choose from. The SDK adds `chatHistoryItemMedia` and `transferChatHistoryItemMedia`.

- [#943](https://github.com/thisnick/agent-wechat/pull/943) [`5e9989d`](https://github.com/thisnick/agent-wechat/commit/5e9989d6079bda7ddc9ae07a4bdfae5a1599b8ff) Thanks [@thisnick](https://github.com/thisnick)! - Show the messages inside a forwarded chat history as items (#828). A Combine and Forward message (`49/19`, or an expanded `49/40` stub) now carries `chatHistory`: its title, a `truncated` flag, and one item per forwarded message with an `id`, `kind`, `dataType`, sender name and ID, send time, title, text, file extension, advertised size, video length, link URL, and the items of a nested history. An item's ID is its position at each level joined by underscores, as the official client numbers them (`3_0` is the first message of the history nested as item `3`) and stays the same for the message. `wx messages get` prints the items as a tree with their IDs.

  The message's `body` text now labels items that have no text: `[Image]`, `[Video]`, `[File] report.pdf`, `[Sticker]` and so on instead of `[media]`, and a file shows its name after `[File]`.

- [#921](https://github.com/thisnick/agent-wechat/pull/921) [`a0095b4`](https://github.com/thisnick/agent-wechat/commit/a0095b45b84fbc5ffc1efbc921690a1876cb81b5) Thanks [@thisnick](https://github.com/thisnick)! - Add multi-select message download across the native daemon, HTTP API, `wx` CLI, shared SDK, Tauri desktop app, and client UI.

  - Daemon & HTTP API: add ephemeral `/v1/accounts/{account}/downloads/preview`, `/downloads`, `/downloads/{id}`, and `/downloads/{id}/content` routes (with `capabilities.messageDownload: true`) that keep zero state in `control.sqlite`, default to `original` quality with automatic fallback to the best available copy, stream single-item selections as raw files, and stream multi-item selections as ZIP archives (`messages.txt`, `manifest.json`, and numbered media files) in constant memory.
  - CLI: add `wx messages download` (`--dry-run`, `--standard`, `--cached-only`, `--format zip|dir`, `--output`, `--detach`, `--wait`) and `wx messages downloads <get|save|cancel>`.
  - Desktop & Client UI: generalize multi-select to allow selecting downloadable messages including voice notes and WeCom cards, add a Download button and Preview/Progress dialog (showing estimated or unknown sizes, original-file toggle ON by default, and automatic fallback notices), and stream ready downloads directly from the desktop hub to disk without buffering bytes in WebView memory.

## 3.2.0

### Minor Changes

- [#863](https://github.com/thisnick/agent-wechat/pull/863) [`40c6e43`](https://github.com/thisnick/agent-wechat/commit/40c6e4340ff393b7cc8073f32fdea9a814a17955) Thanks [@thisnick](https://github.com/thisnick)! - Calls: support lip-synced synthetic audio/video and video interruption without toggling the camera off.

  - Negotiate call protocol version 4 alongside version 3 (`supportedProtocolVersions: [3, 4]`) so older clients and daemons stay compatible both ways.
  - Add opt-in `mediaSync: "shared_clock"` (with optional `maxSyncSkewMs`, default 400 ms, cap 1000 ms) on `media.attach` plus `timestampMicros` support on outgoing PCM so the daemon aligns bursted or skewed synthetic audio and video onto the wire together while keeping live calls unpaced with zero added delay.
  - Add `call.clear_video` and `wx calls session clear-video` to drop queued outgoing video immediately without turning the camera off for the other party, restarting cleanly on a keyframe with parameter sets.
  - Fix gradual outgoing audio drift (~1.9 ms/s) on multi-minute calls by pacing `CallService` audio output on a fixed cadence grid and keeping direct-call audio RTP timestamps advancing across underruns.

## 3.1.0

### Minor Changes

- [#791](https://github.com/thisnick/agent-wechat/pull/791) [`2fd87b7`](https://github.com/thisnick/agent-wechat/commit/2fd87b7d4395e7e31446d6fdfa9c7bd03381b226) Thanks [@thisnick](https://github.com/thisnick)! - Add a typed `summary` (`MessageSummary`) field to messages, embedded quotes, and thread previews, with localized read-only UI cards and OpenClaw formatting while keeping plain-text `body` fallbacks.

## 3.0.0

### Major Changes

- [#635](https://github.com/thisnick/agent-wechat/pull/635) [`d74e89f`](https://github.com/thisnick/agent-wechat/commit/d74e89f2f5ed5258eba62aa2288059a911edf0d7) Thanks [@thisnick](https://github.com/thisnick)! - Add native direct and conference video calling and move call WebSockets to protocol version 3.

  - Upgrade the call control and media WebSocket protocol from version 2 to version 3. Media WebSockets now carry binary `WXCM` v3 frames (36-byte big-endian header) for both PCM audio and video (`h265`, `h264`, `jpeg`) instead of base64 JSON audio frames, and support single-use `?ticket=` authentication from `POST /v1/accounts/{account}/calls/tickets` alongside `Authorization: Bearer`. Older v2 clients are rejected with `unsupported_protocol_version`; upgrade the daemon, `wx` CLI, `@agent-wechat/shared` SDK, and OpenClaw plugin together.
  - Add direct (`voip-2p`) and conference (`voip-mt`) video calling to the native Rust daemon (`wechat-protocol`, `wechat-calls`, `wechat-core`, `wechat-api`), including standard H.265/H.264 pass-through and FFmpeg transcoding fallback, mid-call camera toggling, automatic conference video subscription, RSM video packetization/reassembly with GF(2^8) Reed-Solomon FEC recovery, and orientation metadata propagation.
  - Breaking Rust crate change in `wechat-protocol`: add `CallOperation::Subscribe` to the exhaustive `CallOperation` enum.
  - Extend `wx calls` (`dial`, `answer`, `monitor`, `conference start/join`, `devices`, `status`) with `--video`, `--camera`, `--camera-off`, and `--muted`, live mid-call camera toggling (`v`), inline 24-bit TrueColor half-block terminal video preview, FFmpeg camera capture (`auto`, `off`, `test`, `file:<path>`, or a device path/name), and smoother microphone/speaker playout jitter handling.
  - Update `@agent-wechat/shared` with Calls Protocol v3 (`WXCM` binary audio/video codecs, `NativeWeChatClient.issueCallTicket()`, `NativeCallsClient.setCamera()`, `NativeCallMediaClient.requestKeyframe()`, and video capabilities), and upgrade the OpenClaw plugin's voice calling client to protocol v3 (audio-only).

### Patch Changes

- [#653](https://github.com/thisnick/agent-wechat/pull/653) [`e70b27a`](https://github.com/thisnick/agent-wechat/commit/e70b27ae1286fcdae13a79cce1b54908e8acacf1) Thanks [@thisnick](https://github.com/thisnick)! - Expand oversized merged-forward chat history cards arriving as app message subtype `40` (`49:40`) in place, and show an explicit unavailable fallback when expansion cannot complete.

  - Add CGI `221` (`downloadappattach`) chunked download support to `wechat-protocol` (`AppAttachRequest`, `AppAttachChunk`, `download_app_attach_chunk`, `Service::AppAttachment`) and in-place subtype-`40` expansion updates to `wechat-profile` (`AppMessageExpansion`, `apply_app_message_expansion`).
  - Automatically download and expand incoming `49:40` messages in `wechat-core`, rewriting the official `Msg_*` row to its inner subtype (such as `49:19`) and emitting `message.updated` if a later retry succeeds after an initial failure.
  - Render unexpanded `49:40` forwarded cards with an explicit `[Chat History unavailable]` fallback instead of `body: null` across the daemon API, OpenClaw extension, and browser client UI, and allow quoting expanded `49:19` cards up to the 1 MiB forwarded-XML limit.

## 3.0.0-beta.1

### Patch Changes

- [#653](https://github.com/thisnick/agent-wechat/pull/653) [`e70b27a`](https://github.com/thisnick/agent-wechat/commit/e70b27ae1286fcdae13a79cce1b54908e8acacf1) Thanks [@thisnick](https://github.com/thisnick)! - Expand oversized merged-forward chat history cards arriving as app message subtype `40` (`49:40`) in place, and show an explicit unavailable fallback when expansion cannot complete.

  - Add CGI `221` (`downloadappattach`) chunked download support to `wechat-protocol` (`AppAttachRequest`, `AppAttachChunk`, `download_app_attach_chunk`, `Service::AppAttachment`) and in-place subtype-`40` expansion updates to `wechat-profile` (`AppMessageExpansion`, `apply_app_message_expansion`).
  - Automatically download and expand incoming `49:40` messages in `wechat-core`, rewriting the official `Msg_*` row to its inner subtype (such as `49:19`) and emitting `message.updated` if a later retry succeeds after an initial failure.
  - Render unexpanded `49:40` forwarded cards with an explicit `[Chat History unavailable]` fallback instead of `body: null` across the daemon API, OpenClaw extension, and browser client UI, and allow quoting expanded `49:19` cards up to the 1 MiB forwarded-XML limit.

## 3.0.0-beta.0

### Major Changes

- [#635](https://github.com/thisnick/agent-wechat/pull/635) [`d74e89f`](https://github.com/thisnick/agent-wechat/commit/d74e89f2f5ed5258eba62aa2288059a911edf0d7) Thanks [@thisnick](https://github.com/thisnick)! - Add native direct and conference video calling and move call WebSockets to protocol version 3.

  - Upgrade the call control and media WebSocket protocol from version 2 to version 3. Media WebSockets now carry binary `WXCM` v3 frames (36-byte big-endian header) for both PCM audio and video (`h265`, `h264`, `jpeg`) instead of base64 JSON audio frames, and support single-use `?ticket=` authentication from `POST /v1/accounts/{account}/calls/tickets` alongside `Authorization: Bearer`. Older v2 clients are rejected with `unsupported_protocol_version`; upgrade the daemon, `wx` CLI, `@agent-wechat/shared` SDK, and OpenClaw plugin together.
  - Add direct (`voip-2p`) and conference (`voip-mt`) video calling to the native Rust daemon (`wechat-protocol`, `wechat-calls`, `wechat-core`, `wechat-api`), including standard H.265/H.264 pass-through and FFmpeg transcoding fallback, mid-call camera toggling, automatic conference video subscription, RSM video packetization/reassembly with GF(2^8) Reed-Solomon FEC recovery, and orientation metadata propagation.
  - Breaking Rust crate change in `wechat-protocol`: add `CallOperation::Subscribe` to the exhaustive `CallOperation` enum.
  - Extend `wx calls` (`dial`, `answer`, `monitor`, `conference start/join`, `devices`, `status`) with `--video`, `--camera`, `--camera-off`, and `--muted`, live mid-call camera toggling (`v`), inline 24-bit TrueColor half-block terminal video preview, FFmpeg camera capture (`auto`, `off`, `test`, `file:<path>`, or a device path/name), and smoother microphone/speaker playout jitter handling.
  - Update `@agent-wechat/shared` with Calls Protocol v3 (`WXCM` binary audio/video codecs, `NativeWeChatClient.issueCallTicket()`, `NativeCallsClient.setCamera()`, `NativeCallMediaClient.requestKeyframe()`, and video capabilities), and upgrade the OpenClaw plugin's voice calling client to protocol v3 (audio-only).

## 2.2.0

### Minor Changes

- [#598](https://github.com/thisnick/agent-wechat/pull/598) [`eabe990`](https://github.com/thisnick/agent-wechat/commit/eabe990b84a677d7c2faab7aa6aac30a710b8ec9) Thanks [@thisnick](https://github.com/thisnick)! - Read relationship privacy with contact details and lists using account read access. Open contact cards using those settings, refresh details and privacy together, and preserve unsaved changes when a newer saved version arrives. Privacy edits still require account administrator access.

## 2.1.0

### Minor Changes

- [#562](https://github.com/thisnick/agent-wechat/pull/562) [`cc1f5f1`](https://github.com/thisnick/agent-wechat/commit/cc1f5f1b51e04547cb4e2652ee9189fd3432c998) Thanks [@thisnick](https://github.com/thisnick)! - Add relationship privacy reads and versioned contact updates, optional initial privacy for friend requests, and a shared contact detail card with privacy and contact removal. Add CLI contact updates that preserve omitted fields and retain the original merged input for recovery.

- [#562](https://github.com/thisnick/agent-wechat/pull/562) [`8208b47`](https://github.com/thisnick/agent-wechat/commit/8208b474e2794561f74dafd9d58088c120adedb0) Thanks [@thisnick](https://github.com/thisnick)! - Add account-bound contact discovery and friend request history, sending, acceptance, local history deletion and contact removal through the Rust libraries, HTTP API and CLI. Add optional private-owner OpenClaw contact tools and unified contact, group and message search in the client UI.

### Patch Changes

- [#562](https://github.com/thisnick/agent-wechat/pull/562) [`6de620e`](https://github.com/thisnick/agent-wechat/commit/6de620ee73cc3fad4d2e974f8cb448e4facbe509) Thanks [@thisnick](https://github.com/thisnick)! - Show contact, group and message search results as each source responds, default Contacts search to its contact scope, and simplify the shared contact card with icon details actions, collapsed history and a single contextual footer.

  Report stored contact membership evidence in the existing relation field. Keep unknown people out of the saved-contact list and offer a separate lookup and friend-request review from their contact cards.

  Contact lists now default to confirmed saved friends across the API and CLI. Use the API relation filter or `wx contacts list --all` for other cached people. Exact reads and server discovery are unchanged.

  Local contact search defaults to saved friends. When a query is entered, show other cached people in a separate Other people section. Show server discovery separately under Add someone on WeChat, label friends Contact and confirmed non-contacts Not friends yet, and omit a relationship label when membership is unknown.

  Separate Friends and Other people search tabs, route Contacts + to Other people, page each section independently, and show original dates and times on message matches.

  Limit message-search snippets to two lines while keeping the conversation name, original timestamp and View action visible.

## 2.0.0

### Major Changes

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`e4efdf3`](https://github.com/thisnick/agent-wechat/commit/e4efdf3e00757571c7d7f07718e71679688c25d2) Thanks [@thisnick](https://github.com/thisnick)! - Move call WebSockets to protocol version 2. Clients announce supported versions
  before issuing commands or attaching media; omitted versions mean version 1 and
  are rejected. Audio now uses JSON messages containing a track ID, generation and
  base64 PCM, and media setup returns a receive-track array. Upgrade daemon, CLI
  and OpenClaw plugin together. Raw binary call media is no longer accepted.

  Conference participant snapshots report microphone state when supplied by the
  server, keeping mute state separate from room membership.

  Fix intermittent secure-channel setup failures caused by truncating a
  zero-prefixed shared secret. Authentication and call polling use the corrected
  calculation without the previous handshake-retry workaround.

## 2.0.0-beta.0

### Major Changes

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`e4efdf3`](https://github.com/thisnick/agent-wechat/commit/e4efdf3e00757571c7d7f07718e71679688c25d2) Thanks [@thisnick](https://github.com/thisnick)! - Move call WebSockets to protocol version 2. Clients announce supported versions
  before issuing commands or attaching media; omitted versions mean version 1 and
  are rejected. Audio now uses JSON messages containing a track ID, generation and
  base64 PCM, and media setup returns a receive-track array. Upgrade daemon, CLI
  and OpenClaw plugin together. Raw binary call media is no longer accepted.

  Conference participant snapshots report microphone state when supplied by the
  server, keeping mute state separate from room membership.

  Fix intermittent secure-channel setup failures caused by truncating a
  zero-prefixed shared secret. Authentication and call polling use the corrected
  calculation without the previous handshake-retry workaround.

## 1.1.1

### Patch Changes

- [#345](https://github.com/thisnick/agent-wechat/pull/345) [`956459a`](https://github.com/thisnick/agent-wechat/commit/956459a75980a6099b1472bdceb1cdd72a4c1f47) Thanks [@thisnick](https://github.com/thisnick)! - Allow group mentions in quoted text replies, retaining the original mention names and quote reference across recovery. Add quotes for ordinary/shared stickers, music/video cards, shared contacts, static locations and forwarded-message summaries while keeping unsupported or recalled targets blocked.

## 1.1.1-beta.0

### Patch Changes

- [#345](https://github.com/thisnick/agent-wechat/pull/345) [`956459a`](https://github.com/thisnick/agent-wechat/commit/956459a75980a6099b1472bdceb1cdd72a4c1f47) Thanks [@thisnick](https://github.com/thisnick)! - Allow group mentions in quoted text replies, retaining the original mention names and quote reference across recovery. Add quotes for ordinary/shared stickers, music/video cards, shared contacts, static locations and forwarded-message summaries while keeping unsupported or recalled targets blocked.

## 1.1.0

### Minor Changes

- [#301](https://github.com/thisnick/agent-wechat/pull/301) [`bafeb28`](https://github.com/thisnick/agent-wechat/commit/bafeb28e06ff91dce78fa030a3a08cbed6a83a3c) Thanks [@thisnick](https://github.com/thisnick)! - Add profile-derived peer classification to contact, thread, group and member reads, including official/business account kinds and cached multilingual OpenIM labels. Keep conversation kind and relationship separate, with unknown values preserved. Incoming ordinary business metadata updates both the official business row and contact extra data in one transaction. Existing schema, frontend and routing policies are unchanged; separate OpenIM synchronization remains unsupported.

### Patch Changes

- [#316](https://github.com/thisnick/agent-wechat/pull/316) [`8e007d7`](https://github.com/thisnick/agent-wechat/commit/8e007d70f04db207f9be34c913bceb759ca633fc) Thanks [@thisnick](https://github.com/thisnick)! - Add inline group mentions to the message composer, with member search, removable mentions and saved recipient identities. Keep attachment and mention actions in the bottom toolbar. Extend the native API to preserve inline positions using shared member names, and expose group mentions and quoted text replies through OpenClaw's existing message tool, including queued-send recovery.

## 1.0.0

### Major Changes

- [#215](https://github.com/thisnick/agent-wechat/pull/215) [`1e33596`](https://github.com/thisnick/agent-wechat/commit/1e335969911474870764926cf30f8c105c91107c) Thanks [@thisnick](https://github.com/thisnick)! - Replace the official-client container backend with the standalone native WeChat daemon and Rust `wx` CLI. This is a breaking release: remove `wx-legacy`, the UI server/image and Wechaty integrations; use native v1 HTTP/SSE and managed or external OpenClaw hosting. Existing container API configurations must be migrated explicitly.

  Take over a stopped, supported official Linux profile in place with `auth login --official[=/path]`, preserving account/device/database identity and saved-login material. Continue supported encrypted database, local read-state and media writes with durable sync, idempotent text/media jobs, independently encoded voice and explicit uncertainty handling. Add offline inspection, metadata catalogs and generated API contracts. Fresh-profile creation and copy import/export remain experimental extras.

  Distribute verified Linux x64 and ARM64 GNU executables (glibc 2.36+), an npm launcher and a native-only multi-architecture container. Add CI package/runtime tests, exact-source publication gates, codec notices and optional service/Compose examples. Deployment and publication remain separate operator actions. The shared TypeScript SDK remains private and is bundled into the OpenClaw package.

  Use OpenClaw environment/SecretRef credentials instead of `native.tokenFile`; owned daemon startup passes the token through a private stdin pipe without writing it or inheriting Gateway secrets. Clarify daemon-host profile paths and the unverified status of macOS/Windows profile compatibility in the published migration guide.

  Include the versioned Changesets package changelog entries in GitHub release notes, preserving Markdown and operator notes during release retries. Fail release preparation when exact-version changelogs are missing or entirely empty.

  Prepare the native rewrite for `1.0.0-beta.0` through Changesets prerelease mode and a CI-generated version PR. Keep beta npm/GitHub channels separate from stable, retain exact-version image/artifact identities and reject mismatched prerelease publication.

### Minor Changes

- [#279](https://github.com/thisnick/agent-wechat/pull/279) [`e31e6c4`](https://github.com/thisnick/agent-wechat/commit/e31e6c47a1c49bd1884403bc7acc1854c07bb43f) Thanks [@thisnick](https://github.com/thisnick)! - Add the AgentWechat desktop app for macOS, Windows and Ubuntu x64/ARM64, with a bundled local hub and CLI, system-keyring credentials, optional HTTPS network access and native file saving. Integrate signed Windows installers and notarized macOS packages into the prerelease release flow. Keep the standalone CLI independent, with protected credential files and a confirmed profile-removal command that retains local files.

  Add a browser chat client with account and group management, quoted replies, confirmed recalls, shared-link cards, searchable history, message previews and group avatars. Support photo/video viewing, zoom and swipe navigation, voice playback, original downloads, visible-avatar refresh, version-checked unread clearing and event-stream updates. Remember recent chats, drafts and verified media on the device without resending uncertain operations.

  Download received thumbnails and voice notes on the hub, and apply a per-account 50 MB default limit to automatic image, video, file and sticker downloads. Expose the policy through Settings, the API and CLI. Batch thread summaries from existing profile data without upstream requests or a separate stored preview model. Improve native profile initialization, group-operation locking and Windows credential/profile handling, with isolated simulator coverage for client workflows.

- [#257](https://github.com/thisnick/agent-wechat/pull/257) [`2d0b57c`](https://github.com/thisnick/agent-wechat/commit/2d0b57c3f2f5141aa85515a29384e50668c8928d) Thanks [@thisnick](https://github.com/thisnick)! - Add admin-scoped native group creation, rename, membership, own display name, announcement clearing, leave and group notification operations with stable idempotency keys and retained uncertain outcomes. Split member list and exact lookup, refresh server group details, and expose matching API/SDK methods.

  Add the owner-only `wechat_group_info` OpenClaw tool. Recognized incoming group metadata updates are saved before events; unknown sync controls remain pending. Automatic propagation of every edit made on another device is not established.

- [#261](https://github.com/thisnick/agent-wechat/pull/261) [`e12e189`](https://github.com/thisnick/agent-wechat/commit/e12e1899910641730927fb8f5d603d2f3f2c61f5) Thanks [@thisnick](https://github.com/thisnick)! - Add native quoted text replies through the send API, TypeScript SDK and `wx messages send` quote flags. Resolve the original from saved history using its local message ID and exact server ID, retain encrypted reference material for idempotent sends, and write accepted replies into supported profiles.

  Resolve saved quote targets for voice, video, files, link cards and quoted replies in addition to text and images. Initial quote sending has static and synthetic coverage; live server acceptance and recipient rendering remain unverified.

- [#298](https://github.com/thisnick/agent-wechat/pull/298) [`acbc39d`](https://github.com/thisnick/agent-wechat/commit/acbc39d8039943de2f61054a249a0a0cbefb685c) Thanks [@thisnick](https://github.com/thisnick)! - Add backend thread pinning for ordinary direct chats and active groups. Chat responses include nullable saved pin state; new lists place pinned chats first. Add admin-only pin/unpin API, SDK and CLI operations using the existing idempotency and recovery journal. Recognized incoming pin changes update the official profile and emit thread.updated. Built-in peers and unknown updates remain unsupported; the frontend is unchanged.

### Patch Changes

- [#294](https://github.com/thisnick/agent-wechat/pull/294) [`312ffc9`](https://github.com/thisnick/agent-wechat/commit/312ffc95c2a40fe32dee92c227decbf6e2b64c19) Thanks [@thisnick](https://github.com/thisnick)! - Speed up chat opening with reusable read-only database connections for daemon-owned profiles, batched attachment metadata and an immediate event-stream heartbeat. Keep offline inspection on source-preserving snapshots.

  Reuse authenticated conversation caches by last message ID with a five-minute history validation limit, retain hidden cached history across sign-out, catch up missed changes before restoring messages, and avoid redundant startup and foreground reloads. Cancel obsolete history requests when switching chats.

  Show contact photos and group member collages in the chat header on narrow screens, using the same avatar cache as the conversation list.

- [#223](https://github.com/thisnick/agent-wechat/pull/223) [`700f2c1`](https://github.com/thisnick/agent-wechat/commit/700f2c132eecd0fe16a80b5fee10efd1d2c3fdb9) Thanks [@thisnick](https://github.com/thisnick)! - Make whole-thread marking the only public read operation. Remove message-selection flags and request fields, keep expected-version checks, and mark a thread after confirmed OpenClaw model handoff unless reads are disabled. Add durable native cross-device read notifications that retain uncertain outcomes without automatic resubmission. Apply recognized incoming unread-clear controls while retaining unsupported session-exit behavior.

- [#228](https://github.com/thisnick/agent-wechat/pull/228) [`b4c9e8a`](https://github.com/thisnick/agent-wechat/commit/b4c9e8a1886abdf773d9cefff45474646fcef9d7) Thanks [@thisnick](https://github.com/thisnick)! - Receive incoming work over an authenticated persistent WeChat connection and sync immediately on native push notifications. Preserve server-directed heartbeats and transport keepalives, reconnect with bounded backoff, and fall back to heartbeat polling when the persistent connection is unavailable. Expose the active incoming transport in account status and retain durable sync, account isolation and logout fences.

  Bound stalled HTTP event streams so OpenClaw can reconnect and replay its durable cursor after a network interruption, including connections that remain open without receiving keepalives.

- [#262](https://github.com/thisnick/agent-wechat/pull/262) [`c1147ed`](https://github.com/thisnick/agent-wechat/commit/c1147edca08fc2cdb126ac591a54b67b75077f37) Thanks [@thisnick](https://github.com/thisnick)! - Match official recall rows and notices, derive API sender and direction from existing message and receipt evidence without new author columns, and remove recalled entries from supported official message search indexes. Keep unknown authors unset and leave unsupported index layouts pending for repair.

- [#282](https://github.com/thisnick/agent-wechat/pull/282) [`3f55bd1`](https://github.com/thisnick/agent-wechat/commit/3f55bd14ff6522467a05c87535635ded52a95e21) Thanks [@thisnick](https://github.com/thisnick)! - Expose saved direct-chat and group notification preferences as nullable `muted` values on thread lists and detail, using batched local reads per page. Receive phone contact changes through the independent contact sync stream, retain unsupported controls, and preserve official cursor publication and restart fences. Profile exports also wait for the contact checkpoint receipt. Ignore unmapped contact notices without selectors so they cannot interrupt message catch-up.

  Add native desktop notifications for new incoming messages in known unmuted chats, including when the window is hidden. Suppress history, outgoing messages, duplicates, stale mute state and the currently focused conversation. Add a settings toggle and click-to-open navigation.

  Support direct-chat mute/unmute through the existing thread notification API and CLI alongside group controls. Add signed desktop update discovery, channel settings, verified downloads, graceful install/restart, and final-artifact update manifests in the release workflow.

## 1.0.0-beta.6

### Minor Changes

- [#298](https://github.com/thisnick/agent-wechat/pull/298) [`acbc39d`](https://github.com/thisnick/agent-wechat/commit/acbc39d8039943de2f61054a249a0a0cbefb685c) Thanks [@thisnick](https://github.com/thisnick)! - Add backend thread pinning for ordinary direct chats and active groups. Chat responses include nullable saved pin state; new lists place pinned chats first. Add admin-only pin/unpin API, SDK and CLI operations using the existing idempotency and recovery journal. Recognized incoming pin changes update the official profile and emit thread.updated. Built-in peers and unknown updates remain unsupported; the frontend is unchanged.

## 1.0.0-beta.5

### Patch Changes

- [#294](https://github.com/thisnick/agent-wechat/pull/294) [`312ffc9`](https://github.com/thisnick/agent-wechat/commit/312ffc95c2a40fe32dee92c227decbf6e2b64c19) Thanks [@thisnick](https://github.com/thisnick)! - Speed up chat opening with reusable read-only database connections for daemon-owned profiles, batched attachment metadata and an immediate event-stream heartbeat. Keep offline inspection on source-preserving snapshots.

  Reuse authenticated conversation caches by last message ID with a five-minute history validation limit, retain hidden cached history across sign-out, catch up missed changes before restoring messages, and avoid redundant startup and foreground reloads. Cancel obsolete history requests when switching chats.

  Show contact photos and group member collages in the chat header on narrow screens, using the same avatar cache as the conversation list.

## 1.0.0-beta.4

### Patch Changes

- [#282](https://github.com/thisnick/agent-wechat/pull/282) [`3f55bd1`](https://github.com/thisnick/agent-wechat/commit/3f55bd14ff6522467a05c87535635ded52a95e21) Thanks [@thisnick](https://github.com/thisnick)! - Expose saved direct-chat and group notification preferences as nullable `muted` values on thread lists and detail, using batched local reads per page. Receive phone contact changes through the independent contact sync stream, retain unsupported controls, and preserve official cursor publication and restart fences. Profile exports also wait for the contact checkpoint receipt. Ignore unmapped contact notices without selectors so they cannot interrupt message catch-up.

  Add native desktop notifications for new incoming messages in known unmuted chats, including when the window is hidden. Suppress history, outgoing messages, duplicates, stale mute state and the currently focused conversation. Add a settings toggle and click-to-open navigation.

  Support direct-chat mute/unmute through the existing thread notification API and CLI alongside group controls. Add signed desktop update discovery, channel settings, verified downloads, graceful install/restart, and final-artifact update manifests in the release workflow.

## 1.0.0-beta.3

### Minor Changes

- [#279](https://github.com/thisnick/agent-wechat/pull/279) [`e31e6c4`](https://github.com/thisnick/agent-wechat/commit/e31e6c47a1c49bd1884403bc7acc1854c07bb43f) Thanks [@thisnick](https://github.com/thisnick)! - Add the AgentWechat desktop app for macOS, Windows and Ubuntu x64/ARM64, with a bundled local hub and CLI, system-keyring credentials, optional HTTPS network access and native file saving. Integrate signed Windows installers and notarized macOS packages into the prerelease release flow. Keep the standalone CLI independent, with protected credential files and a confirmed profile-removal command that retains local files.

  Add a browser chat client with account and group management, quoted replies, confirmed recalls, shared-link cards, searchable history, message previews and group avatars. Support photo/video viewing, zoom and swipe navigation, voice playback, original downloads, visible-avatar refresh, version-checked unread clearing and event-stream updates. Remember recent chats, drafts and verified media on the device without resending uncertain operations.

  Download received thumbnails and voice notes on the hub, and apply a per-account 50 MB default limit to automatic image, video, file and sticker downloads. Expose the policy through Settings, the API and CLI. Batch thread summaries from existing profile data without upstream requests or a separate stored preview model. Improve native profile initialization, group-operation locking and Windows credential/profile handling, with isolated simulator coverage for client workflows.

## 1.0.0-beta.2

### Minor Changes

- [#257](https://github.com/thisnick/agent-wechat/pull/257) [`2d0b57c`](https://github.com/thisnick/agent-wechat/commit/2d0b57c3f2f5141aa85515a29384e50668c8928d) Thanks [@thisnick](https://github.com/thisnick)! - Add admin-scoped native group creation, rename, membership, own display name, announcement clearing, leave and group notification operations with stable idempotency keys and retained uncertain outcomes. Split member list and exact lookup, refresh server group details, and expose matching API/SDK methods.

  Add the owner-only `wechat_group_info` OpenClaw tool. Recognized incoming group metadata updates are saved before events; unknown sync controls remain pending. Automatic propagation of every edit made on another device is not established.

- [#261](https://github.com/thisnick/agent-wechat/pull/261) [`e12e189`](https://github.com/thisnick/agent-wechat/commit/e12e1899910641730927fb8f5d603d2f3f2c61f5) Thanks [@thisnick](https://github.com/thisnick)! - Add native quoted text replies through the send API, TypeScript SDK and `wx messages send` quote flags. Resolve the original from saved history using its local message ID and exact server ID, retain encrypted reference material for idempotent sends, and write accepted replies into supported profiles.

  Resolve saved quote targets for voice, video, files, link cards and quoted replies in addition to text and images. Initial quote sending has static and synthetic coverage; live server acceptance and recipient rendering remain unverified.

### Patch Changes

- [#262](https://github.com/thisnick/agent-wechat/pull/262) [`c1147ed`](https://github.com/thisnick/agent-wechat/commit/c1147edca08fc2cdb126ac591a54b67b75077f37) Thanks [@thisnick](https://github.com/thisnick)! - Match official recall rows and notices, derive API sender and direction from existing message and receipt evidence without new author columns, and remove recalled entries from supported official message search indexes. Keep unknown authors unset and leave unsupported index layouts pending for repair.

## 1.0.0-beta.1

### Patch Changes

- [#223](https://github.com/thisnick/agent-wechat/pull/223) [`700f2c1`](https://github.com/thisnick/agent-wechat/commit/700f2c132eecd0fe16a80b5fee10efd1d2c3fdb9) Thanks [@thisnick](https://github.com/thisnick)! - Make whole-thread marking the only public read operation. Remove message-selection flags and request fields, keep expected-version checks, and mark a thread after confirmed OpenClaw model handoff unless reads are disabled. Add durable native cross-device read notifications that retain uncertain outcomes without automatic resubmission. Apply recognized incoming unread-clear controls while retaining unsupported session-exit behavior.

- [#228](https://github.com/thisnick/agent-wechat/pull/228) [`b4c9e8a`](https://github.com/thisnick/agent-wechat/commit/b4c9e8a1886abdf773d9cefff45474646fcef9d7) Thanks [@thisnick](https://github.com/thisnick)! - Receive incoming work over an authenticated persistent WeChat connection and sync immediately on native push notifications. Preserve server-directed heartbeats and transport keepalives, reconnect with bounded backoff, and fall back to heartbeat polling when the persistent connection is unavailable. Expose the active incoming transport in account status and retain durable sync, account isolation and logout fences.

  Bound stalled HTTP event streams so OpenClaw can reconnect and replay its durable cursor after a network interruption, including connections that remain open without receiving keepalives.

## 1.0.0-beta.0

### Major Changes

- [#215](https://github.com/thisnick/agent-wechat/pull/215) [`1e33596`](https://github.com/thisnick/agent-wechat/commit/1e335969911474870764926cf30f8c105c91107c) Thanks [@thisnick](https://github.com/thisnick)! - Replace the official-client container backend with the standalone native WeChat daemon and Rust `wx` CLI. This is a breaking release: remove `wx-legacy`, the UI server/image and Wechaty integrations; use native v1 HTTP/SSE and managed or external OpenClaw hosting. Existing container API configurations must be migrated explicitly.

  Take over a stopped, supported official Linux profile in place with `auth login --official[=/path]`, preserving account/device/database identity and saved-login material. Continue supported encrypted database, local read-state and media writes with durable sync, idempotent text/media jobs, independently encoded voice and explicit uncertainty handling. Add offline inspection, metadata catalogs and generated API contracts. Fresh-profile creation and copy import/export remain experimental extras.

  Distribute verified Linux x64 and ARM64 GNU executables (glibc 2.36+), an npm launcher and a native-only multi-architecture container. Add CI package/runtime tests, exact-source publication gates, codec notices and optional service/Compose examples. Deployment and publication remain separate operator actions. The shared TypeScript SDK remains private and is bundled into the OpenClaw package.

  Use OpenClaw environment/SecretRef credentials instead of `native.tokenFile`; owned daemon startup passes the token through a private stdin pipe without writing it or inheriting Gateway secrets. Clarify daemon-host profile paths and the unverified status of macOS/Windows profile compatibility in the published migration guide.

  Include the versioned Changesets package changelog entries in GitHub release notes, preserving Markdown and operator notes during release retries. Fail release preparation when exact-version changelogs are missing or entirely empty.

  Prepare the native rewrite for `1.0.0-beta.0` through Changesets prerelease mode and a CI-generated version PR. Keep beta npm/GitHub channels separate from stable, retain exact-version image/artifact identities and reject mismatched prerelease publication.

## 0.3.1

### Patch Changes

- [#195](https://github.com/thisnick/agent-wechat/pull/195) [`a71cf8b`](https://github.com/thisnick/agent-wechat/commit/a71cf8b66f99978b6c53bb43a7398f42692a9284) Thanks [@thisnick](https://github.com/thisnick)! - Accept valid phone images with recoverable metadata warnings and use best-available image retrieval by default in the HTTP API, CLI, and OpenClaw. The reported quality distinguishes original, standard, and thumbnail copies; callers can request strict full resolution with `quality=full` or `wx messages media --full`.

## 0.3.0

### Minor Changes

- [#193](https://github.com/thisnick/agent-wechat/pull/193) [`b288698`](https://github.com/thisnick/agent-wechat/commit/b2886984f0576e84d014a094620416165b91d852) Thanks [@thisnick](https://github.com/thisnick)! - Add queued voice-note sending with 50-second audio splitting, job status and cancellation, CLI support, and OpenClaw voice reply delivery.

## 0.2.0

### Minor Changes

- [#187](https://github.com/thisnick/agent-wechat/pull/187) [`93cdb04`](https://github.com/thisnick/agent-wechat/commit/93cdb0482629b90f48ade6aa7dc111586f8117c8) Thanks [@thisnick](https://github.com/thisnick)! - Return the requested image quality without silently substituting a thumbnail. The CLI requests full resolution by default; use --thumbnail for the cached preview. HTTP clients that omit quality retain the legacy thumbnail-first behavior.

  Validate cached file attachments against their message's size and content hash before returning them, and reject titles containing filesystem paths.
