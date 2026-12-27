# @agent-wechat/cli

## 4.19.0

### Patch Changes

- [#1580](https://github.com/thisnick/agent-wechat/pull/1580) [`6e7fd24`](https://github.com/thisnick/agent-wechat/commit/6e7fd24322fea91ab03299c21a905964f509e1f1) Thanks [@thisnick](https://github.com/thisnick)! - Accept all XML 1.0 characters (including `U+007F` through `U+009F`) in incoming recall notices, friend request greetings, template notices, plain system notices, and transfer notices so sender or group display names containing those characters no longer block sync batches or drop notices (thanks @kurobaryo for the diagnosis in #1572). Already blocked recall batches are picked up automatically on daemon restart or projection recovery.

- [#1570](https://github.com/thisnick/agent-wechat/pull/1570) [`e5f75a1`](https://github.com/thisnick/agent-wechat/commit/e5f75a1cf3a90e5c72452d8898fc6c2fae86640f) Thanks [@thisnick](https://github.com/thisnick)! - Interrupted large-file uploads now continue automatically after a daemon restart or crash using the same reservation, so recipients see one completed file instead of an unfinished notice. Automatic continuation stops after 3 hours, after 3 attempts, or if the prepared file is missing or changed (`needs_review`), while refused reservations stay `failed` without reserving again. Cancelling or signing out marks a queued upload `cancelled` and a running one `needs_review`, and manual retries are unaffected by the 3-hour window.

- [#1584](https://github.com/thisnick/agent-wechat/pull/1584) [`83ed522`](https://github.com/thisnick/agent-wechat/commit/83ed522d7987530a9780d50ea261ddb9cfcc1afd) Thanks [@thisnick](https://github.com/thisnick)! - The daemon now raises its own limit on open files when it starts. On macOS, the desktop app's hub started with a limit of 256, which one signed-in account could use up while the app loaded chats and contacts. The hub then failed requests with `profile_unavailable` or `operation_failed` and stopped answering, including `GET /health`, until the app was restarted.

- [#1586](https://github.com/thisnick/agent-wechat/pull/1586) [`5451146`](https://github.com/thisnick/agent-wechat/commit/54511463db30e93b4afc5294e02e0256c6d64216) Thanks [@thisnick](https://github.com/thisnick)! - Accounts with tens of thousands of saved people respond quickly again. Listing or searching contacts, opening one contact, and loading chats, groups and group messages no longer reread the whole contact list for every request, and contact lists now work beyond 100,000 people (up to 500,000).

  For Rust callers, `wechat-profile` adds `ProfileReader::contact_catalog_entries`, which reads the names that order and search a contact list, and `ProfileReader::contacts_by_usernames`, which reads up to 200 contacts by username.

## 4.18.0

### Minor Changes

- [#1558](https://github.com/thisnick/agent-wechat/pull/1558) [`714a209`](https://github.com/thisnick/agent-wechat/commit/714a209080b98a31c356ae414fdbfe1e90d975b5) Thanks [@thisnick](https://github.com/thisnick)! - Show WeChat ClawBot chats (`*@weclaw`) and send them text, images, videos (normal quality), files up to 25 MB and voice notes (contributed by @zzojin). Texts, images, videos and files can be forwarded to them one by one, and the chats can be read, marked unread, pinned and muted. Desktop notifications cover them too and show the text of the message. Other kinds of message (including quotes, combined forwards, media sets, files over 25 MB and original-quality video) are refused with `clawbot_send_unsupported`, and OpenClaw agents never answer a ClawBot. In every chat, sending a text over 64 KiB now says that it is too long.

  `wechat-protocol` adds the `clawbot` module, the ClawBot methods of `NativeClient` and `AsyncAccountRequest`, `Service::ClawBot`, `push::CLAWBOT_NOTICE`, `push::CLAWBOT_CONTACT_NOTICE`, and the `MediaQuality::Voice` variant, and marks `MediaQuality` as `#[non_exhaustive]`. Code that matches `MediaQuality` exhaustively needs an arm for `MediaQuality::Voice` and a wildcard arm.

## 4.17.0

### Minor Changes

- [#1520](https://github.com/thisnick/agent-wechat/pull/1520) [`536388c`](https://github.com/thisnick/agent-wechat/commit/536388c998bf84eb47e8c182f439a2e8a32047dc) Thanks [@thisnick](https://github.com/thisnick)! - Parse WeChat due message reminder cards as `template_notification` summaries instead of URL-less article cards, and expose their reminded target chat and message through an optional additive `reminder` field on messages delivered on the built-in reminders and service-notifications chats (resolving local `messageId` when a single matching message is saved).

- [#1525](https://github.com/thisnick/agent-wechat/pull/1525) [`1c596f7`](https://github.com/thisnick/agent-wechat/commit/1c596f71268041f152e480804ce95626dc456aee) Thanks [@thisnick](https://github.com/thisnick)! - Read group template notices and group-named system controls, and report WeChat's refusal code on refused text and media sends (thanks @lazyalex616).

  - Group template notices such as a renamed group, an invitation or a QR code join appear in the chat as system messages, matching the official Linux client's supported template types and desktop plain-text fallback, and reading official-written rows that keep their group prefix. System notices (type 10000, both plain and template) never increment unread counts.
  - Group system controls whose envelope names the group itself are handled instead of skipped as unreadable, and stored group pin notices with that prefix are read cleanly.
  - Refused text sends expose WeChat's result code in `serviceCode` alongside `errorCode`, and refused media sends also expose it at `result.serviceCode`.
  - `wechat-profile` allows an empty sender on projected system notices, matching the official client.

- [#1523](https://github.com/thisnick/agent-wechat/pull/1523) [`28c692c`](https://github.com/thisnick/agent-wechat/commit/28c692c0c515b0c28688d57cf1cebad5ae6aafc8) Thanks [@thisnick](https://github.com/thisnick)! - Add strictly local-only text search for saved Favorites and Moments (`GET /v1/accounts/{account}/favorites?search=...`, `GET /v1/accounts/{account}/moments?search=...`, `wx favorites list --search`, `wx moments list --search`), with Chinese/full-width normalization, contact name and pinyin resolution, deterministic row-bounded scanning, coverage metadata (`scanComplete`, `synced`, `pendingDetailsCount`, `savedCount`, `partial`), and additive `wechat-profile` readers (`favorite_items_batch`, `favorite_storage_status`, `stored_timeline_rows`, `stored_moments_coverage`, `contact_aliases`). Track posts deleted through Moments sync whose album rows remain so they are also hidden from ordinary Moments lists, read as deleted by ID, refuse likes/comments/pins, and do not serve cached media or shared articles.

- [#1545](https://github.com/thisnick/agent-wechat/pull/1545) [`7a14b2c`](https://github.com/thisnick/agent-wechat/commit/7a14b2c3ef78cf048df5a09f98f415d08983b50d) Thanks [@thisnick](https://github.com/thisnick)! - Save and expose WeChat message safety checks (`secmsg`) on messages (thanks @lazyalex616).

  - Save WeChat's `<sysmsg type="secmsg">` safety check results on the target message in `packed_info_data` field 8 using the official Linux client's signed `int32`/string proto2 layout, mirror them into `message_resource.db` `MessageResourceInfo.packed_info` field 1 (matching the official client's file/media manager reads), and drop the saved check when a message is recalled.
  - Hold checks that arrive before their message in a bounded in-memory queue (matching the official Linux and Android clients, with no extra sidecar retention or per-message store reads) and apply them when the message row is saved.
  - Expose the saved check on `NativeMessage.security` (`MessageSecurityCheck`), announce visible updates with `message.updated` (`change: "security_checked"`), export `NATIVE_MESSAGE_CHANGE.SECURITY_CHECKED` from `@agent-wechat/shared`, and show active safety check badges and details in `wx messages list` and `wx messages get`.
  - Export `MessageSecurity`, `Message::saved_security`, and `apply_message_security` from `wechat-profile`.

- [#1515](https://github.com/thisnick/agent-wechat/pull/1515) [`752c5a4`](https://github.com/thisnick/agent-wechat/commit/752c5a45577e880bbb3d171cb8091f438720e67c) Thanks [@thisnick](https://github.com/thisnick)! - Expose read-only Mini Program card (`49/33` and `49/36`) link details in an optional `miniProgram` object (`appId`, `appUsername`, `pagePath`, and `hasShareToken`) on single-message reads (`GET /v1/accounts/{account}/messages/{id}` and `wx messages get`) without returning raw share tokens. `summary` stays identical between list and single-message reads, and `miniProgram` is omitted from message and chat lists, search, exports, events, quoted/combined cards, and OpenClaw inbound model text.

- [#1516](https://github.com/thisnick/agent-wechat/pull/1516) [`3ae5f83`](https://github.com/thisnick/agent-wechat/commit/3ae5f834f043be82cfa783463374a8e453f9c482) Thanks [@thisnick](https://github.com/thisnick)! - Add desktop UI support for pinning your own Moments posts to the top of your album (overflow menu action, `Pinned` pill, pinned-first ordering in Feed view, dedicated Pinned section in Grid view, and read-only pinned display on friend albums) and starring Favorites (detail topbar `Star`/`Starred` toggle with honest unknown state, sidebar star indicator, and a **Starred** filter pill backed by a new `GET /v1/accounts/{account}/favorites?starred=true|false` query parameter, `wx favorites list --starred` CLI flag, and `favorites(..., { starred })` SDK option).

- [#1494](https://github.com/thisnick/agent-wechat/pull/1494) [`ecc939c`](https://github.com/thisnick/agent-wechat/commit/ecc939c49251b6e9df8755a31e74c4459165e328) Thanks [@thisnick](https://github.com/thisnick)! - Add Official Account management: exact-ID search (`wx official-accounts search`), following by search match or direct `gh_…` ID (`wx official-accounts follow`), unfollowing (`wx official-accounts unfollow`), starring (`wx official-accounts star` / `unstar`), and fixing `wx chats pin` / `mute` (and `/threads` pin/mute state) for followed Official Accounts, along with Follow, Star, and Unfollow controls in the desktop and web app.

- [#1497](https://github.com/thisnick/agent-wechat/pull/1497) [`1e6e202`](https://github.com/thisnick/agent-wechat/commit/1e6e20202590c3d55e70a60b3df52fece4c68515) Thanks [@thisnick](https://github.com/thisnick)! - Add Official Account custom menu inspection (`wx official-accounts menu <ID>`), idempotent menu clicks (`wx official-accounts menu click <ID> --button-id <N> --key <KEY>`), and read-only subscribe-message notification settings (`wx official-accounts notices <ID>`), along with the matching HTTP routes, TypeScript SDK methods, and Linux-verified `wechat-protocol` codecs. Thanks to `@teest114514` for the initial menu-click and subscribe-message protocol work in #1455.

- [#1493](https://github.com/thisnick/agent-wechat/pull/1493) [`0a5d73e`](https://github.com/thisnick/agent-wechat/commit/0a5d73ecdf79ad8da667f9c87a65f0c4b2e75fa1) Thanks [@thisnick](https://github.com/thisnick)! - Add Official Accounts reading support: list, inspect, refresh and read the combined article feed (`wx official-accounts list|get|refresh|feed`), select secondary articles from multi-article pushes (`wx messages article <ID> --item <N>` and `GET /messages/{id}/article?item=<N>`), parse full multi-article pushes and template notification cards, and browse Official Accounts and their articles in the app's new Official tab.

- [#1490](https://github.com/thisnick/agent-wechat/pull/1490) [`c0f8c70`](https://github.com/thisnick/agent-wechat/commit/c0f8c7097f61dda255105064a946cf1d40686db3) Thanks [@thisnick](https://github.com/thisnick)! - Add support for viewing, setting, clearing, and listing active icons for your own 24-hour WeChat personal status across `wechat-protocol`, the daemon HTTP API (`/v1/accounts/{account}/profile/status` and `/icons`), `wx me status`, the TypeScript SDK, and the Me Hub UI with explicit visibility selection and audience preview (building on `#1457` by `@teest114514`).

- [#1521](https://github.com/thisnick/agent-wechat/pull/1521) [`b137174`](https://github.com/thisnick/agent-wechat/commit/b137174b02817603ea96259c145c62b09c5df3df) Thanks [@thisnick](https://github.com/thisnick)! - Add local text search over saved Official Account articles (`GET /v1/accounts/{account}/official-accounts/feed?search=...` and `wx official-accounts feed --search`), preserving each matched article's original `index` in multi-article pushes and reporting `scanComplete` with deterministic push-count scan pagination. Add Chinese pinyin (full pinyin, initials, and remark pinyin) and full-width text matching plus `search` / `query` parameter aliases on followed Official Account listings (`GET /v1/accounts/{account}/official-accounts` and `wx official-accounts list --search`).

- [#1526](https://github.com/thisnick/agent-wechat/pull/1526) [`c1dbe5f`](https://github.com/thisnick/agent-wechat/commit/c1dbe5fb6402ea15e38d3f18df1f82fbea8dc742) Thanks [@thisnick](https://github.com/thisnick)! - Replace the full-catalog in-memory snapshot load for message search (`GET /v1/accounts/{a}/messages?search=...` and `GET /v1/accounts/{a}/threads/{thread}/messages?search=...`) with a streaming newest-first `sort_seq` k-way scanner in `wechat-profile` (`ProfileReader::message_scanner`) and `wechat-core` bounded deterministically by rows (`MAX_MESSAGE_SEARCH_SCAN_ROWS`) and decoded bytes (`MAX_MESSAGE_SEARCH_SCAN_BYTES`), using sealed keyset cursors and an optional `scanComplete` flag on `NativePage`. Add full-width ASCII/space folding to search matching, add `--search`, `--kind`, and optional `<THREAD>` support to `wx messages list`, and update in-chat history search to continue through empty scan windows with a `Stop` action instead of showing a premature empty state.

- [#1533](https://github.com/thisnick/agent-wechat/pull/1533) [`ddda582`](https://github.com/thisnick/agent-wechat/commit/ddda582c6aa30b28e3150501138909c8eca1152b) Thanks [@thisnick](https://github.com/thisnick)! - Add the opt-in `unsafe-save` scope, local message projection and undo routes (`POST /v1/accounts/{account}/unsafe/projections/messages`, `DELETE /v1/accounts/{account}/unsafe/projections/{id}`), and hidden `wx unsafe project message|undo` CLI commands.

  Projected messages are written to the exclusively owned official profile with body-free sidecar provenance (`origin: "unsafe_local"`, `unread: false`, zero sync cursor changes, zero downloads or network calls, ignored by OpenClaw), exclude call records and VoIP XML, can be undone per row before real sync arrives (undo never recalls on WeChat), and are automatically superseded whenever authoritative real sync delivers the same `(threadId, serverId)`—even on differing body, type, or time. Undo active projections before downgrading to an older release or resetting `agent/control.sqlite`; without the sidecar provenance record, a later real sync message for the same `(threadId, serverId)` can stall sync with an identity/sender conflict (same creation time, different body/type) or be skipped as already present (different creation time).

- [#1529](https://github.com/thisnick/agent-wechat/pull/1529) [`4c09360`](https://github.com/thisnick/agent-wechat/commit/4c093606dd68521b86640f9cc21dd339bc7a9e33) Thanks [@thisnick](https://github.com/thisnick)! - Add the opt-in `unsafe-read` scope, the dedicated one-way SSE stream (`GET /v1/accounts/{account}/unsafe/pushes/stream`), push inbox listing/detail/ack routes, raw saved non-call message reading (`GET /v1/accounts/{account}/unsafe/messages/{id}/raw`), and hidden `wx unsafe pushes` / `wx unsafe message-raw` CLI commands (including the direct no-shell external handler runner `wx unsafe pushes listen`).

  Raw unrecognized pushes stay sealed in the sidecar (`agent/control.sqlite`) and are never written to the official profile; audio and video call signaling is excluded. User handlers only observe pushes `agent-wechat` does not handle and can never replace, delay, or veto built-in processing—when a future release learns to handle a push or card subtype, built-in processing takes over automatically and that push will no longer reach user handlers.

- [#1524](https://github.com/thisnick/agent-wechat/pull/1524) [`b918f78`](https://github.com/thisnick/agent-wechat/commit/b918f784f5a31ac4325c92d056279b2e2f566234) Thanks [@thisnick](https://github.com/thisnick)! - Add the opt-in `allowUnsafeProtocol` server configuration switch, the dedicated `unsafe-rpc` token scope (which refuses the owner token and `admin` directly as an accident guard), the hidden `POST /v1/accounts/{account}/unsafe/rpc` route and `wx unsafe rpc` CLI command for raw authenticated short-link requests with body-free idempotency receipts and zero body logging, simulator support, and an OpenClaw gateway facade block on `/unsafe/*`.

  Rollback note: earlier releases reject unknown keys in `server/config.toml` (`deny_unknown_fields`). If you add `allowUnsafeProtocol` (even `= false`) to `server/config.toml`, remove that line before downgrading to a previous version.

### Patch Changes

- [#1543](https://github.com/thisnick/agent-wechat/pull/1543) [`c843490`](https://github.com/thisnick/agent-wechat/commit/c843490b9d895ee7ce9faf3dc1cc4b1ff9aa7528) Thanks [@thisnick](https://github.com/thisnick)! - Fixed video not arriving when an Android phone calls and you answer. Video trace lines now show the codec the peer actually sent.

- [#1496](https://github.com/thisnick/agent-wechat/pull/1496) [`45b4269`](https://github.com/thisnick/agent-wechat/commit/45b4269fab25bf62feb28ce8f7faaa501a3997e2) Thanks [@muzi-xiaoren](https://github.com/muzi-xiaoren)! - When several images and videos are sent together, an item whose connection drops before WeChat could have accepted the message (before upload or during post-upload readback) is now retried automatically in place up to two times with exponential backoff (2 s, then 8 s), preserving set order without consuming manual retry attempts. Once one item exhausts both automatic retries, later items skip automatic retries until an item succeeds again. Shutdown, disconnect, or network suspension during the wait pauses the batch so it resumes cleanly, and cancelling stops the wait. An item whose outcome is unknown still ends `needs_review` and is never retried automatically.

- [#1544](https://github.com/thisnick/agent-wechat/pull/1544) [`6fd79cc`](https://github.com/thisnick/agent-wechat/commit/6fd79cc4f227c98108034b46c63b0888c9808935) Thanks [@thisnick](https://github.com/thisnick)! - Normalize display rotation when finalizing saved call video recordings (`video-rx-track-*.mp4`) so constant-portrait and mid-call phone-rotation recordings play upright in ordinary media players: constant-orientation H.264/H.265 streams use lossless stream copy with MP4 display rotation, mixed-orientation streams re-encode upright across mid-call rotation and resolution changes with stream-copy fallback, and mid-call recording starts request a fresh keyframe and omit empty video tracks.

- [#1522](https://github.com/thisnick/agent-wechat/pull/1522) [`7a0fb59`](https://github.com/thisnick/agent-wechat/commit/7a0fb595b247c737e7cc4dd26f8663b2fc7f0c49) Thanks [@thisnick](https://github.com/thisnick)! - Mark Official Account menu clicks (`profileProjection: "not_applicable"`) at admission, clear `profileProjection` to `"not_applicable"` when unsubmitted contact mutations are cancelled, recovered, or failed before sending, allow interrupted `phase = "projecting"` menu clicks to recover without profile writes, and let legacy cancelled or non-partial failed contact mutations compact and retire normally instead of blocking rollback or staying pinned in retention.

- [#1508](https://github.com/thisnick/agent-wechat/pull/1508) [`a4c135e`](https://github.com/thisnick/agent-wechat/commit/a4c135e80d4753ba52255ea00a9188bee5aa6d66) Thanks [@thisnick](https://github.com/thisnick)! - Fix direct video call orientation for desktop peers and improve virtual-frame orientation handling:

  - Send upright (`0°`) video with wire orientation code `2` on direct calls when the server's negotiated capability rotation parameter indicates a desktop peer (`1`), while keeping the existing 90° CCW pixels and wire orientation code `1` for mobile peers, unknown/default values, and conferences.
  - Add call protocol v5 (compatible with v3 and v4 clients and daemons) with an optional `rotationDegrees` hint on outgoing video track formats so `wx`, the desktop app, and the browser UI encode directly in the target wire orientation without double-transcoding, while the daemon still rotates frames from older clients when needed.
  - `wechat-protocol`: relax virtual-frame header detection to ignore `x_groups` and clear stale virtual-frame orientation across encoder restarts (including restarts moving the frame index back by 256 or more) only when the restarted media packet header carries an explicit display orientation (`1..=4`).
  - `wechat-calls`: when `WX_CALL_VIDEO_TRACE=1` is enabled, trace incoming virtual-frame orientation packets, mid-call frame orientation transitions, server capability rotation parameters, and incoming RUDP app-command version headers.

- [#1512](https://github.com/thisnick/agent-wechat/pull/1512) [`ce52cfb`](https://github.com/thisnick/agent-wechat/commit/ce52cfb1f336442cbecc5ce0b1ef82cb12715f86) Thanks [@thisnick](https://github.com/thisnick)! - Resolve original image bytes by advertised content MD5 in `wechat-profile` (`ProfileReader::cached_image`) even after the message receives its own `MessageResourceInfo` row (for example from caching its standard or thumbnail copy) and across multiple hardlink rows holding identical verified bytes. Previously, an image message whose original was adopted from an earlier duplicate copy in the official profile was reported `available`, yet reading its content returned `404 media_not_cached` once a standard/thumbnail resource row or a second hardlink row existed. Existing affected rows now read directly from the owned profile file with full MD5 and SHA-256 verification without migration, re-download, or duplicate storage.

- [#1506](https://github.com/thisnick/agent-wechat/pull/1506) [`dbff2c6`](https://github.com/thisnick/agent-wechat/commit/dbff2c6ec73ac0ccafa55f858949fe13f2e759b0) Thanks [@thisnick](https://github.com/thisnick)! - Preserve original image quality automatically when forwarding a photo one by one (`--mode separate`) whose resolved source is a verified original copy, while keeping standard-only forwards at standard quality. Strip metadata chunks from unresized upright 8-bit PNGs before comparing against JPEG so compact palette and optimized PNGs are no longer replaced by larger lossy JPEGs.

- [#1519](https://github.com/thisnick/agent-wechat/pull/1519) [`ef5e492`](https://github.com/thisnick/agent-wechat/commit/ef5e492e35866f7272d9d9efa4e31bc2c2b4dc65) Thanks [@thisnick](https://github.com/thisnick)! - Tighten an existing owned `agent/media` directory with overly broad permissions (such as `0755`) to `0700` on an opened handle instead of failing media uploads with HTTP 500, and tighten existing owned regular media payload files on read when their permissions are too open. Already-private cached files under a symlinked `agent/media` stay readable without modifying anything through the link; writes, permission repair, and cleanup refuse symlinks with HTTP 409 `media_storage_unsafe`, and non-directories and foreign-owned paths are refused for all operations (keeping the strict `dataDir` check unchanged). `wx daemon doctor` and `wx daemon doctor --fix` skip `agent/media` cleanup when the folder is unsafe, continue trimming `control.sqlite`, and warn with recovery instructions. Thanks to @snowzlmbot (#1505).

- [#1542](https://github.com/thisnick/agent-wechat/pull/1542) [`a8d8b43`](https://github.com/thisnick/agent-wechat/commit/a8d8b43f786d08a6f1ee55c94f842baaa0e5b080) Thanks [@thisnick](https://github.com/thisnick)! - Damaged videos are now always repaired before sending instead of sometimes being sent as they are.

- [#1550](https://github.com/thisnick/agent-wechat/pull/1550) [`5db8b15`](https://github.com/thisnick/agent-wechat/commit/5db8b1527f1370683a83acb4d19ccf71556f9417) Thanks [@lazyalex616](https://github.com/lazyalex616)! - Show the text of a system notice that contains a web link, such as "Your account has been restricted from chatting in this group. Tap Learn More." It was shown empty.

- [#1549](https://github.com/thisnick/agent-wechat/pull/1549) [`0f94652`](https://github.com/thisnick/agent-wechat/commit/0f94652931659965d9b444b32f7795f9226c5d5a) Thanks [@thisnick](https://github.com/thisnick)! - Stopping or restarting the daemon while an outgoing photo, video, file, or voice send is queued or still preparing (or verifying an already-uploaded copy before submission), while an attachment or favorite is downloading, or while a sticker job is in a safe non-submitting step now pauses the job so it resumes automatically on restart instead of failing. Sends and sticker actions already in an uncertain upload, reservation, or submission phase still end `needs_review` and are never resent automatically.

- [#1499](https://github.com/thisnick/agent-wechat/pull/1499) [`3128f35`](https://github.com/thisnick/agent-wechat/commit/3128f3501fa35b1ce27b1919f14ff21d8c7b7ee3) Thanks [@lazyalex616](https://github.com/lazyalex616)! - Prepare the playback copy of a sent video by the official Linux client's rules.

  - Its longest edge was limited to 720 pixels, so a 1080 x 1920 video played at 404 x 720 on the receiving phone. The limit is now 1,280 pixels for videos up to two minutes and 960 pixels for longer ones, and a reduced frame's shorter edge is a multiple of 16.
  - A video already within the size, frame rate and bitrate limits is no longer encoded again. Its container and per-stream metadata, chapters, extra tracks and H.264 SEI units are still removed, and an oversized copy falls back to encoding within the 25 MiB cap.
  - Frame rate and bitrate no longer rise above the source's, including for slower unevenly timed videos. A 24 fps, 450 kbit/s video was sent at 30 fps and nearly four times its size.
  - HDR video (HLG and PQ) is converted to standard-range BT.709 using `zscale` when available, with a built-in `lut3d` fallback when FFmpeg lacks `zscale`.
  - Up to 10% damaged frames no longer stop a send, while sources with more than 10% damaged video or audio frames are refused.
  - Preparation no longer decodes the whole source an extra time to count its frames.

## 4.16.0

### Patch Changes

- [#1488](https://github.com/thisnick/agent-wechat/pull/1488) [`f39f7f4`](https://github.com/thisnick/agent-wechat/commit/f39f7f416d83672be7230f82a5b6128d9ede161e) Thanks [@thisnick](https://github.com/thisnick)! - Write new official-account, service, notification and enterprise messages to `message/biz_message_0.db` instead of `message/message_0.db`, matching the official Linux client's message database routing. Existing profiles without `biz_message_0.db` initialize it on demand, and chats with earlier messages in `message_0.db` continue to read, search, page, recall and repair across both databases without duplicates. `wechat-profile` adds `BIZ_MESSAGE_DATABASE`, `is_business_message_peer`, `is_classified_account` and `apply_initialize_biz_messages`.

## 4.15.0

### Minor Changes

- [#1413](https://github.com/thisnick/agent-wechat/pull/1413) [`55d341b`](https://github.com/thisnick/agent-wechat/commit/55d341bdf46ed3909e5337d000f38fcaca4f3503) Thanks [@thisnick](https://github.com/thisnick)! - Recall up to 100 messages of one chat together with `wx messages recall ID... --server-id SERVER_ID...` or `POST /v1/accounts/{account}/messages/recall`. WeChat gets one request for all of them, and the result has one entry per message, because messages of the same batch can end differently. If one of them is too old to recall, nothing is recalled and the error names the messages that are too old. `wechat-protocol` gets `recall_messages` for the same request. Thanks @teest114514 for the original implementation.

- [#1415](https://github.com/thisnick/agent-wechat/pull/1415) [`3caccc1`](https://github.com/thisnick/agent-wechat/commit/3caccc1fb6526cd15063390f6d6f7e1e88be19d5) Thanks [@thisnick](https://github.com/thisnick)! - Set, read and clear a contact's private description and remark image with `wx contacts set --description`, `--remark-image` and `wx contacts remark-image`, the contact's `description` and `remarkImageRevision` fields, the `/contacts/{id}/remark-image` route and the TypeScript SDK. `wechat-protocol` gains the description request, the remark image upload, delete and download, and their replies; `wechat-profile`'s `ContactProfile` gains `remark_image_url`. Thanks to @teest114514 for the original protocol work (#1381).

- [#1433](https://github.com/thisnick/agent-wechat/pull/1433) [`391f4ca`](https://github.com/thisnick/agent-wechat/commit/391f4caa1992ef98836b0f254f9cce3f4cbbad86) Thanks [@thisnick](https://github.com/thisnick)! - Manage a group you own: make a member an administrator or take the role away with `wx groups admins add` and `remove`, and set whether new members need approval with `wx groups join-approval`. The same changes are in the `/groups/{id}/administrators/{username}` and `/groups/{id}/join-approval` routes and the TypeScript SDK's `addGroupAdministrator`, `removeGroupAdministrator` and `setGroupJoinApproval`. Each change is reported as done only after the group, read again from WeChat, shows it. Groups now show `joinApproval`. `wechat-protocol` gains `group_administrator_request`, `group_join_approval_request`, `decode_group_administration`, `group_join_approval`, `decode_group_join_approval` and `Service::GroupAdministration`. Thanks to @teest114514 for the original group management work (#1387).

- [#1403](https://github.com/thisnick/agent-wechat/pull/1403) [`0368a8c`](https://github.com/thisnick/agent-wechat/commit/0368a8ca4e2a81792a9701418001282d2e209b77) Thanks [@thisnick](https://github.com/thisnick)! - List, pin and unpin messages at the top of a group with `wx groups pins list`, `add` and `remove`, the `/groups/{id}/pins` routes and the TypeScript SDK's `groupPins`, `pinGroupMessage` and `unpinGroupMessage`. Most message types can be pinned. A pin's text starts with an emoji for most types, such as 📎 for a file; a member's WeChat app can show its own wording instead. A group holds five pins, and a sixth is refused unless you allow it to replace the earliest one. The group's history now shows a notice when someone pins or unpins a message. `wechat-protocol` gains `GroupPin`, `GroupPinChange`, `group_pin_change_request`, `decode_group_pin_change`, `group_pin_list`, `decode_group_pin_list`, `decode_group_pins` and the `group_pin_change_raw` client call, and `wechat-profile` gains `ProfileReader::group_detail_record`, `group_detail_pin_list` and `merge_group_detail_record`. Thanks to @teest114514 for the original group management work (#1387).

- [#1410](https://github.com/thisnick/agent-wechat/pull/1410) [`4667130`](https://github.com/thisnick/agent-wechat/commit/4667130183f4181818ef511debac2badc8d0c3e0) Thanks [@thisnick](https://github.com/thisnick)! - Mark a chat unread with `wx chats unread`, `PUT /threads/{thread}/unread-mark` or `markUnread()` in the TypeScript SDK. The mark is saved in the WeChat profile and sent to your other devices, and a mark made on another device arrives here. Chats now report `markedUnread` and `badgeCount`, and marking a chat read also removes the mark. Opening a chat on your phone now also marks it read here when the phone's notice doesn't name its last message; before, such a notice was skipped. `wechat-protocol` adds `NativeClient::notify_session_mark` and `parse_remote_thread_unread`; `wechat-profile` adds `apply_thread_unread_mark`. Thanks to @teest114514.

- [#1436](https://github.com/thisnick/agent-wechat/pull/1436) [`1f3abb6`](https://github.com/thisnick/agent-wechat/commit/1f3abb60d8e1b3aadd9bbbbb67049b90f1749d6c) Thanks [@thisnick](https://github.com/thisnick)! - Set WeChat reminders about messages: `wx messages reminders add|list|remove`, or `GET` and `POST /v1/accounts/{account}/message-reminders` and `DELETE` on one of them. WeChat keeps the reminders, so the list has those set on a phone too. `wechat-protocol` gets `create_message_reminder`, `message_reminders` and `remove_message_reminder` for the requests behind it. Thanks @teest114514 for the original implementation.

- [#1441](https://github.com/thisnick/agent-wechat/pull/1441) [`304ce3f`](https://github.com/thisnick/agent-wechat/commit/304ce3fbef5e3426fd59db89640fc426496fcc51) Thanks [@thisnick](https://github.com/thisnick)! - Translate a message with WeChat's own translation: `wx messages translate MESSAGE_ID --to en` or `POST /v1/accounts/{account}/messages/{message}/translation`. It works for a text message, the text of a reply, and a voice note that was turned into text. The translation is saved with the message, as the official app does, and the message then has it as `translation`, with the `provider` that made it. Another language replaces it, and `--clear` or `DELETE` on the same route removes it. `wechat-protocol` gets `translate_texts` and `detect_text_language` for the requests behind it. Thanks @teest114514 for the original implementation.

- [#1404](https://github.com/thisnick/agent-wechat/pull/1404) [`9a14a0e`](https://github.com/thisnick/agent-wechat/commit/9a14a0e11be9dd73b67588fc3e1bf6458b3d3afe) Thanks [@thisnick](https://github.com/thisnick)! - Look up a Mini Program by its AppID with `wx miniprogram info` (name, description, icon, released version, subpackages and allowed addresses), and download its released package with `wx miniprogram fetch`, as a `.wxapkg` file or unpacked into a new directory. The package is checked against WeChat's MD5 and never run. The API adds `GET /v1/accounts/{account}/mini-programs/{app}` and `GET /v1/accounts/{account}/mini-programs/{app}/packages/{version}/whole`, and `wechat-protocol` adds the matching requests. Thanks to @teest114514.

- [#1405](https://github.com/thisnick/agent-wechat/pull/1405) [`ba2df18`](https://github.com/thisnick/agent-wechat/commit/ba2df18e7f274b1942daf18282e6a3e2ffa8d25a) Thanks [@thisnick](https://github.com/thisnick)! - Moments: pin your own posts. `wx moments pin POST_ID` and `wx moments unpin POST_ID`, `PATCH /v1/accounts/{account}/moments/{id}` with `{"pinned": true}` or `{"pinned": false}` (scope `send`) and the SDK's `setMomentPinned` pin a post to the top of your album or take the pin away, and return the post. Repeating a request is harmless, so none takes an idempotency key. Each post gains `pinned`, and `wx moments list --author WXID --pinned` or `GET /v1/accounts/{account}/moments?author=WXID&pinned=true` lists the posts someone pinned. Pins are saved in the profile where the official Linux client saves them.

  In the Rust crates, `wechat-protocol` adds `moments_pin`, `moments_pinned` and `moments_user_page_with_pinned` with their codecs; `wechat-profile` adds `stage_moment_pin`, `apply_moment_pin`, `apply_pinned_moments`, `MomentTimeline::pinned`, `ProfileReader::pinned_moments` and `ProfileReader::stored_moments`.

  Thanks @teest114514 for the first version of the pin request, in #1394.

- [#1414](https://github.com/thisnick/agent-wechat/pull/1414) [`1a9388d`](https://github.com/thisnick/agent-wechat/commit/1a9388dd0a491a6662b984cba1139cf510b8790d) Thanks [@thisnick](https://github.com/thisnick)! - Raise the native call duration limit from 20 minutes to 24 hours across direct, group, and older-style incoming voice calls, align the client UI cap warning to 23:55 and format multi-hour call timers as `HH:MM:SS`, and allow OpenClaw `calls.voice.maxDurationSeconds` up to 86,400 seconds (keeping the 3,600-second default).

- [#1416](https://github.com/thisnick/agent-wechat/pull/1416) [`7251e52`](https://github.com/thisnick/agent-wechat/commit/7251e528494a6db6ab45faa6bc4a84c8834214d4) Thanks [@thisnick](https://github.com/thisnick)! - Send a location pin with `wx messages send CHAT_ID --location LAT,LON --title NAME` or `kind: "location"` on `POST /v1/accounts/{account}/sends`. The pin is saved to your own chat history like other messages. Coordinates are WGS-84, as GPS gives them, and are converted for mainland China, where WeChat uses GCJ-02; add `--coordinate-system gcj02` to send numbers copied from WeChat, Tencent Maps or Amap unchanged.

  Locations you read are now WGS-84 too: for a pin or favorite in mainland China, `latitude` and `longitude` change by up to about 700 meters, and `coordinateSystem` is `wgs84` instead of `unknown`. The place of a Moments post is converted in the same way. WeChat's own numbers are in the new `wechatLatitude` and `wechatLongitude`. Elsewhere the numbers stay the same.

  `wechat-protocol` gets `location::static_location_xml`, which builds the pin's message XML, and `wechat-profile` gets `ProfileReader::moment_place_ids`. Thanks @teest114514 for the original implementation.

- [#1405](https://github.com/thisnick/agent-wechat/pull/1405) [`ba2df18`](https://github.com/thisnick/agent-wechat/commit/ba2df18e7f274b1942daf18282e6a3e2ffa8d25a) Thanks [@thisnick](https://github.com/thisnick)! - Favorites: star a favorite. `wx favorites set FAVORITE_ID --starred true` (or `false`), `PATCH /v1/accounts/{account}/favorites/{id}` with `{"starred": true}` (scope `admin`) and the SDK's `setFavoriteStarred` add or take away a favorite's star. The list and each favorite gain `starred`, which is null while a favorite's details are pending or when its stored copy doesn't say. A star is changed in its own request, not together with tags. In the Rust crates, `wechat-protocol` adds `favorites_star`.

  Thanks @teest114514 for the first version of the star request, in #1394.

- [#1440](https://github.com/thisnick/agent-wechat/pull/1440) [`e055972`](https://github.com/thisnick/agent-wechat/commit/e055972d9202cfedae78e853dd3fbf86eb959703) Thanks [@thisnick](https://github.com/thisnick)! - Turn a voice note into text with WeChat's own transcription: `wx messages transcribe MESSAGE_ID` or `POST /v1/accounts/{account}/messages/{message}/transcript`. The daemon downloads the note if needed, sends its audio to WeChat and saves the text with the message, as the official app does. The message then has it as `transcript`, with the `provider` that made it, and asking again returns the saved text. OpenClaw's own voice transcription is unchanged. `wechat-protocol` gets the requests behind it as `check_voice_trans`, `upload_voice_for_trans` and `get_voice_trans_result`. `wechat-profile` reads and saves these results with `Message::saved_transcript`, `Message::saved_translation` and `apply_message_result`, and a recall now removes them, as in the official app. Thanks @teest114514 for the original implementation.

### Patch Changes

- [#1407](https://github.com/thisnick/agent-wechat/pull/1407) [`cc04440`](https://github.com/thisnick/agent-wechat/commit/cc0444024c363526aab9e98aa2821309b7cdf783) Thanks [@thisnick](https://github.com/thisnick)! - `wx messages article`, `wx favorites article` and `wx moments article`, and the matching HTTP routes, answer `article_blocked` if WeChat sends the read to its blocked-page notice instead of the article. This hasn't been confirmed with a real article yet. The command prints "WeChat blocked this page" and doesn't suggest a retry, and the app says that WeChat didn't open the article. Thanks to @teest114514.

- [#1483](https://github.com/thisnick/agent-wechat/pull/1483) [`e41e040`](https://github.com/thisnick/agent-wechat/commit/e41e0400c1b1a2beb44cfbd76a48e6bb1ad2916d) Thanks [@thisnick](https://github.com/thisnick)! - Send paced silent audio frames during active direct and older-style voice calls when no local audio frames are arriving (for example, when no media client is attached, the microphone is unavailable or disconnected, or local audio output is paused). Previously, sending nothing for about 31 seconds caused an official peer to end the call as interrupted.

- [#1445](https://github.com/thisnick/agent-wechat/pull/1445) [`dab0390`](https://github.com/thisnick/agent-wechat/commit/dab03906c19220546f1eaa2a6611bd7c5a16b840) Thanks [@thisnick](https://github.com/thisnick)! - Write the uncompressed size into compressed message fields in the official profile, as the official client does. Without it, the official Linux client's database library can't read the row, and a chat opened there can be missing that message and everything older.

- [#1435](https://github.com/thisnick/agent-wechat/pull/1435) [`77a965d`](https://github.com/thisnick/agent-wechat/commit/77a965d66c15c9ec194c6087576992f97ce84eca) Thanks [@thisnick](https://github.com/thisnick)! - Keep connecting when the contact sync position can't be saved to the official profile. Before, one failed save at sign-in stopped the contact sync there, so push never became ready. A save that failed halfway is finished later, also when a newer position has arrived since.

- [#1402](https://github.com/thisnick/agent-wechat/pull/1402) [`de0b9d2`](https://github.com/thisnick/agent-wechat/commit/de0b9d28765e6ee5c7630973bd92fe76f053a4dd) Thanks [@thisnick](https://github.com/thisnick)! - Report direct voice and video calls that reach the local call duration limit cleanly (`talk_fail = 0`) when media ran without error, and interrupt an in-flight direct `LiveSync` poll when the duration deadline expires. Calls that never started media or ended due to a media failure or owner disconnect still report `talk_fail = 1`.

- [#1477](https://github.com/thisnick/agent-wechat/pull/1477) [`4b1d90e`](https://github.com/thisnick/agent-wechat/commit/4b1d90ee43e77b1d6dc790850be0820ea454f959) Thanks [@thisnick](https://github.com/thisnick)! - On a Mac, `wx daemon doctor` now shows what `--fix` would trim from each account's store. Before, it reported "Could not preview store trim".

- [#1482](https://github.com/thisnick/agent-wechat/pull/1482) [`992a8c6`](https://github.com/thisnick/agent-wechat/commit/992a8c68485b7dbd46f8debcad4743cf1e28d93a) Thanks [@thisnick](https://github.com/thisnick)! - Video calls are less likely to fail with "ffmpeg has no available H265 encoder" when FFmpeg is slow to start on a busy computer. The checks for its encoders, decoders and options now share 10 seconds, instead of each having to finish within 3.

- [#1465](https://github.com/thisnick/agent-wechat/pull/1465) [`b8802cc`](https://github.com/thisnick/agent-wechat/commit/b8802cc267feac160d885070aa0d2878c389848b) Thanks [@thisnick](https://github.com/thisnick)! - `wx groups refresh` now reads the group's member list too, so it corrects a saved list of administrators that was out of date. It also renews the session once when WeChat says in the group details reply that the session has ended, instead of failing.

- [#1419](https://github.com/thisnick/agent-wechat/pull/1419) [`ceb747f`](https://github.com/thisnick/agent-wechat/commit/ceb747f0692af3129152fff45f45ecde1b797c73) Thanks [@thisnick](https://github.com/thisnick)! - Bind native hub TCP listeners and desktop/CLI port pre-checks with `SO_EXCLUSIVEADDRUSE` on Windows (plus a Windows TCP listener-table check for existing wildcard listeners) via `wechat_platform::bind_tcp_exclusive`, so the hub and pre-checks reject occupied ports instead of co-binding and loopback traffic stays routed to the hub's listener. Classify port-unavailable bind errors consistently across the hub, desktop app, and CLI via `wechat_platform::is_port_unavailable`, and bind an explicit network listener before an ephemeral (`port 0`) local listener in `wechat-hub` so both cannot land on the same port. Linux and macOS keep existing socket, shutdown, and quick-restart behavior unchanged. On Windows, treat Winsock access-denied bind errors (`WSAEACCES`) for occupied or system-reserved ports with the port-unavailable error path, and after in-progress requests finish during Windows hub shutdown, close any remaining idle or pre-shutdown lingering connections abortively after a brief graceful drain so immediate restarts on the same ports succeed even when a peer never closes its side.

- [#1475](https://github.com/thisnick/agent-wechat/pull/1475) [`7ec9a3e`](https://github.com/thisnick/agent-wechat/commit/7ec9a3ef9c0c6c318c107f36b1176a0d882e605b) Thanks [@thisnick](https://github.com/thisnick)! - Fix an ordering bug where incoming direct calls could stop ringing after a few seconds when a `LiveSync` AV update arrived before the caller's member ID was bound by a roster update.

- [#1474](https://github.com/thisnick/agent-wechat/pull/1474) [`161a6b0`](https://github.com/thisnick/agent-wechat/commit/161a6b021fe292246801a05ae5d0203c539c4d4e) Thanks [@thisnick](https://github.com/thisnick)! - Hold acknowledged incoming direct and legacy voice call offers across brief listener reconnect gaps (up to 5 seconds, bounded by the offer's ring limit) instead of dropping the offer immediately when a listener reconnects between pre-answer polls, at poll handoff, or during the initial ringing ACK reply. Gaps longer than 5 seconds now also end the offer locally even during an in-flight pre-answer poll (rather than waiting for the poll to return), freeing the call slot without sending Reject, Exit, or VoipShutDown.

- [#1481](https://github.com/thisnick/agent-wechat/pull/1481) [`76816a2`](https://github.com/thisnick/agent-wechat/commit/76816a24a9c21756030a190ed18dd54ce2030206) Thanks [@thisnick](https://github.com/thisnick)! - If WeChat accepted a sticker but the daemon was interrupted before adding it to the chat, the daemon now adds it by itself at the next sign-in or start, without sending it again. It can do so for 7 days: newer sends with an unknown outcome no longer end that early, and sticker jobs that failed after WeChat accepted them are no longer kept for longer.

- [#1438](https://github.com/thisnick/agent-wechat/pull/1438) [`6f942c3`](https://github.com/thisnick/agent-wechat/commit/6f942c3aba09959cfbaa60a3d61eb69fc9059ba8) Thanks [@thisnick](https://github.com/thisnick)! - `wx auth logout --local` now waits up to 20 seconds for work that was already running before it reports the sign-out. Before, it could answer while the daemon was still saving to the account's local profile. If that work takes longer, you are signed out all the same, and the result says so with `"workStillRunning": true`. A Moments update that was being applied no longer goes on writing to the profile after a sign-out; it is applied after the next sign-in.

- [#1414](https://github.com/thisnick/agent-wechat/pull/1414) [`062970c`](https://github.com/thisnick/agent-wechat/commit/062970cd44a2962178eaf7dcf6d3e64484504715) Thanks [@thisnick](https://github.com/thisnick)! - Add opt-in 16-bit sequence wrapping (`Live96::set_allow_legacy_wrap`, `LegacyRelayCipher::set_allow_sequence_wrap`), modular 16-bit receive windows for legacy `Live96` streams, inner audio RTP sequence/timestamp wrapping, conference RX timestamp unwrapping with bounded per-second signal bins, and read-only call poll/keepalive exemption from the per-call action journal limit so long calls do not fail before the configured duration limit.

- [#1439](https://github.com/thisnick/agent-wechat/pull/1439) [`93b2306`](https://github.com/thisnick/agent-wechat/commit/93b230656f4560b8330455e06bc1153948b85b9c) Thanks [@thisnick](https://github.com/thisnick)! - Voice notes longer than about half a minute are sent at a lower bit rate, so WeChat can turn them into text. Notes of about 50 seconds or more were too large for that.

- [#1424](https://github.com/thisnick/agent-wechat/pull/1424) [`718d8ed`](https://github.com/thisnick/agent-wechat/commit/718d8ed4fea3b376159007b3ffe4bfba10d4b4c6) Thanks [@thisnick](https://github.com/thisnick)! - Prevent background media send projection and writeback repair from overwriting concurrent retry or cancel transitions on a media job. Projection updates now write only projection fields in a single transaction, discard stale writes when the job's lifecycle or timestamp changed, clear stale projection marks on retry, and recheck settled state after acquiring the account lock.

- [#1430](https://github.com/thisnick/agent-wechat/pull/1430) [`ca5f539`](https://github.com/thisnick/agent-wechat/commit/ca5f5395b0f5b061b46690fa2d95923a9443a21a) Thanks [@thisnick](https://github.com/thisnick)! - The place of a Moments post whose saved latitude and longitude are exchanged is now read in the right order, when the saved latitude is beyond 90 degrees and so can't be one. Other exchanged pairs can't be recognized and stay as saved.

- [#1408](https://github.com/thisnick/agent-wechat/pull/1408) [`ca1e556`](https://github.com/thisnick/agent-wechat/commit/ca1e556fcb0f73500a01893707a2c4936ce03175) Thanks [@thisnick](https://github.com/thisnick)! - Moments: if the account signs out while a like, unlike, comment or comment deletion is being sent, its result is no longer written to the profile afterwards. A comment WeChat accepted is still recorded as accepted and is not sent again.

- [#1469](https://github.com/thisnick/agent-wechat/pull/1469) [`eea1333`](https://github.com/thisnick/agent-wechat/commit/eea1333643801cdafc51812ce04c7a9599d0abf9) Thanks [@thisnick](https://github.com/thisnick)! - After `wx auth logout --local`, the daemon no longer writes to the account's local profile. Before, work that was still waiting for WeChat when you signed out, such as a WeCom contact lookup, a transfer status check or a recall, could save its result afterwards. Recalls, group and contact changes, forwards and sticker lists that WeChat already accepted are kept and saved after the next sign-in. For sent media, run `wx media-jobs repair-writeback` after signing in. A transfer status or a Moments change is corrected when it is next read from WeChat.

- [#1449](https://github.com/thisnick/agent-wechat/pull/1449) [`0100930`](https://github.com/thisnick/agent-wechat/commit/01009302ca37569d5153de02af37b3a5dbd8b611) Thanks [@thisnick](https://github.com/thisnick)! - A photo, video, file, voice note or sticker that waits until the account reconnects now has the time its send starts, not the time it was queued. Before, it had the earlier time in the chat.

- [#1443](https://github.com/thisnick/agent-wechat/pull/1443) [`0e0509c`](https://github.com/thisnick/agent-wechat/commit/0e0509c9226178db83fe946e47c8434938f17810) Thanks [@thisnick](https://github.com/thisnick)! - A text, quote, card, Group Note or share that waits until the account reconnects now has the time it is sent, not the time it was queued. Before, it had the earlier time in the chat, and recalling it could be refused right after it was sent.

- [#1421](https://github.com/thisnick/agent-wechat/pull/1421) [`df0b400`](https://github.com/thisnick/agent-wechat/commit/df0b40011f33931e55a1847c6893085ef9154bc9) Thanks [@thisnick](https://github.com/thisnick)! - Resolve quoted message references through the owned profile reader (opened once) and read view for photo, video, voice, and media batch replies so concurrent profile writes no longer fail admission with `503 profile_busy` or copy the full profile.

- [#1412](https://github.com/thisnick/agent-wechat/pull/1412) [`f9127e3`](https://github.com/thisnick/agent-wechat/commit/f9127e315dec16cff741fcc2f2f67d34528e1355) Thanks [@thisnick](https://github.com/thisnick)! - Fix recalls of old messages that did nothing but were reported as done. WeChat answers a recall that comes too late as if it had worked, so the message showed as recalled in your own history while the other person still had it. Such a recall is now refused with `recall_window_expired`, and nothing changes on either side. As in the official app, most messages can be recalled within 2 minutes of sending and files within 3 hours. Call records, transfers, red packets, and messages to official accounts or built-in chats such as File Transfer can't be recalled; those requests fail with `not_eligible`. The time counts from when WeChat accepted the message, also for media and stickers that waited for their upload.

  A forwarded message now has the time it was sent. Before, all messages of one forward got times planned at its start, which could be minutes early after a slow video.

- [#1425](https://github.com/thisnick/agent-wechat/pull/1425) [`7a864da`](https://github.com/thisnick/agent-wechat/commit/7a864da918441a5fb10427167bf1eb7a34a3a265) Thanks [@thisnick](https://github.com/thisnick)! - Update a group's administrator list when its last administrator is removed. The list kept showing them, because WeChat sends no list for a group that has none.

- [#1452](https://github.com/thisnick/agent-wechat/pull/1452) [`f5b32d2`](https://github.com/thisnick/agent-wechat/commit/f5b32d239dc2e62cc251cb76582fe1682830ef4c) Thanks [@thisnick](https://github.com/thisnick)! - Messages that earlier versions saved in a form the official Linux app can't read are repaired once per profile, in the background after the account connects. The official app then shows the older history of those chats again. Message content, IDs, times and order don't change.

- [#1426](https://github.com/thisnick/agent-wechat/pull/1426) [`3d25403`](https://github.com/thisnick/agent-wechat/commit/3d25403db058aff7ff24e9a11c2035a62b33a1c4) Thanks [@thisnick](https://github.com/thisnick)! - Keep `idempotency_key_expired` and other store errors intact on `GET /v1/accounts/{account}/sends/by-idempotency-key` instead of masking them as `not_found`, and allow retrying unreceived single-media, batch, and text sends with their original idempotency key and uploaded sources after Check status confirms `404 not_found`.

- [#1427](https://github.com/thisnick/agent-wechat/pull/1427) [`671087e`](https://github.com/thisnick/agent-wechat/commit/671087ec03333c7cc8190fc8f48955b09718797d) Thanks [@thisnick](https://github.com/thisnick)! - Renew the session when WeChat says it has ended while the daemon reads a group's member list, instead of failing that request. A background group update no longer reads the same saved reply again after the renewal, which signed the account out.

- [#1479](https://github.com/thisnick/agent-wechat/pull/1479) [`651aa5d`](https://github.com/thisnick/agent-wechat/commit/651aa5d1179886c8543407bfa83da4e7901b3ad6) Thanks [@thisnick](https://github.com/thisnick)! - A sticker that WeChat accepts while the account is being signed out now keeps its message ID. After the next sign-in, `wx media-jobs repair-writeback` adds it to the chat without sending it again.

- [#1480](https://github.com/thisnick/agent-wechat/pull/1480) [`279a485`](https://github.com/thisnick/agent-wechat/commit/279a485cfb6e4a947685fca1fbabd2f53bd585ce) Thanks [@thisnick](https://github.com/thisnick)! - Allow direct voice and video calls to connect and stay active when a participant is muted (or has microphone and camera off) at join time or mid-call, including AV replacement snapshots that omit muted members.

- [#1442](https://github.com/thisnick/agent-wechat/pull/1442) [`fb73f1e`](https://github.com/thisnick/agent-wechat/commit/fb73f1e58d6a165f66338678ff80cb121d955b66) Thanks [@thisnick](https://github.com/thisnick)! - Prevent detached `wx` background processes (`wx daemon start`, `wx daemon restart`, and detached `wx calls` sessions) from inheriting the caller's standard I/O pipe handles on Windows, so commands and scripts that capture `wx` stdout/stderr finish once `wx` exits instead of hanging until the background process stops. The background process's own log file output continues working unchanged, and Linux and macOS behavior stays the same.

## 4.14.0

### Minor Changes

- [#1369](https://github.com/thisnick/agent-wechat/pull/1369) [`c169832`](https://github.com/thisnick/agent-wechat/commit/c1698324ca3a3ed57cd3625f20a212748675dc88) Thanks [@thisnick](https://github.com/thisnick)! - Allow configuring the device name (`computerName`) that the daemon reports to WeChat via `server/config.toml` or `AGENT_WECHAT_COMPUTER_NAME` (default `agent-wechat`, 1–100 UTF-8 bytes, no control characters), and use it across all logins and session renewals without subsystem suffixes. Deprecate and ignore `computerName` on `POST /v1/accounts/{account}/auth/login`, stop sending a hardcoded `computerName` from the OpenClaw plugin, and isolate the Desktop app's bundled hub from `AGENT_WECHAT_COMPUTER_NAME`.

- [#1370](https://github.com/thisnick/agent-wechat/pull/1370) [`7f15c64`](https://github.com/thisnick/agent-wechat/commit/7f15c64893d9cb78b7602b3715c37b5aa08139b3) Thanks [@thisnick](https://github.com/thisnick)! - Support incoming legacy VoIP (`<voipinvitemsg>`) voice calls through the existing call WebSocket v4 `call.pending` / `call.offered` / `call.answer` / `call.reject` / `call.hangup` lifecycle, implementing legacy MMTLS signaling (`voipack`, `voipanswer`, `voipsync`, `voipheartbeat`, `voipshutdown`), legacy UDP relay check-in (`business_type = 0`) and packet encryption (`LegacyXor` / `0xd7` and `0x97` / `0x75`), and streaming wideband SILK v3 / Opus compressed-RTP voice audio.

- [#1375](https://github.com/thisnick/agent-wechat/pull/1375) [`7ba95d2`](https://github.com/thisnick/agent-wechat/commit/7ba95d28e977ddfcafcb8e521d67759993c00b22) Thanks [@thisnick](https://github.com/thisnick)! - Add the `moment.published` consumer SSE event so clients listening on `/v1/accounts/{account}/events/stream` know when the account owner publishes a Moments post, while keeping `SnsTopItem_1`, `GET /v1/accounts/{account}/moments/status`, and `moment_feed.updated` strictly friend-only.

  - **Local publish:** When `POST /v1/accounts/{account}/moments` is accepted, the daemon atomically transitions the `moment_post` operation to `done` and emits `moment.published` with `origin: "local"` and `operationId`.
  - **Moments sync:** Self-authored posts observed in Moments sync (`CmdId 45`) emit `moment.published` with `origin: "remote"` (omitting `operationId`), skipping album cover updates (`contentStyle == 7`) and posts with a local deletion receipt. Both paths share the `event:moment-published:{momentId}` once-only receipt so a local publish followed by a sync echo or replay emits at most once.
  - **SDK & docs:** Export `MomentPublishedEvent` and `MomentPublishedOrigin` in `@agent-wechat/shared` (`knownEvent` / `isEventKind` narrow on `"moment.published"`) and clarify friend-only vs self-published Moments event semantics in the English docs.

- [#1368](https://github.com/thisnick/agent-wechat/pull/1368) [`104d75c`](https://github.com/thisnick/agent-wechat/commit/104d75caf19f274d1b9e15c6ed864d35fbe47019) Thanks [@thisnick](https://github.com/thisnick)! - Add end-to-end support for WeChat partial-text quoted replies (`<partialtext>`): verify and expose selected quoted excerpts on receive (`NativeQuoteReference.partial`) across text and photo/video/sticker replies, pass quoted excerpts accurately to OpenClaw agents, send verified partial quotes via API (`QuoteSendReference.partial`) and CLI (`wx messages send --quote-text/--quote-occurrence`, `wx stickers send`), and add a selection-hover Quote pill and partial-quote composer preview in the client UI.

### Patch Changes

- [#1373](https://github.com/thisnick/agent-wechat/pull/1373) [`fa5f60c`](https://github.com/thisnick/agent-wechat/commit/fa5f60ca014f0466f6877e622ed18cf9b55d2a19) Thanks [@thisnick](https://github.com/thisnick)! - Allow CDN routing rules in `getcdndns` tables to omit optional predicate fields (defaulting to wildcard `0`), and allow non-winning rules to omit the target field or carry target `0`, matching WeChat's `svrkit.CDNRuleInfo` schema so large-file uploads/downloads and Moments routing no longer fail during preparation when an unrelated or lower-priority rule lacks a target. Winning rules with a missing or zero target, priority ties, and malformed fields still fail. Thanks to @terry2265899.

- [#1366](https://github.com/thisnick/agent-wechat/pull/1366) [`6766632`](https://github.com/thisnick/agent-wechat/commit/67666328ba6207c4b719c1d4bb0a10569abad622) Thanks [@thisnick](https://github.com/thisnick)! - Fall back to atomic POSIX directory `rename` on Linux when `renameat2(RENAME_EXCHANGE)` is unsupported by the kernel or filesystem (such as btrfs on kernels older than 4.7, including Synology DSM 7), allowing fresh managed profile creation to succeed instead of failing into `profileRecoveryPending`. Thanks to @MingqianLi-Pitt.

## 4.13.0

### Minor Changes

- [#1353](https://github.com/thisnick/agent-wechat/pull/1353) [`12501df`](https://github.com/thisnick/agent-wechat/commit/12501df858c4cf3f9e36c081587f9af4118f168b) Thanks [@thisnick](https://github.com/thisnick)! - Upgrade direct WeChat video calls to HD (1080p/720p) at up to 24 fps, prevent standard-codec peers from getting locked into Vcodec1 fallback, and decode compressed H.265/H.264 receive video locally via FFmpeg in the desktop app instead of capping desktop receive at 640x480 JPEG.

### Patch Changes

- [#1351](https://github.com/thisnick/agent-wechat/pull/1351) [`e5c135c`](https://github.com/thisnick/agent-wechat/commit/e5c135cc4a9d9421ccab66a59f45c9809a789cf1) Thanks [@thisnick](https://github.com/thisnick)! - Key `Live98` ARQ deduplication on `nonce_kind` and cross-check exact `(nonce, digest)` duplicates across `rx` and `rx_arq` (mirroring admitted main-ledger `0x06`/`0x67` packets into `rx_arq`) so mutating unauthenticated header bytes cannot replay an accepted ARQ packet or trigger a false `NonceConflict` on strict receivers.

## 4.12.1

### Patch Changes

- [#1345](https://github.com/thisnick/agent-wechat/pull/1345) [`a9c378b`](https://github.com/thisnick/agent-wechat/commit/a9c378bdfd0006d22a52aea7a23398eeab8da60a) Thanks [@yingjvwairen](https://github.com/yingjvwairen)! - Report completed direct voice and video calls as successful on normal hangup so WeChat can show the duration, and stop active media cleanly on hangup without recording false teardown errors. Keep failed and unanswered calls distinct. Thanks to @yingjvwairen.

- [#1349](https://github.com/thisnick/agent-wechat/pull/1349) [`581517f`](https://github.com/thisnick/agent-wechat/commit/581517f1c16dfb8c9772ad9bd8f22a5e73b4e914) Thanks [@thisnick](https://github.com/thisnick)! - Accept variable-length `Live96`/`Live98` cleartext headers and non-zero extension bytes across Live call packet families, and log bounded header samples for rejected datagrams when `WX_CALL_AUDIO_TRACE=1` is enabled.

- [#1346](https://github.com/thisnick/agent-wechat/pull/1346) [`60e53a7`](https://github.com/thisnick/agent-wechat/commit/60e53a72e6a868f603e0adac128f7e0a515df94a) Thanks [@thisnick](https://github.com/thisnick)! - Enforce negotiated receive video dimension bounds in native calls (downscaling oversized passthrough frames or dropping them when re-encoding is unavailable), negotiate up to 1080p for direct compressed (`h265`/`h264`) receive tracks when the client requests both dimensions, and use orientation-independent edge limits for transcoded receive video.

- [#1350](https://github.com/thisnick/agent-wechat/pull/1350) [`7160386`](https://github.com/thisnick/agent-wechat/commit/71603869d8da6d3dd747ed7c858176fcb5d3c6b3) Thanks [@AllocatorXy](https://github.com/AllocatorXy)! - Populate top-level `MediaJob.serverMessageId` (and `job.updated` event `serverMessageId`) for accepted `sticker_send` jobs so it matches `result.serverMessageId` and regular media `send` jobs (thanks @AllocatorXy).

- [#1344](https://github.com/thisnick/agent-wechat/pull/1344) [`11f8843`](https://github.com/thisnick/agent-wechat/commit/11f8843c4a51078d8b0a3864a4ff43cfee9641d0) Thanks [@yingjvwairen](https://github.com/yingjvwairen)! - Keep direct and group video calls running when a nonblocking UDP send would block. Retry the unsent video datagram on a later media pass and request a fresh keyframe if the frame expires.

## 4.12.0

### Minor Changes

- [#1340](https://github.com/thisnick/agent-wechat/pull/1340) [`dff277f`](https://github.com/thisnick/agent-wechat/commit/dff277f16833ac2075202fabd128dfa01f331ce2) Thanks [@thisnick](https://github.com/thisnick)! - Desktop now requests up to 1080p automatically on direct video calls. The daemon accepts HD requests without a settings change.

- [#1337](https://github.com/thisnick/agent-wechat/pull/1337) [`6be7f63`](https://github.com/thisnick/agent-wechat/commit/6be7f63f438676808d91b724988bf4a65ae18eec) Thanks [@thisnick](https://github.com/thisnick)! - Allow Calls WebSocket clients to request up to 1080p for outgoing direct video and fix outgoing video calls that ended when an iPad answered.

## 4.11.1

## 4.11.0

### Minor Changes

- [#1327](https://github.com/thisnick/agent-wechat/pull/1327) [`d8babe8`](https://github.com/thisnick/agent-wechat/commit/d8babe8ee2fa3054132162e312607df35b5e1a3c) Thanks [@thisnick](https://github.com/thisnick)! - Expose Moments feed update wakeups (`SnsTopItem_1`) across the event stream, HTTP API, SDK, CLI, and client UI.

  - **SSE events:** `moment_feed.updated` fires once per newly observed unread friend post ID (`latestMomentId`, `author`, `authorName`, `createdAt`) when Moments sync (`CmdId 45`) updates `SnsTopItem_1`, deduplicated so server re-delivery of the same top post on later notice syncs does not re-emit. Because WeChat delivers ordinary friend posts on periodic heartbeat/sync and coalesces bursts to the latest post, consumers should fetch page 1 via `GET /moments` on wakeup. `moment_feed.read` fires when the feed indicator is marked read locally or from another device (`MomentsTimelineStatus`, AddMsg type 51 opcode 9).
  - **HTTP API, SDK & CLI:** Added `GET /v1/accounts/{a}/moments/status` (local `sns.db` read returning `feed` indicator and `unreadNoticeCount` without querying WeChat) and `POST /v1/accounts/{a}/moments/read` (`read-state` scope, idempotent, no `Idempotency-Key`), with SDK methods `momentsStatus()` and `markMomentsRead()`, and CLI commands `wx moments status` and `wx moments read [--up-to]`.
  - **Client UI:** Added the Moments left-rail dot (shown when unread friend posts exist with 0 unread notices; numeric notice badge retains precedence), `Feed` tab dot, and a non-disruptive in-feed wakeup pill ("New posts · Latest from … · Refresh") that refreshes page 1 and marks the feed read on click, clearing immediately on remote `moment_feed.read`.
  - **Published Rust crates:** `wechat-protocol` adds `RemoteMomentFeedRead` and `parse_remote_moment_feed_read` (`MomentsTimelineStatus`, opcode 9). `wechat-profile` adds `MomentFeedIndicatorRecord`, `MomentFeedRead`, `ProfileReader::moment_feed_indicator`, `ProfileReader::unread_moment_notice_count`, and `apply_moment_feed_read`.

- [#1328](https://github.com/thisnick/agent-wechat/pull/1328) [`0ce3ba8`](https://github.com/thisnick/agent-wechat/commit/0ce3ba8cd9aa2bd81a704c93ef449172ec0b45bf) Thanks [@thisnick](https://github.com/thisnick)! - Add scoped access key (API token) management in **Settings → Access keys** across the desktop and web UI, backed by registry schema v5 token metadata (`tokenPrefix`, `createdAt`, `lastUsedAt`, `revokedAt`), `wxk_`-prefixed token generation, typed `/v1/tokens` HTTP/SDK contracts, `GET /v1/status` caller `auth` capability metadata, human-readable `wx tokens list` table output, and protected `0600` token file export on desktop.

### Patch Changes

- [#1325](https://github.com/thisnick/agent-wechat/pull/1325) [`133e8d8`](https://github.com/thisnick/agent-wechat/commit/133e8d87c1cee49186945ec9daefbef301a5e74c) Thanks [@thisnick](https://github.com/thisnick)! - Accept `istrans=12` and `istrans=13` transitions for eligible small, non-strict normal type-9 video downloads across both sequential CDN transfers and HTTP range streaming, and accept delayed type-9 selection on range 1 after an unmarked range 0 on forwarded items in sequential downloads (with HTTP range streaming returning `RangeUnsupported` so playback falls back to the full MD5-verified sequential download), while keeping all `substituteftype=9`, `videoformat=1`, `ver=0`, control, and full-plaintext `rawfilemd5` integrity checks intact. Allow explicit video download requests for standalone messages and forwarded chat-history items to renew prior locally or transiently failed download jobs under a fresh job key while preserving earlier failed job records, respecting cancelled, expired, unsupported, permanent local-verdict, and upstream service-rejected jobs, and keeping automatic background downloads non-renewing. Thanks @terry2265899!

## 4.10.1

### Patch Changes

- [#1320](https://github.com/thisnick/agent-wechat/pull/1320) [`ead5cd1`](https://github.com/thisnick/agent-wechat/commit/ead5cd16d7f45f67d7961af51c33c2e77e7b86e8) Thanks [@thisnick](https://github.com/thisnick)! - Fix three personal-profile and settings polish issues:

  - Render personal QR codes locally from WeChat's `Style = 994` URL for both `classic` (monochrome black-on-white) and `colorful` (high-contrast diagonal foreground gradient, adapting to the cached avatar's dominant colors with a WeChat green-to-cyan fallback), instead of requesting legacy server-styled `Style = 0` for Classic and drawing plain B&W for Colorful.
  - Cache the account's Moments cover photo on both the daemon (`own-cover-cache` sealed runtime entry keyed by source URL, invalidated on cover upload/change/clear, with `If-None-Match` -> `304 Not Modified` on `GET /v1/accounts/{account}/profile/cover`) and the client UI (`OwnCoverCache` in memory and `BrowserCache` IndexedDB across views and reloads).
  - Reserve the "Restore to default" button height on `.font-size-head` / `.font-size-meta` so the Chat Font Size settings card no longer changes height when switching between Default and non-default levels.

## 4.10.0

### Minor Changes

- [#1313](https://github.com/thisnick/agent-wechat/pull/1313) [`f59bae7`](https://github.com/thisnick/agent-wechat/commit/f59bae7c2f0066e9488704ee75eb4fb956f39c23) Thanks [@thisnick](https://github.com/thisnick)! - Project incoming NewSync own-profile commands (`1` `ModUserInfo`, `35` `ModUserImg`, and `44` `UserInfoExt`) directly into `contact.db`, `head_image.db`, and `own-profile-ext`, and refresh open profile views and avatars live over SSE when profile, avatar, or Moments cover changes arrive from another device.

- [#1309](https://github.com/thisnick/agent-wechat/pull/1309) [`cecfe4b`](https://github.com/thisnick/agent-wechat/commit/cecfe4b6da18466ddea66cc65394fa7d574af468) Thanks [@thisnick](https://github.com/thisnick)! - Add full personal profile management across `wechat-protocol`, `wechat-media`, `wechat-profile`, `wechat-core`, the HTTP API (`/v1/accounts/{account}/profile*`), the TypeScript SDK, the `wx me` CLI, and the client UI (unified **Me** hub and upgraded **My Moments** self album): view and edit nickname, gender, region, What's Up signature, Tickle suffix, own profile photo, Moments cover, and personal QR code (read and reset).

### Patch Changes

- [#1314](https://github.com/thisnick/agent-wechat/pull/1314) [`a01bc13`](https://github.com/thisnick/agent-wechat/commit/a01bc131316c3d24552659255e7563895ca16bae) Thanks [@muzi-xiaoren](https://github.com/muzi-xiaoren)! - Use sequential 256 KiB avatar upload chunks (with automatic chunk-0 fallback to 60 KiB or 8 KiB on rejection) to reduce round trips on high-latency connections.

- [#1317](https://github.com/thisnick/agent-wechat/pull/1317) [`669acfc`](https://github.com/thisnick/agent-wechat/commit/669acfc67b1189cf935d81ab01f7e376d8f05de0) Thanks [@thisnick](https://github.com/thisnick)! - Switch between the pinned region-1 Hybrid ECDH business certificates (`10014` and `10001`) and retry once when WeChat returns service code `-305` during login QR, poll, saved-device push, manual authentication, or session renewal, and preserve `10001` across login steps.

- [#1315](https://github.com/thisnick/agent-wechat/pull/1315) [`2a5f2ce`](https://github.com/thisnick/agent-wechat/commit/2a5f2ce925de6fb05c31ded9e250dd086e73926f) Thanks [@muzi-xiaoren](https://github.com/muzi-xiaoren)! - Preserve PNG avatars within the 10 MiB upload limit (stripping source metadata and falling back to JPEG if PNG output exceeds 10 MiB) and raise the prepared avatar edge limit to 2560 pixels across `wechat-media` and the desktop crop dialog without enlarging smaller crops. Lower CGI 157 avatar upload chunks to 192 KiB with mid-stream transport fallback to 60 KiB / 8 KiB (excluding server rejections), automatically retry once as a 1440 px JPEG if WeChat rejects a PNG or >1440 px upload with `ret = -2`, project validated server-returned PNG or JPEG avatars (within 2 MiB, with bounded JPEG fallback) into `head_image.db`, preserve explicit binary `Content-Type` headers in `@agent-wechat/shared`, and keep Moments covers on the existing JPEG path. Thanks @muzi-xiaoren!

## 4.9.0

### Minor Changes

- [#1298](https://github.com/thisnick/agent-wechat/pull/1298) [`bdd36f0`](https://github.com/thisnick/agent-wechat/commit/bdd36f09f47f8de24b8be8c6431752fe58b48796) Thanks [@thisnick](https://github.com/thisnick)! - Distinguish factual `article_unavailable` reasons and extract structured visible media from Official Account articles (#1282).

  - HTTP 502 `article_unavailable` responses now include an optional factual `reason` (`authorization_invalid`, `destination_not_allowed`, `timeout`, `response_too_large`, `fetch_failed`, `redirect_not_allowed`, `too_many_redirects`, `http_status`, `body_missing`, or `body_empty`) and, for `http_status`, an integer `upstreamStatus` (`100..=599`). Raw transport errors, authorized URLs, request headers, and page HTML are discarded and never returned. `wx` (human and `--json` output) and `NativeApiError` in `@agent-wechat/shared` surface `reason` and `upstreamStatus`.
  - `MessageArticle` adds an optional `media` list of visible images, videos, audio items, embedded players, and ID-only references declared inside `#js_content` in document order (distinguishing `direct`, `player`, and `reference` without synthesizing playback URLs). Media-only articles now succeed with empty `markdown` and populated `media`, and `wx` and the client UI article reader render them cleanly. Thanks to @yingjvwairen for the proposal.

- [#1293](https://github.com/thisnick/agent-wechat/pull/1293) [`4575bdc`](https://github.com/thisnick/agent-wechat/commit/4575bdcfa8cdc2870b15428df4bbe225138640b8) Thanks [@thisnick](https://github.com/thisnick)! - Send a photo, video, media batch or sticker as a reply to an earlier saved message. `wx messages send` accepts `--quote-message-id` and `--quote-server-id` with `--image` and `--video` (including multi-item batches and `--as-set`, where only the first item carries the reply reference), and `wx stickers send` accepts the same quote flags. The HTTP `POST /v1/accounts/{account}/sends` route and TypeScript SDK accept an optional `quote` on `image`, `video`, `media_batch` and `sticker` sends (requiring both `read` and `send` scope), and refuse `quote` on files, voice notes and other unsupported kinds with `unsupported_quote_send_kind`. `wechat-protocol` adds `MediaQuote`, `MediaSendOptions`, `send_image_with_options`, `send_video_with_options` and `send_sticker_chunk_with_quote_raw`.

- [#1293](https://github.com/thisnick/agent-wechat/pull/1293) [`d0b5243`](https://github.com/thisnick/agent-wechat/commit/d0b5243909bcdc14a611dcffb5c233e1caad5614) Thanks [@thisnick](https://github.com/thisnick)! - Send a voice note as a reply to an earlier saved message. `wx messages send --voice` accepts `--quote-message-id` and `--quote-server-id`, and `POST /v1/accounts/{account}/sends` with `kind: "voice"` accepts an optional `quote` (requiring both `read` and `send` scope). Each upload piece of a quoted voice note carries `<extcommoninfo><refermsg>` in CGI 127 field 24, and when audio longer than 60 seconds is split into multiple voice notes, only the first note carries the reply. `wechat-protocol` adds `VoiceUpload::with_quote`, `VoiceUpload::quote` and `send_voice_with_quote`.

- [#1302](https://github.com/thisnick/agent-wechat/pull/1302) [`8290529`](https://github.com/thisnick/agent-wechat/commit/82905295d00eeb625e6f47ea747f682fbd08b2ee) Thanks [@thisnick](https://github.com/thisnick)! - Accept either `messageId`, `serverId`, or both in quote/reply references across `POST /v1/accounts/{account}/sends` (`text`, `image`, `video`, `voice`, `media_batch`, and `sticker`), `wx messages send`, `wx stickers send`, and the TypeScript SDK. Supplying both fields continues to cross-check the saved row's server ID and preserves existing idempotency request hashes and `wx` receipt bindings; supplying only `messageId` reads the saved row's server ID (refusing rows without one as `quote_target_unavailable`), and supplying only `serverId` looks up the unique message in the target chat.

- [#1290](https://github.com/thisnick/agent-wechat/pull/1290) [`8448b7b`](https://github.com/thisnick/agent-wechat/commit/8448b7bdf94713cbe9355ea3bcd223426afeb76f) Thanks [@thisnick](https://github.com/thisnick)! - Renew each connected account's WeChat session every 24 hours with its saved login, instead of only after WeChat rejects the session. A renewal waits while a call (a ringing one included), a send, a media job, another change or another request to WeChat is under way. If WeChat doesn't accept one, the account stays signed in and the daemon tries again after 10 minutes, doubling the wait up to 6 hours. Set `sessionRenewalSeconds` in `config.toml` to change the interval (at least 300), or to `0` to turn scheduled renewal off. Thanks to @HypoxanthineOvO for the first version (#1280).

### Patch Changes

- [#1299](https://github.com/thisnick/agent-wechat/pull/1299) [`985b022`](https://github.com/thisnick/agent-wechat/commit/985b02214df5a04773f6e08ec9a03d73f8d360f1) Thanks [@thisnick](https://github.com/thisnick)! - Fix CDN multi-range downloads (including nested forwarded chat-history videos) failing after the first 64 KiB chunk when `substituteftype` or `rsppicformat` uses the zero sentinel (`0`) on subsequent ranges, classify exhausted empty/unparseable CDN replies and retryable transport errors as retryable `transport_unavailable`, and persist typed, privacy-safe `result.cdnDownloadFailure` diagnostics on failed media jobs. In `wechat-protocol`, add `media::CdnDownloadFailure`, `media::CdnDownloadFailureCause`, and `media::is_unreadable_cdn_reply`.

- [#1286](https://github.com/thisnick/agent-wechat/pull/1286) [`621af7e`](https://github.com/thisnick/agent-wechat/commit/621af7e8baab36b157545e7125451180c8c98e95) Thanks [@thisnick](https://github.com/thisnick)! - Show who a sticker, photo, voice note or video replies to when the original is in the same chat. The message's `quote` names the original's sender and type, without its content, and the OpenClaw agent is told which message the reply answers. Thanks @muzi-xiaoren.

- [#1293](https://github.com/thisnick/agent-wechat/pull/1293) [`4b07f7c`](https://github.com/thisnick/agent-wechat/commit/4b07f7c9fee34e585454290149894d75a319a097) Thanks [@thisnick](https://github.com/thisnick)! - Show compact quote previews above photo, video, sticker, voice, and media-set replies in the client UI (resolving loaded originals locally, keeping sender attribution when unloaded, and displaying recalled wording when recalled, with click-to-jump). Allow replying from the composer with photos, videos, voice notes, media sets, or saved stickers without typing text (keeping text required for plain files and older hubs), showing the quote on pending media previews and clearing the reply after sending. Advertise `quotedMediaSend` and `quotedMediaSendScopes` in daemon account capabilities.

- [#1276](https://github.com/thisnick/agent-wechat/pull/1276) [`f54b0f1`](https://github.com/thisnick/agent-wechat/commit/f54b0f193064904ef5f5667030bfc2dc3de5a369) Thanks [@muzi-xiaoren](https://github.com/muzi-xiaoren)! - Upload native chat stickers in 128 KiB pieces on the push connection. Each piece can span multiple encrypted records. Short-link uploads keep their 8 KiB limit.

- [#1296](https://github.com/thisnick/agent-wechat/pull/1296) [`8a62591`](https://github.com/thisnick/agent-wechat/commit/8a625914998e1a98803271b052fd319632bad8a3) Thanks [@thisnick](https://github.com/thisnick)! - Make sent image copies the way the official WeChat clients do. A `standard` image send no longer uploads an original; before, it uploaded a 1,280-pixel JPEG that the message didn't offer. `original` sends a PNG unchanged instead of converting it to JPEG. The standard copy is a JPEG of up to 1,080 pixels on the short edge at quality 60. A PNG that needs no resizing stays a PNG, without its metadata, when a JPEG would save less than 10%. A JPEG source is always re-encoded for the standard copy, so it no longer carries the photo's camera or location details. The thumbnail is a 180-pixel JPEG at quality 70. Transparent areas become white instead of black. Sends whose upload finished before the update keep the copies they were made with; sends not yet uploaded use the new copies. `wechat-protocol` adds `PreparedStandardImageUpload` and `CdnClient::upload_standard_image_async`, and `PreparedImageUpload` accepts PNG originals and standard copies over 65,520 bytes.

- [#1284](https://github.com/thisnick/agent-wechat/pull/1284) [`7cf85d8`](https://github.com/thisnick/agent-wechat/commit/7cf85d803c183df12a0930f627850b02bee6aea3) Thanks [@thisnick](https://github.com/thisnick)! - Keep still PNG stickers as PNG when preparing them, so soft transparent edges survive. Preparation removes metadata such as text, EXIF and color profiles, encodes a resized PNG again, and converts to GIF only when the PNG would be over 1 MiB. Animated PNGs are refused instead of being flattened to one frame. OpenClaw downloads a prepared PNG with a `.png` extension. `wechat-media` adds `prepare_sticker_file_keeping_png`. Thanks @muzi-xiaoren and @HypoxanthineOvO.

## 4.8.0

### Minor Changes

- [#1270](https://github.com/thisnick/agent-wechat/pull/1270) [`4cb89da`](https://github.com/thisnick/agent-wechat/commit/4cb89da91c848cd7c4b4128bb38fc6a3ccb8d4ca) Thanks [@thisnick](https://github.com/thisnick)! - Send 2 to 99 images and videos in one go, one after another in order, and optionally have WeChat show them together as one set. `wx messages send` takes repeated `--image` and `--video` flags and `--as-set`; the HTTP API takes a `media_batch` send (`client.sendMediaBatch` in the TypeScript SDK), returns one `send_batch` job, keeps sending past a failed item and ends `partial`, and its retry sends again only the items that can be retried. `wechat-protocol` adds `MediaGroup`, `send_image_with_group` and `send_video_with_group`. Thanks to @muzi-xiaoren for the original image grouping work (#1258).

- [#1268](https://github.com/thisnick/agent-wechat/pull/1268) [`18ea069`](https://github.com/thisnick/agent-wechat/commit/18ea06968f7962eee5f06a2674f437c0c7d695bd) Thanks [@thisnick](https://github.com/thisnick)! - Keep photos and videos that were sent together as one group together, as the official client stores and lists them:

  - **Profile**: a group member that arrives by sync (received, or sent from the phone) takes the group's time and the sort sequence after the previous member's, is marked in `packed_info_data` and recorded in `MessageGroupTimeInfo`, and keeps its group and `<media_expire_at>` when it is recalled. A member someone else sent is marked "not opened yet", so after a handoff the official client shows the group's size in bold until someone opens it there. A message that arrives in a second a group started in moves to the next second. Rows stored before this version are not changed.
  - **Message pages**: one chat's messages are listed in sort-sequence order, and a page that ends inside a group runs on to the group's end (at most 100 more messages).
  - **HTTP API & SDK**: messages carry `mediaGroup` with the group's `id`, `count` and `type`.
  - **CLI**: `wx messages list` shows a grouped photo or video as `[Photo, group of 3]`.
  - **`wechat-profile`**: adds `MediaGroup` (with `MediaGroup::with_media_expire_at`), `Message::media_group`, `apply_media_group_placement`, `apply_message_session_projection_with_unread_time`, `GroupPlacement`, `ProfileReader::media_group_extent`, `MEDIA_GROUP_TIME_SECONDS` and `MAX_MEDIA_GROUP_TAIL`.

- [#1272](https://github.com/thisnick/agent-wechat/pull/1272) [`cfbadc3`](https://github.com/thisnick/agent-wechat/commit/cfbadc316a9294a1fb19856a9e365b28e0e04026) Thanks [@thisnick](https://github.com/thisnick)! - Add outbound WeChat typing and voice-recording indicators across `wechat-protocol`, the daemon HTTP API (`PUT /v1/accounts/{a}/threads/{id}/typing`), the TypeScript SDK (`setThreadTyping`), `wx chats typing`, the desktop composer, and the OpenClaw channel plugin (matching OpenClaw's WhatsApp typing lifecycle).

### Patch Changes

- [#1269](https://github.com/thisnick/agent-wechat/pull/1269) [`860c900`](https://github.com/thisnick/agent-wechat/commit/860c9004da8bb0c66bc324a144dabd0c1b6163a0) Thanks [@thisnick](https://github.com/thisnick)! - Accept incoming mobile- and desktop-initiated group voice and video call invitations (`voipmt`) on `/calls/socket` (`conference.invitations`) and `/calls/current`: tolerate optional group sender prefixes, auxiliary XML siblings (`multitalk_mode`, `banner`, `tipsbar`), whitespace-wrapped base64, voice `room_type = 2`, optional outer protobuf mirror fields (`f8`, `f4`, `f5`, `f2`), proto3 omitted `member_id = 0`, and unknown protobuf fields across all three layers; route conference invites and cancellations by `voipmt` / `voip-mt` identity rather than solely `@chatroom` `FromUserName`; broadcast empty invitations when pending group invitations expire; tag `voipmt`/`ilinkvoip` skipped controls; and count dropped live call notifications in memory.

- [#1273](https://github.com/thisnick/agent-wechat/pull/1273) [`62f036d`](https://github.com/thisnick/agent-wechat/commit/62f036dfea0b61a8a2f5dbc2b60292807cd49086) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: display grouped photo and video sets (`mediaGroup`) as borderless adaptive collages in chat, and add a "Send as a set" option to the attachment tray when staging 3 or more photos and videos. Recalled set members keep their recall notice visible alongside remaining items, clicking any tile opens the existing flat conversation carousel at that item, Show message jumps back to and highlights the collage, partial batch sends show failed tile overlays with Retry unsent, and same-second message ordering now uses numeric `serverId`s so set tiles stay in order. Also wires `SendPlan.media_group` into outgoing profile projection in `wechat-core` so sent media sets store `<extcommoninfo><groupinfo>` and expose `mediaGroup` immediately. Thanks to @muzi-xiaoren for the original image grouping work (#1258).

## 4.7.2

## 4.7.1

## 4.7.0

### Minor Changes

- [#1241](https://github.com/thisnick/agent-wechat/pull/1241) [`3fc13c0`](https://github.com/thisnick/agent-wechat/commit/3fc13c03240f1b695b7160ae58b481bcd3b2d2b5) Thanks [@thisnick](https://github.com/thisnick)! - Add ordinary WeChat Red Packet inspection and opening across protocol, daemon HTTP API, CLI (`wx`), and desktop/web UI, following the official Linux 4.1.13.26 client (`receivewxhb`, `openwxhb`, and `qrydetailwxhb`, with status persisted to `redEnvelopeTable` in `general.db`):

  - **Protocol & profile**: Add `wechat_protocol::red_packets` (`receive_red_packet`, `open_red_packet`, `query_red_packet_detail`) and `wechat_profile::apply_red_packet_action_update`.
  - **HTTP API & SDK**: Add `GET /v1/accounts/{a}/messages/{id}/red-packet` (`read` scope) and `POST /v1/accounts/{a}/messages/{id}/red-packet/open` (`admin` scope), plus `redPacket()` and `openRedPacket()` on `NativeWeChatClient`.
  - **CLI**: Add `wx messages red-packet show` and `wx messages red-packet open`.
  - **Desktop & web UI**: Make ordinary Red Packet message bubbles interactive with a cover and receipt-details modal (including Open action, refusal/uncertain notices, claim records, and pagination), backed by stateful simulator fixtures.

  Verified live against WeChat Pay servers on Linux for direct one-to-one red packets (`receivewxhb`, `openwxhb`, `qrydetailwxhb`, repeat-open settlement, and `redEnvelopeTable` writeback); group lucky-draw and refusal paths are covered by unit and simulator tests.

## 4.6.2

## 4.6.1

### Patch Changes

- [#1232](https://github.com/thisnick/agent-wechat/pull/1232) [`f42b509`](https://github.com/thisnick/agent-wechat/commit/f42b50935479230b86249eb442c43d653be89196) Thanks [@thisnick](https://github.com/thisnick)! - Improve macOS desktop video streaming playback smoothness, audio/video sync, and cold-start latency across chat, Moments, and Favorites:

  - Replace the desktop custom `wxmedia://` scheme handler with an authenticated loopback HTTP/1.1 streaming proxy (`http://127.0.0.1:<port>/<token>/...`), keeping macOS `WKWebView`/`AVFoundation` on its native streaming HTTP pipeline without 4 MiB slice buffering or custom-scheme atom-walk storms, and cancelling upstream transfers immediately on seek or close.
  - Deduplicate concurrent cold video probes (singleflight) and cache ephemeral `ChannelsTicket` values in memory across sequential Channels resolutions, clearing them on logout or account stop.
  - Pipeline AES-128-ECB CDN (`/download`, `/downloadbig`, `/downloadstorage`, `/downloadstoragev4`) and Mars `cmd = 10005` Moments range reads across up to 4 concurrent slices, and stream direct-HTTPS Moments video ranges via `send_streaming_async`.

## 4.6.0

### Patch Changes

- [#1229](https://github.com/thisnick/agent-wechat/pull/1229) [`d5abd2a`](https://github.com/thisnick/agent-wechat/commit/d5abd2aa73fb9009abdce36ed7406091102becdd) Thanks [@thisnick](https://github.com/thisnick)! - Allow sending and preparing Favorites note thumbnails for tall scrolling screenshots up to 32,768 pixels per edge (raised from 8,192), matching the inbound image inspection cap while keeping existing total-pixel (64 million for JPEG, 16,777,216 for other formats) and 128 MiB decode allocation bounds intact.

- [#1227](https://github.com/thisnick/agent-wechat/pull/1227) [`1c7665e`](https://github.com/thisnick/agent-wechat/commit/1c7665e5db96228b85f3e282b532b9e58091095f) Thanks [@AllocatorXy](https://github.com/AllocatorXy)! - Allow inspecting and profile-validating tall JPEG and PNG scrolling screenshots up to 32,768 pixels per edge while keeping existing download pixel limits (64 million pixels for JPEG, 16,777,216 for PNG) and 64 MiB decode allocation bounds unchanged (oversize `.dat` files above the transfer byte caps retain the bounded 128 MiB fallback decode). Profile read-back now uses the same validation limits and EOI/IEND trailer checks as downloads. Previously, still JPEGs taller than 8,192 pixels and PNGs taller than 4,096 pixels failed download validation with `image_decode_limit` (or `image_decode_failed` for PNGs), and profile writeback/readback capped JPEG/PNG at 20,000 pixels per edge with a 128 MiB full decode. Thanks @AllocatorXy!

- [#1225](https://github.com/thisnick/agent-wechat/pull/1225) [`bc4e6bd`](https://github.com/thisnick/agent-wechat/commit/bc4e6bd994aeb6ff1c51147ef967a375d0091fc6) Thanks [@thisnick](https://github.com/thisnick)! - Stream both Channels and regular (non-Channels) videos on demand over HTTP Range across Chat messages, Moments, and Favorites, with consistent `HEAD`/`GET` metadata and `206 Partial Content` responses for macOS `WKWebView` and range-capable players.

  - `wechat-protocol` adds pure-Rust async byte-range readers: block-aligned AES-128-ECB + PKCS#7 range probing and streaming for chat (`/download`, `/downloadbig`), Favorites (`/downloadstorage`, `/downloadstoragev4`), and WeCom (`tp_media`) videos (`media::CdnRangeProbe`, `media::RangeUnsupported`, `media::CdnClient::{probe_media_range_async, stream_media_range_async, probe_favorite_range_async, stream_favorite_range_async}`, `media::{probe_tp_media_range_async, stream_tp_media_range_async}`), plus prefix-cached ISAAC-64 range probing and streaming for regular Moments videos (`moments::SnsVideoRangeProbe`, `moments::{probe_sns_video_range_cdn, stream_sns_video_range_cdn, probe_sns_video_range_https, stream_sns_video_range_https}`). Download endpoints (`/download*`) now also surface non-zero packed CDN `retcode` values carried inside HTTP 400 replies (such as `-5103017` expiry), leaving upload endpoints unchanged.
  - Unify Channels and regular video range planning across `/v1/accounts/{a}/media/{id}/content`, `/v1/accounts/{a}/moments/{id}/media/{index}/content`, and `/v1/accounts/{a}/favorites/{id}/channels/content` so `HEAD` and `GET` always report the same authoritative length, `Content-Type`, and `ETag`, every satisfiable `Range` request (including open-ended `bytes=0-` and non-faststart EOF `moov` seeks) returns `206 Partial Content`, and non-zero reads inside encrypted 128 KiB prefixes are served from the bounded in-memory decrypted prefix cache.
  - Keep verified cached files served directly from disk, never write unverified partial bytes to official profile paths or the sidecar store during streaming, clear ephemeral probe/prefix caches on logout/stop/disconnect/shutdown, and fall back to a complete verified download when a carrier rejects out-of-order ranges. **Storage behavior note:** unlike earlier releases that downloaded and persisted an uncached video before playback, streaming playback does not write watched videos to `cache/Sns/` or the official/sidecar media cache unless the user explicitly saves them (Download button / `wx` CLI) or a carrier falls back to a full download; unsaved videos re-stream from the CDN on replay and stop playing once the CDN link expires.
  - Update the client UI so Chat regular videos, Chat Channels cards, and Favorites videos stream immediately through `StreamingVideo` without waiting for a full transfer job, while explicit Download actions continue to save complete files cleanly.

## 4.5.0

### Minor Changes

- [#1201](https://github.com/thisnick/agent-wechat/pull/1201) [`ef73d81`](https://github.com/thisnick/agent-wechat/commit/ef73d812e4f3e14091e041e5f1c9d608cbf3409b) Thanks [@thisnick](https://github.com/thisnick)! - Add Favorites media preview/download and rich note editing, Moments Channels video playback with HTTP Range streaming, progressive image loading, unified media downloads, and matching `wx moments` CLI commands.

  - **Favorites media & rich notes (`client-ui`):** Show sidebar thumbnails, photo previews and lightbox, inline video/Sight playback, file downloads, sanitized `WeNoteHtmlFile` rendering, `#1202` rich note creation/editing (`note.blocks`), and clean handling of `image_size_limit` (>25 MB).
  - **Moments Channels & HTTP Range streaming (`wechat-protocol`, `wechat-core`, `wechat-api`, `shared`, `desktop`, `client-ui`):** Stream Moments Channels videos (including videos larger than 512 MiB) and cached Moments videos with HTTP `Range` (`206 Partial Content`), add `POST /v1/accounts/{account}/media-tickets` short-lived stream tickets, add Tauri desktop `wxmedia` Range streaming and streaming save-dialog support for media/Moments paths, and render Moments Channels posts with the shared chat `ChannelsVideoCard` and `ChannelsLiveCard`.
  - **Progressive loading & unified downloads (`client-ui`):** Show shared minimal shimmer/spinner loading indicators, thumbnail-to-full progressive image loading, retryable failed states, and a unified download action across Chat, Favorites, and Moments (including `MediaLightbox` and post overflow `"Download"` / `"Download all"`).
  - **CLI (`wx`):** Add `wx moments notices read`, add `wx moments download <ID>... [--output] [--format zip|dir] [--thumb] [--dry-run]` reusing the shared download bundler and exit codes, and stream `wx moments media` directly to disk (including Channels videos and covers).

- [#1206](https://github.com/thisnick/agent-wechat/pull/1206) [`e8a9397`](https://github.com/thisnick/agent-wechat/commit/e8a9397acfb793cb787fea133bebc7420e345cfd) Thanks [@thisnick](https://github.com/thisnick)! - Add Favorites attachment and note-body downloads through the shared media stack: `GET /v1/accounts/{account}/favorites/{id}/items/{dataId}/media` lists the copies of a picture (`thumbnail`, `original`), video (`thumbnail`, `original`), file (`original`) or note body (`htmlId: "WeNoteHtmlFile"`, `original`, `text/html`) without starting a download; `POST /v1/accounts/{account}/favorites/{id}/items/{dataId}/media-transfers` accepts `FavoriteMediaTransferRequest` (`{ assetId, quality }`) with no idempotency key and returns `202` with a `MediaJob` (joining a running job or returning `available` immediately when already cached); and existing `/media/{assetId}`, `/media/{assetId}/content` (with `Range`, `If-Range`, `If-None-Match`) and `/media-jobs/{id}` (with cancel and retry) routes serve and control them. `MediaAsset` gains optional `favoriteId`, `FavoriteDataItem` gains `htmlId`, verified downloads are written to the official V2 Favorites cache (`business/favorite/{data,thumb}/`) when profile keys allow it and adopted before any network request, and Favorites sync prefetches uncached note bodies in a bounded background pass after detail reads. Adds `wx favorites media` (single attachment or availability check) and `wx favorites download` (one or more favorites as a raw file, per-favorite ZIP archive or directory) to the CLI, and adds `favoriteItemMedia` and `transferFavoriteItemMedia` to the TypeScript SDK.

- [#1202](https://github.com/thisnick/agent-wechat/pull/1202) [`bad3677`](https://github.com/thisnick/agent-wechat/commit/bad3677e19a273aaf2b172615ec56d3a3386f2a7) Thanks [@thisnick](https://github.com/thisnick)! - Favorites notes now support pictures, videos and files when creating (`POST /v1/accounts/{account}/favorites` with `note.blocks` and `wx favorites add` with repeatable `--note`, `--image`, `--video`, `--file` and `--from-message` in argument order) and when editing (`PUT /v1/accounts/{account}/favorites/{id}/note` with `text` or `blocks` and `wx favorites set` with `--note`, `--keep`, `--image`, `--video`, `--file` and `--from-message`). Local media is staged through `POST /v1/accounts/{account}/uploads` (which `wx` streams and releases automatically) and chat pictures, videos and files can be referenced by message ID; image and video thumbnails and video durations are derived locally without buffering whole files, and uploads batch CGI 8756 fast-upload checks before CDN upload. Editing with `text` replaces the note's text while keeping stored pictures, videos and files in place; editing with `blocks` keeps stored items by `existing` `dataId` (exposed on `GET /v1/accounts/{account}/favorites/{id}`), drops omitted items, and preserves conflict-copy (`-435`) and deduplication behavior across media attachments. Notes hold up to 30 media attachments and follow WeChat's 200 MiB per-file limit, streaming files over 25 MiB through chunked `/uploadstoragev4` for both note attachments and chat-message favorites (with one-hour client timeouts in `wx` and the SDK); voice notes, locations, Markdown bodies and other unmodeled note items remain refused with `unsupported_favorite_note`. The SDK updates `addFavorite` and `editFavoriteNote` to accept `FavoriteNoteInput`.

- [#1201](https://github.com/thisnick/agent-wechat/pull/1201) [`9fc31e0`](https://github.com/thisnick/agent-wechat/commit/9fc31e0bbab92644f84b159d01f30473d62a89a6) Thanks [@thisnick](https://github.com/thisnick)! - Sync Moments notice read state across devices.

  - **HTTP API & SDK:** Add `POST /v1/accounts/{account}/moment-notices/read` (`read-state` scope, no `Idempotency-Key`) and `NativeWeChatClient.markMomentNoticesRead()` to mark unread rows read in `sns/sns.db` (`SnsMessage_tmp3.is_unread = 0`), emit a `moment_notice.read` consumer event (`origin: "local" | "remote"`, `upTo`, `updated`), and send WeChat's `StatusNotify` (CGI 251) opcode 7 `MomentsUnreadMsgStatus` notification with the latest notice's `create_time`.
  - **Incoming cross-device sync:** Handle incoming `AddMsg` type 51 (`StatusNotify` opcode 7, `MomentsUnreadMsgStatus`) during NewSync, clearing unread notices up to the reported cutoff (or all unread notices when empty or `0`) in `sns/sns.db` and emitting `moment_notice.read` once per receipt.
  - **Rust crates:** Add `MomentNoticesReadNotification`, `NativeClient::notify_moment_notices_read`, `AsyncAccountRequest::notify_moment_notices_read`, `read_control::RemoteMomentNoticesRead`, and `read_control::parse_remote_moment_notices_read` to `wechat-protocol`, and `MomentNoticesRead` and `apply_moment_notices_read` to `wechat-profile`.

### Patch Changes

- [#1218](https://github.com/thisnick/agent-wechat/pull/1218) [`b2e9856`](https://github.com/thisnick/agent-wechat/commit/b2e9856fef77485ea81a54f48299918e00fcbace) Thanks [@thisnick](https://github.com/thisnick)! - Bound `agent/control.sqlite` sidecar growth and eliminate full-table scan stalls during retention and media polling:

  - Register `event:thread-fold:`, `event:openim-contact:`, `event:thread-openim:`, and `openim-flag-change:` in `runtime_keys` so they age out cleanly instead of growing indefinitely.
  - Prune finished `download` jobs in `media_jobs` and recreatable message attachment rows in `media_assets` (profile-backed `available`, byte-less `pending`/`expired`/`failed`/`cancelled`/`unsupported`, and voice rows without inline audio) after 7 days without adding entries to `retired_keys`.
  - Bound sidecar-only cached message media (`payload_file` for received stickers, link thumbnails, quoted images, and chat-history items) to 1,000 rows, 128 MiB, and 30 days (oldest-accessed first), unlinking evicted files and clearing finished download jobs so a later listing shows `pending` and can re-fetch them.
  - Bound `skipped-control:` and paired `sync-control:` rows to at most 32 newest samples per command form, 512 total, and 30 days (`favorite-skipped:` to 512 total and 30 days), while preserving raw bytes for unfinished/blocked batches and recall evidence.
  - Shorten post-projection `runtime` windows from 30 days to 7 days (1 day for strictly intra-batch/contact phase markers) and compacted `apply_intents` / keyless `operations` from 30 days to 7 days; serialize `incoming-group-receipt:`, `incoming-group-superseded:`, and `metadata-wire:` raw bytes as compact base64 while remaining compatible with 4.4.0 downgrades.
  - Replace index-defeating `substr()` / `LIKE` prefix scans (`runtime_prefix`, `big_xml_jobs`, `pending_metadata`, `pending_read_intents`, `pending_reads`, `media_source_ids_with_prefix`, `forget_authorization`) and `remove_idle_assets`'s correlated `media_jobs` scan with indexed range lookups, and enable `PRAGMA auto_vacuum = INCREMENTAL` for newly created account stores.

- [#1220](https://github.com/thisnick/agent-wechat/pull/1220) [`e02878d`](https://github.com/thisnick/agent-wechat/commit/e02878d1a596f031725aab5785ab77cd4de70184) Thanks [@thisnick](https://github.com/thisnick)! - Add read-only store trim previews to `wx daemon doctor` and offline store trimming with `VACUUM` to `wx daemon doctor --fix`:

  - Plain `wx daemon doctor` remains strictly read-only (never taking `owner.lock` or modifying the data folder) and reports per-account `control.sqlite` trim previews: current file and free sizes, expected space reclaimed, and rows eligible for removal per table and `runtime` key family.
  - `wx daemon doctor --fix` requires the daemon to be stopped (acquiring `owner.lock` and refusing with a clear message and non-zero exit code if the daemon is running), runs the daemon's own retention code across every healthy registered account with no hourly step budget, executes `VACUUM`, and reports before/after sizes and removed row counts per table and `runtime` key family.
  - `--fix` stays scoped to removing stale `daemon/process.json` for dead processes and trimming healthy account `control.sqlite` stores; it never deletes `.sqlite-recovery-*` backups, official profile files, or damaged databases.

- [#1215](https://github.com/thisnick/agent-wechat/pull/1215) [`8fe3911`](https://github.com/thisnick/agent-wechat/commit/8fe3911a30993fdba6063bf3fdc755e2646bc160) Thanks [@thisnick](https://github.com/thisnick)! - Handle incoming sync command 4 (`DelContact`) for existing `@chatroom` groups the way the official Linux client does, instead of blocking projection with `unsupported_existing_contact_deletion`: active groups are marked left (`is_in_chat_room = 2`, bit 0 cleared in `flag`, `local_type = 2`) with the account removed from `chat_room.ext_buffer` and `chatroom_member` when a `chat_room` row exists (preserving the group row, session and chat history), and already-left groups are treated as a no-op. `wechat_profile::NativeGroupEdit::Leave` is updated to match the same writeback for user-initiated group leaves as well. Also treats a SQL `NULL` `flag` as `0` on non-group contact deletions instead of raising `contact_flags_unresolved`, and publishes the contact sync checkpoint alongside the message checkpoint at the end of projection recovery so previously blocked `contact` and `message` batches clear completely on restart or `projection/recover`.

- [#1213](https://github.com/thisnick/agent-wechat/pull/1213) [`2e6a40b`](https://github.com/thisnick/agent-wechat/commit/2e6a40b63057ba32110c2893b10ea695618f9ac3) Thanks [@thisnick](https://github.com/thisnick)! - Keep SQLite WAL locks intact during store admission checks and stop `-shm` read-mark updates from triggering repeated validation copies (`#1209`).

  - Pin admission read descriptors on `control.sqlite` and `control.sqlite-shm` for the lifetime of active SQLite connections on Unix, eliminate `try_clone()` descriptor churn, skip reopening descriptors in `Family::unchanged` and `open_prepared` while connections are open, and release unpinned handles before `connect()` so closing extra descriptors never strips POSIX `fcntl` WAL locks.
  - Compare `-shm` using file identity, length, and the first 100 bytes (`WalIndexHdr` copies and `nBackfill`) instead of hashing the entire `-shm` file past offset 100 or failing on delayed `-shm` timestamp flushes during copy-validation, eliminating false cached-connection evictions and `500 operation_failed` copy loops.

- [#1201](https://github.com/thisnick/agent-wechat/pull/1201) [`58f98b5`](https://github.com/thisnick/agent-wechat/commit/58f98b5a62527482f505f29fc42628b91befdbe4) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: add Group Settings extras in Conversation details — edit or clear your private group remark (up to 256 UTF-8 bytes), toggle Save to contacts, publish or edit a text-only group announcement (up to 2,000 characters with persisted idempotency-key receipt recovery when `canMentionAll` is true), and open the on-demand Group QR code dialog with dynamic 7-day expiry, reusable `InfoPopover` progressive disclosure, PNG download, invite link copy when provided, refresh, and error recovery. The daemon's `/capabilities` response now advertises `remark`, `save_to_contacts`, and `set_announcement` in `groupMutations` along with `groupQrCode: true`.

- [#1211](https://github.com/thisnick/agent-wechat/pull/1211) [`4879089`](https://github.com/thisnick/agent-wechat/commit/48790898a27fbca751e4e0eb27f24af54d7d6724) Thanks [@thisnick](https://github.com/thisnick)! - `wx` polling and follow loops (`--wait` on sends, media jobs, downloads and account operations, `wx login`, `wx daemon logs --follow`, `wx favorites download`, `wx calls monitor --json`, and call sessions) now keep one registered Ctrl-C listener for the whole loop instead of recreating it per wait step. A Ctrl-C arriving while a response or line is being handled is no longer missed, and a Ctrl-C handler registration failure is now reported as an error instead of looking like an interruption.

## 4.4.0

### Minor Changes

- [#1160](https://github.com/thisnick/agent-wechat/pull/1160) [`822d03e`](https://github.com/thisnick/agent-wechat/commit/822d03e2a399ac55732d2caab8a2af9d2a0b5d17) Thanks [@thisnick](https://github.com/thisnick)! - Save call records (message type 50) as messages, as the official Linux client does, instead of skipping them. A missed, declined or ended voice or video call now appears in the chat, fires `message.committed`, and reads back with a `call` summary. The row keeps the server's call bubble unchanged, with the bubble's own time; the chat list shows "Voice Call" or "Video Call", and only a missed call counts as unread. An old legacy call invitation is saved as a "Not answered" call. Call records in groups (the official client receives none) and legacy invitations still ringing stay skipped, and calls this daemon places or answers itself don't add a record yet. Also fixes the outcome read from a saved record's wording code for five codes (not connected, can't accept calls, declined or answered on another device, and a call with a duration).

- [#1164](https://github.com/thisnick/agent-wechat/pull/1164) [`e40f381`](https://github.com/thisnick/agent-wechat/commit/e40f381a25edcc6bcff8541289bc979bd896c4cc) Thanks [@thisnick](https://github.com/thisnick)! - **Breaking change on the event stream:** the daemon no longer sends `contacts.updated`. A contact record changed by a sync with WeChat is now announced as `contact.updated`, with the same `contactId` and `origin` and a new `source` field set to `remote_sync`; a mute set here on a contact's chat is `contact.updated` with `operationId`, `action` `mute` and `origin` `native_mutation`. A client that listened for `contacts.updated` must listen for `contact.updated` instead, and can tell a contact-sync burst apart by `source`. Events stored before the upgrade keep their old kind, so replaying from an older cursor can still return `contacts.updated` rows. The SDK drops `ContactsUpdatedEvent` and adds `ContactChangeSource`.

  `message.updated` now says why a message changed in more cases: `change` is `payment_status_changed` when a transfer or red packet changes status, `voice_note_finished` when a voice note that was still being recorded finishes, and `chat_history_expanded` when a forwarded chat history's full content is saved. Upload notices keep `file_upload_completed` and `file_upload_removed`; `change` is still omitted when the daemon doesn't know why. The SDK's `NATIVE_MESSAGE_CHANGE` lists the new values.

- [#1159](https://github.com/thisnick/agent-wechat/pull/1159) [`94ae182`](https://github.com/thisnick/agent-wechat/commit/94ae1821d263b4dc22d864deb6718ab7b5e75d6f) Thanks [@thisnick](https://github.com/thisnick)! - Keep diagnostic events out of the account event log. `GET /v1/accounts/{account}/events` and `/events/stream` no longer carry `account.push` events with `state: "notified"` (one per push notice), `sync.received` (one per sync batch) or `sync.committed` (one per profile checkpoint). Each pushed message used to add up to three of these around its `message.committed`, which shortened the replay window of the newest 10,000 events. `account.push` with `state: "connected"` or `"reconnecting"` is unchanged. The development hub's work counts (`wx-dev hub`, `GET /wx-dev/counts`) report the same work in a new `sync` list: `pushNotice`, `syncBatch` and `profileCheckpoint`.

- [#1180](https://github.com/thisnick/agent-wechat/pull/1180) [`ffb7993`](https://github.com/thisnick/agent-wechat/commit/ffb7993e6568e52c8e27887035c6720cb199e9a5) Thanks [@thisnick](https://github.com/thisnick)! - Keep more diagnostic events out of the account event log. `GET /v1/accounts/{account}/events` and `/events/stream` no longer carry `account.control_observed`, `media.auto-download`, `contacts.sync`, `contacts.openim_sync`, `contacts.openim_job`, `contacts.lookup`, `credentials.projected`, `media.writeback_examined`, `profile.recovery-pending`, `profile.wal-conversion` or `profile.wal-conversion-skipped`, and these kinds are removed from `EventKind` and `NATIVE_DIAGNOSTIC_EVENT_KINDS`. A `metadata` operation (a contact, avatar, label or group refresh or sync started through `POST .../refresh`, `.../avatar/refresh`, `.../labels/refresh` or the contact and group sync routes) now announces only its final state in `operation.updated` (`succeeded`, `failed` and the other final states); its `queued` and `running` steps are no longer appended. A caller waiting for such an event still hears when it finishes, and `GET /v1/accounts/{account}/account-operations/{id}` still returns every step. `metadata.changed` still announces saved changes. `account.push` (`connected` and `reconnecting`), `projection.blocked` and `group.refresh_blocked` stay in the event log. Operators can read the counts for the removed diagnostic work from the development hub's `/wx-dev/counts` (`sync` list).

- [#1167](https://github.com/thisnick/agent-wechat/pull/1167) [`7fdefe9`](https://github.com/thisnick/agent-wechat/commit/7fdefe9bfa55fd3bb9d96be3e94f140531da2a96) Thanks [@thisnick](https://github.com/thisnick)! - `wx favorites add --note TEXT` and `POST /v1/accounts/{account}/favorites` with `{"note": {"text": ...}}` make a note of plain text in Favorites, the way WeChat's note editor makes one: each line becomes a paragraph, empty lines are kept, and the note's body is uploaded to Favorites before the note is added. Each add makes a new note, even with the same text. Text with no line of text (empty or only line breaks), a NUL character, is over 100,000 characters or has a line over 10,000 characters is refused with `invalid_favorite_text`. The SDK's `addFavorite` takes `{ note: { text } }`.

- [#1186](https://github.com/thisnick/agent-wechat/pull/1186) [`cd6a4d6`](https://github.com/thisnick/agent-wechat/commit/cd6a4d64faf0ee09ff95143a6abeef3165f5e45e) Thanks [@thisnick](https://github.com/thisnick)! - `wx favorites set ID --note TEXT` and `PUT /v1/accounts/{account}/favorites/{id}/note` with `{"text": ...}` replace a note's text, returning `FavoriteNoteChange` (`outcome`: `applied`, `conflict_copy`, `refused` or `unconfirmed`, with `conflictCopyId`), the way WeChat's note editor saves an edit: the daemon refreshes the note from WeChat first so its tags and version are current, keeps its source, creation time and tags, uploads a new body file to Favorites, re-checks the stored row under the account lock, and sends the whole edited note once with one more version. Only a complete note of plain text can be edited: an incomplete row is refused with `favorite_details_incomplete`, a note with pictures, videos or files with `unsupported_favorite_note`, and any other favorite with `favorite_not_a_note`. When the note changed elsewhere and WeChat returns -435 for another edit, the daemon follows the official client: it leaves the original note untouched and saves the edit as a conflict-copy note via CGI 401 titled `Conflicting edit(YYYY-M-D)` in local time (reusing the uploaded body file, keeping tags and creation time, with a fresh source ID and rolled-back version, treating `xwechat_fav_note_conflict_add_limit` as unlimited like the client default), returning `outcome: "conflict_copy"` and `conflictCopyId`. Existing conflict copies are tracked in a temporary operational `runtime` note (capped at 64 per account, holding only operational IDs and timestamps, never note text) checked before sending CGI 426, so repeating a conflicting edit with the same text returns the same copy (for 1 hour after confirmation) or resends a pending copy with its stored client ID (re-uploading first after -399, up to 24 hours from creation) instead of overwriting the original or creating a second copy; notes are removed immediately if the copy disappears or WeChat permanently refuses it, swept at start-up, note edit start and Favorites sync end, and removed by sidecar retention within 24 hours; editing with different text or after deleting the copy or expiry edits normally. A -435 whose server copy matches this device, version and body file (an earlier attempt whose reply was lost) stores the server copy and counts as applied with no copy. A lost edit or conflict-copy reply is checked with one Favorites sync. The SDK adds `editFavoriteNote`.

- [#1156](https://github.com/thisnick/agent-wechat/pull/1156) [`e599643`](https://github.com/thisnick/agent-wechat/commit/e5996433cf47fe684f95a7e2e836de51e4091652) Thanks [@thisnick](https://github.com/thisnick)! - Announce Moments notices on the account event stream (#1139). When the Moments sync saves a like, comment, reply or mention in the profile, the stream carries a `moment_notice.committed` event whose `data` is the notice exactly as `GET /v1/accounts/{account}/moment-notices` returns it, with the same `id`. When a deleted comment takes a notice off the list, a `moment_notice.removed` event carries its `id`, `momentId` and `commentId`. Both are appended after the `sns.db` write commits, once per notice (keyed by the notice's content, not its row ID), so they resume with the usual cursor and `Last-Event-ID`, and applying a staged Moments reply again after a restart adds a missing event without repeating one. The SDK adds the `MomentNoticeRemoved` type. `wechat-profile` adds `ProfileReader::moment_sync_notices` and `MomentSyncNotices`, which read back the notices a Moments sync write stored or deleted; `apply_moments_sync` is unchanged.

- [#1169](https://github.com/thisnick/agent-wechat/pull/1169) [`8125141`](https://github.com/thisnick/agent-wechat/commit/81251410aab09fa8b7aa568d71da9fcc23e8cb75) Thanks [@thisnick](https://github.com/thisnick)! - Share links, Official Account articles, Channels posts and live streams, LiteApp pages and Favorites notes to Moments, as the official Linux client shares them. `POST /v1/accounts/{account}/moments` takes six more `content` kinds: `link` (title, address, optional cover), `article` (title, address, optional Official Account ID, name, brand type and cover; with `photoSet` a photo-set article with its photo count and set cover), `channels_video` and `channels_live` (the Channels IDs and the player's values, kept as given; nothing is uploaded), `lite_app` (title, LiteApp ID, path, query and optional cover) and `note` (title, Favorites ID and items, with only the plain Favorites item fields accepted, and an optional cover). A cover is an upload ID or an `https://` image address, which the daemon downloads over HTTPS from a public host (an `http://` address is fetched as `https://`; at most 8 MiB, an image, no redirect) and uploads to the Moments CDN as a photo over the existing TLS-only uploader. A cover that can't be downloaded fails the job before anything is sent (`moment_cover_unavailable`); a bad cover address is refused (`invalid_moment_cover_url`, HTTP 400). Each kind runs the same `moment_post` job, with the same optional idempotency key and `needs_review` for an unknown outcome. Music, music share, Ting, Mini Program and Channels long-video posts are not offered: the official client can't publish them. The CLI's `wx moments post` gains `--link`, `--article` (with `--title`, `--account`, `--account-name`, `--brand-type`, `--photo-count`, `--photo-cover`), `--card FILE` for any shared kind, and `--cover`; the TypeScript SDK's `postMoment` takes the new kinds.

  `wechat-protocol`: `PostContent` gains `Link`, `PhotoArticle`, `ChannelsVideo`, `ChannelsLive`, `LiteApp` and `Note`, with `PostLink`, `PostPhotoArticle`, `PostChannelsVideo`, `PostChannelsMedia`, `PostChannelsLive`, `PostLiteApp`, `PostNote` and `PostNoteItem` and their constructors, and `CHANNELS_POST_TITLE`, `CHANNELS_POST_URL`, `PUBLIC_PHOTO_ACCOUNT_BRAND`, `NOTE_ITEM_FIELDS` and `MAX_NOTE_ITEMS`. `post_timeline_object` writes each shared kind with `contentDescScene` 3, its attribution, its subtrees in the official serializer's order and its covers as `<media>` photos; `post_client_id` uses each kind's composer type. The post request sets the same fields as a text post.

  Thanks @teest114514 for the first version of the rich post kinds and the API proposal, in #1086.

- [#1158](https://github.com/thisnick/agent-wechat/pull/1158) [`bc61597`](https://github.com/thisnick/agent-wechat/commit/bc615975fd73ca3bcaf59ab7532a5de8eb9c336a) Thanks [@thisnick](https://github.com/thisnick)! - Moments share cards (shared links, articles, songs, video links, notes, Mini Programs and LiteApps) offer only their cover's thumbnail, as the official client shows them. Asking for a full photo that isn't already saved answers `moment_media_full_not_offered` (404) without contacting WeChat, instead of a failed download; WeChat's image server refuses those addresses. Each listed media item has a new `full` field that says whether its full photo or video is offered. Official Account photo posts still download their full photos. A thumbnail request for a photo with no thumbnail address now downloads its full photo, as the official client does; for a share card, WeChat's image server may refuse it. `wechat-profile` adds `MomentMediaFiles` and `ProfileReader::moment_media_files`.

### Patch Changes

- [#1149](https://github.com/thisnick/agent-wechat/pull/1149) [`5ab024b`](https://github.com/thisnick/agent-wechat/commit/5ab024b8fce5555a313beb821c97087bfbe5a4bf) Thanks [@thisnick](https://github.com/thisnick)! - Run the contact drain (CGI 8674) the way the official client does. Any ReliableNotify (longlink 356, action 11) whose biz bitmask has bit 11 now starts it, not only a notice whose mask is exactly 2048. One example is a notice seen right after connecting with bits 7, 11, 20 and 29 set. The drain also starts when the notice has no notify data, or its notify sequence has no bit in common with `0x20004`. Its request now echoes the notice's notify sequence in field 3 on scene 3 and keeps it on scene 4 pages. The drain after login sends scene 7 with field 3 = 0, where every page used to send scene 3 or 4 with the fixed value `0x20004`. Notify data that doesn't parse starts neither the contact drain nor WeCom contact sync, as on the official client. Queued contact notices keep the newest notify sequence, and a notice without one doesn't replace it. A ReliableNotify this build can't read is ignored instead of failing a request that is waiting for its reply. A failed drain started by a notice is recorded as a `contacts.sync` event with state `failed`, and the push session goes on; only a rejected session ends it, as for WeCom contact sync. `wechat-protocol` adds `contact_sync::sync_request` and `Notification::is_contact_notice`. It also removes the old fixed request: `contact_sync::request`, `contact_sync::CONTACT_SELECTOR`, `NativeClient::contact_sync` and `AsyncAccountRequest::contact_sync`. Code that used them builds the request with `contact_sync::sync_request`, sends it with `NativeClient::contact_rpc_raw` and reads the reply with `contact_sync::decode`. The owner chose to release this removal without a major version.

- [#1162](https://github.com/thisnick/agent-wechat/pull/1162) [`9e5b383`](https://github.com/thisnick/agent-wechat/commit/9e5b38351076076eb4b557291cda21d66b31b815) Thanks [@thisnick](https://github.com/thisnick)! - Document the account event log. Every event kind is now declared once in the daemon, and `interfaces/http/events.txt` lists each kind as `consumer` (documented, with typed data) or `diagnostic` (untyped data that may change without notice), with every field of each consumer kind's data. The SDK adds a payload type for each consumer kind, `NativeEventOf<K>` and `NativeKnownEvent`, which narrow on `kind`, the `NATIVE_CONSUMER_EVENT_KINDS` and `NATIVE_DIAGNOSTIC_EVENT_KINDS` lists, and the `knownEvent` and `isEventKind` helpers; `NativeEvent` is unchanged. Event kinds, field names and values on the wire are unchanged.

- [#1148](https://github.com/thisnick/agent-wechat/pull/1148) [`e5adb40`](https://github.com/thisnick/agent-wechat/commit/e5adb4016b06551c46e4c3f1eebc90e0e8df62a9) Thanks [@thisnick](https://github.com/thisnick)! - Reading Favorites (`GET /v1/accounts/{account}/favorites`, `/favorites/{id}`, `/favorite-tags`, and `wx favorites list|get|tags list`) no longer fails with `409 profile_unavailable` while the daemon is writing the profile, for example while it processes incoming messages (#1137). These reads now use the same read path as messages: a pinned snapshot of the profile the daemon owns, instead of a copy of the whole profile that failed when any file changed during the copy. When a profile read still finds the profile changing while it reads, which can happen with a profile the daemon doesn't own, it now returns `503 profile_busy`, which is safe to retry, instead of `profile_unavailable`.

- [#1150](https://github.com/thisnick/agent-wechat/pull/1150) [`19bff03`](https://github.com/thisnick/agent-wechat/commit/19bff037904163d8277485095f220f06c9eb06be) Thanks [@thisnick](https://github.com/thisnick)! - The daemon now notices an outside edit to an account database that keeps the file's length and lands within one timestamp tick of its own last write. It admits the database again instead of reusing its cached connection.

- [#1179](https://github.com/thisnick/agent-wechat/pull/1179) [`f10503a`](https://github.com/thisnick/agent-wechat/commit/f10503a8ab75607b86df25e32b92b70fe738dfef) Thanks [@thisnick](https://github.com/thisnick)! - A contact lookup whose record this build can't read no longer counts as answered anywhere. A contact metadata refresh now reports such a record as a failed item, with `profileProjection: "partial"`, instead of `complete` with nothing saved. The contact catalog sync no longer marks that friend as done. It finishes the page's other friends, asks for that record again on each following pass, and leaves the page unfinished meanwhile (`reason: "unreadable_contact_records"`, with `unreadableCount`). After eight passes it gives the record up so it can't hold the catalog forever. Every result of the pass that gives it up counts it in `failedItems` and `unreadableCount` (`reason: "contact_record_unreadable"` when nothing else is left), and one `contacts.lookup` event with `state: "dropped"` and `source: "catalog"` is sent. A record that's read on a later pass is saved and isn't counted. A contact WeChat refused earlier now stays in the unavailable list, and moves behind the others, when a later answer can't be read.

- [#1154](https://github.com/thisnick/agent-wechat/pull/1154) [`11c3d05`](https://github.com/thisnick/agent-wechat/commit/11c3d058c3e70d309e36dca983c65ee6fded1d76) Thanks [@thisnick](https://github.com/thisnick)! - A contact whose pushed update and lookup reply both carry field controls this build can't read no longer stays uncertain. Before, the lookup counted the unreadable reply as an answer and stopped, so the chat's mute read as unknown, its pin was unknown, and privacy reads and edits failed with `contact_privacy_unresolved` until a readable update arrived. Now the lookup is retried on its usual schedule (up to eight attempts, with a growing delay, about an hour in all); meanwhile the contact keeps showing `remarkPending: true`. When WeChat refuses the contact, or the lookup gives up after WeChat answered at least once (a record that couldn't be read, or no answer for the contact), the mute, pin and privacy marks left by the updates that queued it are released, so the saved values show again, and a `contact.updated` event (`origin: "lookup"`) tells clients to refetch the contact. A lookup re-queued by a later change, such as a remark edit, still releases the earlier updates' marks. Marks a newer update set stay, and pending friend and privacy changes stay pending until a readable record arrives; while a privacy change that WeChat applied only in part waits for one, privacy stays unresolved. When every attempt failed to reach WeChat, the marks stay. The development hub's `/wx-dev/counts` counts each unreadable reply (`contactLookupRetrying`) and each lookup that gives up (`contactLookupDropped`). The one-time lookup of friends saved by older builds now also asks again for a friend whose record couldn't be read, instead of counting it as done.

- [#1184](https://github.com/thisnick/agent-wechat/pull/1184) [`240220c`](https://github.com/thisnick/agent-wechat/commit/240220c3d9edb06a4397e94f4fa64171fa795da3) Thanks [@thisnick](https://github.com/thisnick)! - `wx events watch` and `wx messages watch` no longer miss a Ctrl-C that arrives while an event is being printed or its cursor saved. Before, such a Ctrl-C was lost and the watch kept waiting for the next event. If `wx` can't install its Ctrl-C handler, the watch now reports the error instead of exiting as if interrupted.

## 4.3.0

### Minor Changes

- [#1125](https://github.com/thisnick/agent-wechat/pull/1125) [`4173659`](https://github.com/thisnick/agent-wechat/commit/4173659756b3cbffc23738b5ce59f85c28f861b9) Thanks [@thisnick](https://github.com/thisnick)! - Star and block contacts the way the official client does. `PATCH /v1/accounts/{account}/contacts/{id}` takes `starred` or `blocked` (with `expectedVersion`), and `wx contacts set` takes `--starred true|false` and `--blocked true|false`. An ordinary contact's change is one full-contact write built from WeChat's current copy, and the new flag is saved once WeChat accepts (the official client saves it before WeChat replies); a WeCom contact's is a CGI 806 request that finishes when contact sync brings it. Groups can't be starred or blocked. Contacts now report `starred` and `blocked`, and `GET /v1/accounts/{account}/contacts?blocked=true|false` filters on it; blocked contacts stay in the list. A change already in place succeeds without sending anything. `wechat-protocol` adds `ContactMark` and `contact_mark_request`, and `wechat-profile` adds `apply_contact_flag_patch`.

- [#1140](https://github.com/thisnick/agent-wechat/pull/1140) [`ec8ab90`](https://github.com/thisnick/agent-wechat/commit/ec8ab90793fbfdf812c918b860c60d36686aee38) Thanks [@thisnick](https://github.com/thisnick)! - Post to Moments and delete your own posts, as the official Linux client does. `POST /v1/accounts/{account}/moments` publishes text (`{"content": {"kind": "text", "text"}}`), up to nine photos (`{"kind": "images", "text", "sources"}`, JPEG, PNG or BMP uploads) or one video of more than 1 and at most 30 seconds (`{"kind": "video", "text", "source"}`, MP4, MOV or 3GP), with `visibility` everyone, only me, visible to or hidden from chosen people and contact labels, and up to ten `mentions`. Photos are decoded upright, flattened onto white, scaled to fit 1440×1080 and written as JPEG; a video is transcoded to HEVC within 1280×720 at up to 30 frames per second with a JPEG cover. The post runs as a `moment_post` job and takes an optional idempotency key: the same key and body return the same job, another body under the key is a conflict, each request without a key starts a new job, and a post or upload whose outcome is unknown stops at `needs_review` and is never sent again. Once WeChat accepts it, the uploaded media is copied into the profile's Moments cache, the feed's first page is read again and the post's publish record is kept, in the official `sns.db` format. `DELETE /v1/accounts/{account}/moments/{id}` deletes your own post and takes no key. As in the official client, it removes the post's feed row and then reads your album's first page again, so lists stop showing it. A post read by ID that is known to be deleted comes back with `deleted: true` and its media aren't served. The daemon knows from its record of your deletion, kept 30 days; after that, from WeChat's answer when an unlisted post of yours is read. The CLI adds `wx moments post` (`--text`, `--image`, `--video`, visibility and `--mention` flags) and `wx moments delete`, and the TypeScript SDK `postMoment` and `deleteMoment`.

  `wechat-protocol` adds the post XML builder (`post_timeline_object`), the post request and reply (CGI 209, without the device report), the post client ID, post deletion as `ObjectOp::Delete` (CGI 218 operation 1, sent with `object_op_request` and `NativeClient::moments_object_op`), the Moments upload routes (`decode_sns_cdn_routes`, `NativeClient::moments_cdn_routes`: a matching `getcdndns` routing rule first, then the app and Moments groups) and `upload_sns`, which sends a photo as one binary stream frame and a video as the `/sns/apply`, `/sns/uploadblock` and `/sns/fin` steps, only ever over TLS (SNI `sni.wxapp.tc.qq.com`, port 443, the server certificate verified as for HTTPS) on the account's stream transport; unlike the official client, nothing falls back to plain TCP, so a route without TLS refuses the upload before sending. `StreamTransport` gains `connect_tls`, which the native transport implements with rustls and which by default fails with the new `TransportError::TlsUnsupported`; an upload the host or route can't send that way fails before anything is sent (`SnsCarrierUnsupported`, job code `moment_upload_unsupported`), and reports a CDN reply's non-200 HTTP status as `CdnHttpStatus` (same message as before). `wechat-profile` adds `stage_publish_data`, `apply_moment_published`, `apply_moment_deleted` and `ProfileReader::moment_listed`. The account sidecar gets migration 18 (`moment_posts`).

  Breaking change in `wechat-protocol`: `wechat_protocol::moments::ObjectOp` is now `#[non_exhaustive]` and gains `Delete` (deleting your own post, sent with `moments_object_op`); exhaustive matches on it need a wildcard arm.

  Moments photo and video downloads now always use HTTPS with the certificate verified: `media_url` returns an HTTPS address for a video too. A server whose certificate isn't valid for its host name fails the download with `moments_media_certificate_mismatch` (HTTP 502), and the daemon log names the host and the certificate's names. As in the official client, a video or a video post's thumbnail on one of its 36 approved video hosts is downloaded through the Moments CDN when `getcdndns` has a download route: command 10005 stream frames in 256 KiB ranges to the route's addresses, never to the address's own host, only over TLS (SNI `wxapp.tc.qq.com`, certificate verified). A route without TLS, which the official client would use over plain TCP, falls back to HTTPS from the address's host; a CDN redirect to an `http://` address is refused and the download goes on through the CDN; QUIC is not used. `WX_MOMENTS_MEDIA_TRACE=1` logs every Moments media download's host, kind, carrier (`transport=cdn10005|https`, `route_tls`) and result. `wechat-protocol` adds `CertificateNameMismatch`, which the native HTTP transport attaches to such a failure, and `download_sns_video_cdn`, `sns_download_carrier`, `SnsDownloadCarrier`, `SnsDownloadTarget`, `SnsCdnDownloadNotes`, `SnsRouteStale` and `SNS_APPROVED_VIDEO_HOSTS`.

- [#1132](https://github.com/thisnick/agent-wechat/pull/1132) [`4e27399`](https://github.com/thisnick/agent-wechat/commit/4e2739906067969b8174a16f1d4c30aebd043579) Thanks [@thisnick](https://github.com/thisnick)! - Fold chats into "Minimized Groups" the way the official client does. `PUT /v1/accounts/{account}/threads/{id}/fold` takes `{"folded": true|false}` with no idempotency key, and `wx chats fold` and `wx chats unfold` call it. Only a muted chat can be folded (`fold_requires_mute`), and folding a pinned chat also unpins it. A direct chat's fold is one full-contact write built from WeChat's current copy; a group's is oplog opcode 74, followed by a full-contact write when the group was pinned; a WeCom (`@openim`) chat's is CGI 806 type 17, followed by an unpin only after WeChat accepts the fold, and finishes when contact sync brings it. WeCom groups (`@im.chatroom`) are refused. The new setting is saved once WeChat accepts it (the official client saves it before WeChat replies). Chats now report `folded`, `GET /v1/accounts/{account}/threads?folded=true|false` filters on it (`wx chats list --folded`), and chat lists leave out the official client's folded-chats holder row. The SDK adds `setThreadFolded` and `threads({ folded })`. Unmuting a folded direct chat now also unfolds it in the same write, as the official client does (a folded group already unfolded on unmute). `wechat-protocol` adds the `GroupMutation::Fold` variant (code that matches every variant of this enum needs an arm for it) and `contact_folding_requests`, and `contact_notification_request` clears the fold bit when unmuting a folded chat; `wechat-profile` adds `ProfileReader::thread_folded`, `apply_contact_fold_patch` and `ContactFoldWrite`.

### Patch Changes

- [#1135](https://github.com/thisnick/agent-wechat/pull/1135) [`c05a12c`](https://github.com/thisnick/agent-wechat/commit/c05a12c2b877f5d136a9b2c1b8f5451c3c0528f1) Thanks [@thisnick](https://github.com/thisnick)! - Keep the official client's "Minimized Groups" session row (`@placeholder_foldgroup`) current, as Linux does: each message saved into a folded chat (incoming, own, synced, system messages and pats) creates the row if needed and merges that message into it, in the same session transaction as the chat's own row. Its unread count grows by the unread the chat got for the message, its summary and time follow the newest message, its sender is the message's sender (a group member, not the group), and it is shown again (`is_hidden = 0`). A later recall rewrites only the chat's own row, so the holder keeps the original summary, as on Linux. A message only ever saved already recalled shows the recall notice in its chat and doesn't update the holder (`apply_recalled_message_session_projection`). Session repairs, folding, unfolding and reading leave it alone, and `GET /threads` still hides it. The fold lookup reads `contact.db` read-only and never fails a message save: if it can't read the contact, the holder is skipped. Within one sync batch spanning several folded chats the newest message wins, where the official client keeps the first chat in username order. `wechat-profile`'s `apply_message_session_projection` now writes this row and moved to its own module (its signature is unchanged), and `wechat-profile` adds `apply_recalled_message_session_projection`.

## 4.2.0

### Minor Changes

- [#1089](https://github.com/thisnick/agent-wechat/pull/1089) [`d0a2bdf`](https://github.com/thisnick/agent-wechat/commit/d0a2bdf83961807e09422bdb1f01df923fb81fbb) Thanks [@teest114514](https://github.com/teest114514)! - Read Official Account articles as Markdown. `GET /v1/accounts/{account}/messages/{id}/article` (scope `read`), `wx messages article MESSAGE_ID` and the SDK's `messageArticle` return the article a saved message links to: its title, author, account name, publish time and the body as Markdown. The daemon asks WeChat to open the page for the account, fetches it over HTTPS without running scripts, and stores nothing; only `mp.weixin.qq.com` links are read, and redirects that leave that host are refused. The address WeChat authorizes is a credential for the account's web session, so it stays inside the daemon and is never returned. New error codes: `article_link_required` (409), `article_unavailable` (502) and `article_upstream_rejected` (502).

  `wechat-protocol` gains the `webview_a8key` module (the five `geta8key` requests, their route selection and the Linux web view's User-Agent) and `NativeClient::resolve_web_a8key`.

- [#1121](https://github.com/thisnick/agent-wechat/pull/1121) [`fd9e1bb`](https://github.com/thisnick/agent-wechat/commit/fd9e1bbb101cbbed264a078c2ae8c4018bb9d337) Thanks [@thisnick](https://github.com/thisnick)! - Contact edits, contact removal and deleting a friend request's local history no longer take an idempotency key, because repeating any of them leaves the same result. `PATCH` and `DELETE /v1/accounts/{account}/contacts/{id}` and `DELETE /v1/accounts/{account}/contact-requests/{id}` ignore an `Idempotency-Key` header, and each request is its own attempt. `wx contacts set`, `wx contacts remove` and `wx contacts requests delete` drop `--idempotency-key`, and `wx contacts set` no longer saves an intent file under `receipts/`. The TypeScript SDK's `updateContact`, `removeContact` and `deleteContactRequest` drop their `key` argument. The OpenClaw contact tools' `remove` and request `delete` actions no longer take `idempotencyKey`. If a reply is lost, send the change again: a removal of someone already removed, a delete of history already gone, and a privacy change already in place now succeed without sending anything. Sending and accepting friend requests still take a key. Intent files that earlier versions of `wx contacts set` left under `receipts/` (`contact-update-*.json` and `.lock`) are no longer read and can be deleted.

- [#1099](https://github.com/thisnick/agent-wechat/pull/1099) [`5f7b85d`](https://github.com/thisnick/agent-wechat/commit/5f7b85d8acecf0b3cc54620d9fef3262b7074c75) Thanks [@thisnick](https://github.com/thisnick)! - `wx favorites add` and `POST /v1/accounts/{account}/favorites` also add pictures and videos. As the official client does, the files and their thumbnails are looked up on the Favorites CDN and uploaded there first when not found; a file not saved yet is downloaded from the chat first. A failed upload is reported as `favorite_media_upload_failed` and adds nothing. When WeChat refuses an add because it did not find an uploaded file, the next add of that message uploads the files again and repeats the same request.

- [#1099](https://github.com/thisnick/agent-wechat/pull/1099) [`de15832`](https://github.com/thisnick/agent-wechat/commit/de15832d7b5f210a5cb60c47e5a3e2d7fec8556e) Thanks [@thisnick](https://github.com/thisnick)! - Add chat messages to Favorites. `wx favorites add MESSAGE_ID` and `POST /v1/accounts/{account}/favorites` with `{"messageId": ...}` (admin scope) save a text, link or location message the way the official client does, and return the favorite with whether WeChat applied the add. Adding a message that is already a favorite moves that favorite to the top. A lost reply is checked with one Favorites sync before answering; adding again sends the same request with the same client ID unless the favorite has arrived by then, and adds of one account run one at a time. Favorites synced from WeChat now also record the message they were saved from (their source ID); favorites earlier builds stored without it get it from their stored XML the next time a message is added, so adding one of them again moves it instead of saving it twice.

- [#1099](https://github.com/thisnick/agent-wechat/pull/1099) [`47346cf`](https://github.com/thisnick/agent-wechat/commit/47346cfd32f7356e7d82f41d49e276ee7fbd519c) Thanks [@thisnick](https://github.com/thisnick)! - `wx favorites add --text TEXT` and `POST /v1/accounts/{account}/favorites` with `{"text": ...}` save a piece of text that isn't in any chat as a text favorite of its own, the way the official client saves text to Favorites. Adding the same text again moves its favorite to the top instead of saving it twice. Empty text, text containing a NUL character, and text over 512 KiB are refused with `invalid_favorite_text`.

- [#1090](https://github.com/thisnick/agent-wechat/pull/1090) [`fb62a04`](https://github.com/thisnick/agent-wechat/commit/fb62a047d26b437f9315bc1527987de1d7933cf5) Thanks [@teest114514](https://github.com/teest114514)! - Moments: read more shared cards. A post's `kind` and `share.kind` can now be `music` (types 4 and 42), `ting_listen` (47), `ting_category` (48), `channels_live` (34), `mini_program` (30), `lite_app` (41) or `note` (26). The kind comes from the post's type alone, as the official Linux client classifies posts, and a card is shown only when its identifying field is stored (a Ting ID, a live stream ID, a Mini Program or LiteApp ID, or a title). `share` gains optional `subtitle`, `album`, `audioUrl`, `lowAudioUrl`, `coverUrl`, `appId` and `itemId`, read from the elements the official client stores. Addresses are given only when they are http or https, and `coverUrl` is only a cover the card itself names, never a post photo. Other types are unchanged: links, articles and Channels posts read as before, and types such as 5, 32, 33 and 35 stay `other`.

  `wechat-profile` adds `MomentCard`, `MomentCardKind` and `ProfileReader::moment_cards`, which read these cards from stored posts. `MomentPost` is unchanged.

- [#1106](https://github.com/thisnick/agent-wechat/pull/1106) [`fdd8e10`](https://github.com/thisnick/agent-wechat/commit/fdd8e10563b5d8c5d98df2ad05c80612ee13a257) Thanks [@thisnick](https://github.com/thisnick)! - Moments notices, likes and comments. The daemon now runs the Moments sync (`mmsnssync`) when WeChat asks for it, as the official Linux client does: on a push or heartbeat whose selector has bit `0x100`, or a NewSync reply whose continue flag has it, once per trigger. Its key is the account's one sync key, shared with message sync; the reply's key is merged into the stored key and staged with the reply before anything is applied, so a message sync running at the same time never loses a key, and the profile's saved sync position waits until the reply is in the profile. A friend's newest post sets the feed's red-dot row, likes, comments, replies and mentions on your posts and comments become notices in the profile's `SnsMessage_tmp3`, deleted posts leave the feed and deleted comments' notices are marked deleted, all in the official `sns.db` format. A like or comment WeChat refuses is recorded in `SnsErrorMessage`, as the official client records it.

  New routes: `GET /v1/accounts/{account}/moment-notices` lists the notices newest first (`unread=true`, `before`, `limit`); `PUT` and `DELETE …/moments/{id}/like` like and unlike a post, and `DELETE …/moments/{id}/comments/{comment}` deletes your own comment, each returning the post and taking no idempotency key; `POST …/moments/{id}/comments` (`{"text", "replyTo"}`) comments or replies and returns a `moment_comment` operation; its idempotency key is optional, and without one a repeated request may post the comment twice. A comment is sent once: when the outcome is unknown the operation stops at `needs_review` and is never resent. Comment jobs are removed 7 days after they were made, whatever their state (a comment still queued or sending then is ended first); after that the operation reads as expired and reusing its key posts a new comment. Deleting a comment without a 32-bit ID, which the request can't name, is refused with `moment_comment_not_deletable`. Replying to the comment of someone who is not a friend is refused. The CLI adds `wx moments notices`, `like`, `unlike`, `comment` and `uncomment`, and the TypeScript SDK `momentNotices`, `likeMoment`, `unlikeMoment`, `commentMoment` and `deleteMomentComment`.

  `wechat-protocol` adds the Moments sync request and reply, the `SnsActionGroup` notice decoder, the like and comment request (CGI 213) and the unlike and comment-deletion request (CGI 218), with `NativeClient` methods; `Notification` and `SyncBatch` say whether they ask for message work or a Moments sync. `push::notification` can now return a command-24 notice whose selector has only the Moments bit (`0x100`), which asks for no message work: callers should check `Notification::requests_message_sync()` before running a message sync. `wechat-profile` adds `apply_moments_sync`, `stage_moment_notice`, `stage_moment_edit`, `stage_moment_error`, `apply_moment_error` and `ProfileReader::moment_notices` and `moment_content`. The account sidecar gets migration 17 (`moment_comments`).

- [#1087](https://github.com/thisnick/agent-wechat/pull/1087) [`122d713`](https://github.com/thisnick/agent-wechat/commit/122d713ffcc1842a30df7569d67b972282c3eba4) Thanks [@teest114514](https://github.com/teest114514)! - Music cards. `wx messages send --music <url> --title <title>` and `POST /v1/accounts/{account}/sends` with `kind: "music"` send a song card (subtype 3) in the layout the official client forwards one, with AppMsg type 3. `--music-video` (`"subtype": 76`) sends a music-video card, which the official desktop client can't send or show. Received song and music-video cards carry their song details in the message's link card (`link.music`), and music-video cards, which were not read before, now produce a link card. Nothing is fetched from a card's addresses. `wechat-protocol` adds the `music_card` module.

- [#1071](https://github.com/thisnick/agent-wechat/pull/1071) [`7bb4282`](https://github.com/thisnick/agent-wechat/commit/7bb42828f22aa14e339b6b4330427fbe292c8dbe) Thanks [@teest114514](https://github.com/teest114514)! - Contacts gain profile details: `gender` (`male` or `female`), `region` (`country` code, `province` and `city`, as WeChat sends them), `signature` (the "What's Up" text), `source` (how the contact was added: the `code` and, for the ten the official client names, a `kind` such as `wechat_id_search` or `qr_code`) and `addedAt`. Each is null when not set. They appear in `GET /v1/accounts/{account}/contacts`, a contact's detail and `wx contacts get`.

  The daemon now saves contact updates as the official Linux client does: each update from WeChat (sync commands 2 and 17, and contact lookups) replaces the contact's whole row and `extra_buffer`, where the profile details live. Fields an update leaves out are cleared. Field versions (ModContact field 89) are saved and compared like the official client, so an older update no longer overwrites a newer remark, label list, source or added time, and updates under a field version are applied at once instead of waiting for a lookup. The flags are stored as the update gives them (mask AND value), and the contact type follows them, as on the official client. Sync command 17, which this build skipped before, is now applied; updates skipped earlier are not replayed. Once per account after upgrading, after its history has caught up, friends saved by an older build are looked up a few at a time to fill in their details.

  `wechat-profile` adds `apply_contact_record` (replace a contact's row with one ModContact record, keeping the saved values its field controls keep), `plan_contact_field_controls`, `saved_contact_field_controls` and `contact_profile` (read the profile details). `wechat-protocol` adds `contact_fields::contact_field_controls`, which reads a ModContact's field controls with their versions; `controlled_contact_fields` now reads them as the official client does, without checking the counts or which fields they name.

  Removed, as the daemon no longer uses them (the maintainer chose to remove them without a major version bump): `wechat_protocol::contact_fields::contact_mute_patch` and `contact_pin_patch`, which read a mute or pin change from a partial flag mask; `wechat_profile::apply_contact_business_patch`, which patched a business account's row and `biz_info`; and `wechat_profile::apply_contact_label_list`, which wrote a contact's label list alone. `apply_contact_record` replaces the last two.

  Thanks @teest114514 for the first version of the profile field readers.

- [#1115](https://github.com/thisnick/agent-wechat/pull/1115) [`4d8045f`](https://github.com/thisnick/agent-wechat/commit/4d8045fb2f02146ae95eeeb7e5875a29d1a1d8ec) Thanks [@thisnick](https://github.com/thisnick)! - Edit and remove WeCom (`@openim`) contacts the way the official client does. `PATCH /v1/accounts/{account}/contacts/{id}` sets or clears a WeCom contact's remark, `DELETE` removes the contact and keeps the chat history, and `PUT .../threads/{id}/pin` and `PUT .../threads/{id}/notifications` pin and mute a WeCom chat. Each sends one CGI 806 request, writes nothing locally, and finishes when contact sync brings the change; an edit replaced by a later edit of the same setting before sync finishes as `superseded`. The thread routes answer a WeCom chat with a contact operation carrying the same `action` and `targetId`, which `wx chats` and the TypeScript SDK accept. When sync pins or unpins a WeCom chat, its chat-list time moves to now, as in the official client, and WeCom chats now report `pinned` and `muted` in `GET /threads` and send `thread.updated` when either changes. WeCom contacts now return a `privacyVersion` for remark edits next to `privacyUnavailable`. WeCom contacts take no labels: setting them fails with `wecom_labels_unsupported` (400).

  `wechat-protocol` adds `openim::oplog_request` and `OpenImOplog` for the CGI 806 changes, and `wechat-profile` adds `apply_openim_pin_transition`.

- [#1070](https://github.com/thisnick/agent-wechat/pull/1070) [`4b37735`](https://github.com/thisnick/agent-wechat/commit/4b37735ed3275b493670dbca44edb1cd4af6de9c) Thanks [@teest114514](https://github.com/teest114514)! - The daemon syncs WeCom (`@openim`) contacts into the official profile and can add them. `POST /v1/accounts/{account}/search/contacts` takes an optional `groupId` (`wx contacts search ID --group GROUP`) to find a WeCom user who is a member of an `@chatroom` group; without it, an `@openim` query uses the ticket saved for that person and fails with `wecom_context_required` when none is saved, and `groupId` with any other query fails with `wecom_contact_required`. A WeCom result has `source: "wecom"`. A received WeCom contact card now has a `recipientRef` on single-message reads, like a personal card. `POST /contact-requests` with a WeCom reference sends WeChat's WeCom add request, which either adds the person or sends the greeting as a verification request; the operation's `result.wecomOutcome` is `added` or `request_sent`. WeCom requests offer only the `hideTheirPosts` privacy option; `chatsOnly` or `hideMyPosts` fails with `wecom_privacy_unsupported`. Incoming WeCom requests can be accepted with `POST /contact-requests/{id}/accept`; this hasn't been tested against WeChat yet. Contacts gain a `gender` field (`male`, `female` or null; filled for WeCom contacts), and a WeCom contact's `classification.openIm` gains `customInfo` (the custom lines their company shows on their profile) and `channelsUsername`. In the TypeScript SDK, `searchContacts` accepts `{ query, groupId }` in place of the query string.

### Patch Changes

- [#1105](https://github.com/thisnick/agent-wechat/pull/1105) [`c9bcdc0`](https://github.com/thisnick/agent-wechat/commit/c9bcdc0f1aacaa3e141f1ab0aebfb8e00feb1237) Thanks [@thisnick](https://github.com/thisnick)! - Moments: Channels posts and live streams are stored and read as the official Linux client does.

  - A live stream (type 34) the server sends as `<finderLive>` is now stored under that name, with its live status, verification icon and cover sizes, so its card is no longer lost. Posts stored before this release keep no card until the server sends them again. One sent as `<finderLiveInvite>` keeps only the children the official client writes for an invite. A `<finderLive>` cover given in `<media>` replaces the direct one, as in the official client. The live stream card reads either name.
  - A post is a Channels post (`kind: channels`) only when its type says so (28, or 36 for a long video): a `<finderFeed>` element no longer makes a photo, text, link or other post a Channels post. For types 28 and 34 the source is `<finderFeed>`'s author when the post has one, else the live stream's.
  - A shared link the server sends as `<url>` instead of `<contentUrl>` is now stored, as `<contentUrl>`.
  - `<finderLiveInvite>`, `<musicInfo>` and `<chatbothistory>` with no children are stored as `<tag/>`, as the official client writes them.

  Going back to an earlier version loses the card of live streams stored as `<finderLive>`, which earlier versions do not read.

  In `wechat-profile`, `MomentPost::finder_feed` is now set for posts of types 28 and 36 only, also when the post has no `<finderFeed>`, and never for other types.

## 4.1.0

### Minor Changes

- [#1059](https://github.com/thisnick/agent-wechat/pull/1059) [`ea9e2ff`](https://github.com/thisnick/agent-wechat/commit/ea9e2ff300b6271e8efeb759d57cc74f30fe8d93) Thanks [@thisnick](https://github.com/thisnick)! - Edit contact labels (tags). `POST /v1/accounts/{account}/contact-labels` creates a label, `PATCH` and `DELETE /v1/accounts/{account}/contact-labels/{id}` rename and delete one, and `PATCH /v1/accounts/{account}/contacts/{id}` takes `labelIds`, the contact's complete new set of labels. Each returns an operation and is sent to WeChat once; an uncertain outcome stops at `needs_review`. Creating, renaming and deleting a label take no idempotency key and are safe to retry: a create first fetches the label list from WeChat and returns the label that already has the name (`result.reused`), a rename to the current name sends nothing, and deleting a label that is gone returns 404 `contact_label_not_found`. Setting a contact's labels takes an idempotency key like the contact's other settings, and is always sent, with `result.changed` false when the saved set already matched. After a create, rename or delete the label list is fetched from WeChat again. A contact's `labels` change when WeChat sends the contact back through contact sync, as with the official client, which writes nothing locally. The CLI gains `wx contacts labels create`, `rename` and `delete`, and `wx contacts set --labels` and `--clear-labels`.

- [#1063](https://github.com/thisnick/agent-wechat/pull/1063) [`25f43fa`](https://github.com/thisnick/agent-wechat/commit/25f43fa3a9ed9b19511ecb6fadf1d6863747beed) Thanks [@thisnick](https://github.com/thisnick)! - Remove favorites and organize their tags. `wx favorites remove`, `wx favorites set --add-tag/--remove-tag`, `wx favorites tags rename` and `wx favorites tags remove`, and the routes `DELETE` and `PATCH /v1/accounts/{account}/favorites/{id}` and `PATCH` and `DELETE /v1/accounts/{account}/favorite-tags/{id}` (admin scope), send the change to WeChat once and report, per favorite or tag, whether WeChat applied it. Tagging with a new name creates the tag. A lost reply is reported as `favorite_change_uncertain` and is not retried; the next sync shows the result.

- [#1038](https://github.com/thisnick/agent-wechat/pull/1038) [`378923c`](https://github.com/thisnick/agent-wechat/commit/378923c110e561d989b71cb9ce0bc5372e64912b) Thanks [@teest114514](https://github.com/teest114514)! - Read your WeChat Favorites. The daemon syncs Favorites and their tags into the account's profile after it connects, whenever WeChat reports a change, and in the background when you list them. `wx favorites list`, `wx favorites get` and `wx favorites tags list`, and the routes `GET /v1/accounts/{account}/favorites`, `/favorites/{id}` and `/favorite-tags`, show them with their type, text, source, tags and attachment descriptions. Favorites can't be changed and attachments can't be downloaded yet.

- [#1066](https://github.com/thisnick/agent-wechat/pull/1066) [`a768e1f`](https://github.com/thisnick/agent-wechat/commit/a768e1f80dfaebebab9556d28c1a433edf5a3f33) Thanks [@thisnick](https://github.com/thisnick)! - Fetch a joined group's invite QR code with `wx groups qr-code` or `GET /v1/accounts/{a}/groups/{id}/qr-code`, live from WeChat as the official client does. The code is not saved. Clear a group remark with `wx groups remark <ID> --clear` or `{"remark": ""}`. `wechat-protocol` adds `group_qr_code_request`, `decode_group_qr_code`, `GroupQrCode`, `NativeClient::group_qr_code_raw` and `Service::GroupQrCode`, and accepts an empty `GroupMutation::Remark` as a clear. Publish a text-only group announcement with `wx groups announce <ID> <TEXT>` or `PUT /v1/accounts/{a}/groups/{id}/announcement` (owner and administrators only); `wechat-protocol` adds `GroupMutation::SetAnnouncement`, `group_announcement_request`, `group_announcement_source_id` and `MAX_GROUP_ANNOUNCEMENT_CHARS`. Code that matches `GroupMutation` with no wildcard arm needs an arm for `SetAnnouncement`.

- [#1031](https://github.com/thisnick/agent-wechat/pull/1031) [`46a8b34`](https://github.com/thisnick/agent-wechat/commit/46a8b343df7599c90e390b337a12f342edcc4ef1) Thanks [@teest114514](https://github.com/teest114514)! - Set your private remark for a group and save a group to or remove it from Contacts: `wx groups remark`, `wx groups save-to-contacts` and `wx groups remove-from-contacts`, or `PATCH /v1/accounts/{a}/groups/{id}` with `remark` or `savedToContacts`. Groups now report `savedToContacts`. In `wechat-protocol`, `GroupMutation` gains `Remark` and `SaveToContacts`, built with the new `group_contact_request`. Based on the group work contributed by teest114514 in #1031. Code that matches `GroupMutation` with no wildcard arm needs arms for `Remark` and `SaveToContacts`.

- [#1057](https://github.com/thisnick/agent-wechat/pull/1057) [`ebab764`](https://github.com/thisnick/agent-wechat/commit/ebab764f3a50f1ddf71791909495940fa5889d59) Thanks [@thisnick](https://github.com/thisnick)! - Group settings changes no longer need an `Idempotency-Key`: a group remark, save to Contacts, your display name in a group, mute, pin and clearing the announcement set a value, so repeating one leaves the same result. Any key sent is accepted and ignored. A lost WeChat reply on one of these is reported as a retryable failure instead of `needs_review`. Changes others can see (create, rename, members, leave) still need a key; sending the same request with the same key returns the original operation. This is an intentional breaking change: `GET /v1/accounts/{a}/group-mutations/by-idempotency-key` is removed, along with `groupMutationByKey` in the TypeScript SDK. The app recovers a lost group change by sending it again with the same key. In `wx`, `chats pin`, `chats unpin`, `chats mute`, `chats unmute`, `groups remark`, `groups save-to-contacts`, `groups remove-from-contacts`, `groups my-name` and `groups clear-announcement` no longer take `--idempotency-key`; run the command again to retry.

- [#1053](https://github.com/thisnick/agent-wechat/pull/1053) [`8782223`](https://github.com/thisnick/agent-wechat/commit/878222342210b28d0369a394c8030932e67d31dd) Thanks [@thisnick](https://github.com/thisnick)! - List transfers still waiting for their receiver: `wx transfers list [--direction sent|received]` and `GET /v1/accounts/{a}/transfers` (`read` scope). Each item gives the direction, the deadline and the transfer's request message, which is what `wx messages transfer accept|refuse` takes. The list comes from the official client's transfer table, so it shows transfers still in play, not a history. Message pages now read the saved status of their transfers and red packets with one query per page instead of one per message. `wechat-profile` adds `ProfileReader::transfer_records`, `red_packet_records` and `pending_transfers`.

- [#1040](https://github.com/thisnick/agent-wechat/pull/1040) [`356fb06`](https://github.com/thisnick/agent-wechat/commit/356fb06fca6d9382fec063f50202aab3e7ed48e0) Thanks [@teest114514](https://github.com/teest114514)! - Read contact labels (tags). The daemon now saves a contact's labels where the official Linux client keeps them (the contact's `extra_buffer` field 30, copied from the contact sync) and keeps the account's label list (`contact.db` `contact_label`) up to date from WeChat: once after it starts, when a contact names a label it doesn't have, and on request. `GET /v1/accounts/{account}/contact-labels` lists the labels, `POST /v1/accounts/{account}/contact-labels/refresh` fetches them again, contacts gain a `labels` field, and `wx contacts labels list` and `wx contacts labels refresh` show and fetch them. WeChat doesn't announce label changes made on another device; a refresh picks them up.

  `wechat-protocol` gains `contact_labels` (request builders and reply decoders for listing, creating, renaming and deleting labels and setting a contact's labels, submitted through `NativeClient::contact_rpc_raw`), `read_control` (the strict parsers for read notices from the account's other devices) and `contact_fields` (the DelContact decoder and the mute and pin readers). The read-notice, DelContact and mute/pin parsers moved there from the daemon, which now calls them. Thanks @teest114514 for the first version of the label list request and these parsers.

- [#1037](https://github.com/thisnick/agent-wechat/pull/1037) [`d8a21d3`](https://github.com/thisnick/agent-wechat/commit/d8a21d3e5e2628a88abc368157f20627cf635e4e) Thanks [@teest114514](https://github.com/teest114514)! - Read Moments. `GET /v1/accounts/{account}/moments` lists the feed, or one person's album with `?author=`, newest first, and `?refresh=true` (`wx moments list --refresh`) reads an older page from WeChat again instead of from the profile; `GET .../moments/{id}` reads one post with its likes and comments, and `GET .../moments/{id}/media/{index}/content` returns a photo, video or thumbnail. The CLI has `wx moments list`, `wx moments get` and `wx moments media`. Pages and posts are read from WeChat into the profile's official `sns/sns.db`, and photos and videos into its Moments cache, in the official Linux client's formats, then served from there; a profile without `sns.db` gets one. An album that WeChat ends early, such as one its author limits, ends where WeChat says, and the page's `notice` carries WeChat's footer text. Liking, commenting and posting are not supported yet.

  `wechat-protocol` adds a `moments` module with the post protobufs, the feed, album and single-post requests and replies, `NativeClient` methods for them, and the Moments CDN download. `wechat-profile` adds the `sns` functions that store and read Moments in `sns.db` and the media cache. `wechat-media` adds the `isaac64` keystream.

- [#1039](https://github.com/thisnick/agent-wechat/pull/1039) [`03cb616`](https://github.com/thisnick/agent-wechat/commit/03cb616f5796a7d543d5e066469228fb0151ece4) Thanks [@teest114514](https://github.com/teest114514)! - Accept or send back a WeChat Pay transfer you received: `wx messages transfer accept <MESSAGE_ID>` and `wx messages transfer refuse`, or `POST /v1/accounts/{a}/messages/{id}/transfer/accept` and `/transfer/refuse` (`admin` scope). This moves real money. As the official client does, the daemon checks the transfer is still pending, sends the action once, then checks again and saves the status in the profile. The result's `outcome` is `done`, `refused` (with WeChat's reason, for example no real-name verification for WeChat Pay), `settled` (already settled, nothing sent) or `unknown` (the reply was lost and the transfer still shows pending; check your phone). Running it again is safe because it checks first. Opening red packets isn't supported.

- [#1021](https://github.com/thisnick/agent-wechat/pull/1021) [`536ea2d`](https://github.com/thisnick/agent-wechat/commit/536ea2d5a9c86f51570504c08e7c57a76ce9940d) Thanks [@thisnick](https://github.com/thisnick)! - Add `wechat-hub`, a Rust crate that starts the backend inside another Rust program. `start(options)` opens the data folder, serves the HTTP API on a loopback port and returns the address, the API token, `stopped()` and `shutdown()`. It isn't on crates.io: add it by Git at a release tag. `wx serve` now runs on the same crate, with no change in behavior.

### Patch Changes

- [#1030](https://github.com/thisnick/agent-wechat/pull/1030) [`06f533e`](https://github.com/thisnick/agent-wechat/commit/06f533e22263c126ba5f768e415df79ec5161e65) Thanks [@thisnick](https://github.com/thisnick)! - Stickers in a combined chat history now show in the official WeChat client instead of as blank squares. Each sticker item, including shared stickers (app message subtype 8), now carries the official `<emojiitem>` (the sticker's MD5, type, size, and its URLs and key when known) instead of file-style CDN fields. A sticker without a valid MD5 can no longer be combined (`unsupported_combine_message_type`); the official item always has one.

- [#1032](https://github.com/thisnick/agent-wechat/pull/1032) [`7a42c65`](https://github.com/thisnick/agent-wechat/commit/7a42c65802e0c8580a9cd8ce2194dff6140bbb05) Thanks [@thisnick](https://github.com/thisnick)! - Combining a photo, video or file sent by a WeCom (Enterprise WeChat) user into a chat history no longer fails with `unsupported_combine_message_type`. As the official client does, the daemon downloads the item from WeCom and uploads it to the WeChat CDN before it sends the chat history, so recipients can open it. An item that can no longer be downloaded, or any photo, video or file over 25 MiB (which is not downloaded at all), is sent as a text item (`[Image]`, `[Video]` or `[File]`) and the rest of the history is still sent. When no thumbnail can be made for a photo or video, the item's WeCom thumbnail is used, or it is sent without one. Such a forward needs the `media` scope. Received chat histories whose WeCom items carry only WeCom addresses can now be downloaded too.

- [#1078](https://github.com/thisnick/agent-wechat/pull/1078) [`1ed4e5e`](https://github.com/thisnick/agent-wechat/commit/1ed4e5ed22e71d949746f2ef7414f57e9eef8b11) Thanks [@thisnick](https://github.com/thisnick)! - Renaming a favorites tag to the name it already has no longer deletes it: WeChat deletes a tag renamed to its own name, so `wx favorites tags rename` and `PATCH /v1/accounts/{account}/favorite-tags/{id}` now report such a rename as applied without sending it, as the official client does. A tag created by `wx favorites set --add-tag` is now reported as applied with its new ID instead of `unconfirmed`.

- [#1028](https://github.com/thisnick/agent-wechat/pull/1028) [`eb6d3bb`](https://github.com/thisnick/agent-wechat/commit/eb6d3bb84c38068caf7fae16e9ef2cb1dab84f95) Thanks [@thisnick](https://github.com/thisnick)! - Calls: when FFmpeg can't be started, or its encoder check fails or runs out of time, that result is no longer kept until restart, so the next video call checks again and finds FFmpeg's encoders. Starting FFmpeg also retries for a moment when Linux reports the file busy, which happens right after it is written.

- [#1041](https://github.com/thisnick/agent-wechat/pull/1041) [`8a50787`](https://github.com/thisnick/agent-wechat/commit/8a5078730976c330c023e444404682e88dcfd073) Thanks [@teest114514](https://github.com/teest114514)! - Saved stickers stored as WXGF version 0, most of them in practice, now get previews instead of failing with `wxgf_invalid`. `wechat-media` reads WXGF the way the official client does (container versions 0 to 5) and takes the still from the first frame's colour stream rather than the largest video-like chunk. `inspect_image` checks only the WXGF header, so every WXGF original stored before is still accepted; previews refuse grid-tiled and VVC images with `wxgf_unsupported`. A chat image or sticker download now keeps a WXGF original when its preview can't be made (an unsupported layout or no FFmpeg) and reports no preview, as sticker sends and pack downloads already did, instead of failing the download. New in `wechat-media`: `wxgf_hevc_still`, which returns the first frame as HEVC parameter sets and slices for a platform decoder. New in `wechat-protocol`: `CustomStickerMetadata::sources()`, which reads a Saved sticker's encrypted and external download sources. Sticker downloads also accept hosts under `.weixin.qq.com` and `.qlogo.cn`.

- [#1080](https://github.com/thisnick/agent-wechat/pull/1080) [`411f863`](https://github.com/thisnick/agent-wechat/commit/411f8632b6ea9fcd3ffd99acc220ff4d13ddfaf0) Thanks [@thisnick](https://github.com/thisnick)! - Renew a lapsed session instead of signing out. When WeChat rejects the session with `-13`, the daemon now asks once for a new session with the saved credentials before it signs out locally. WeChat refuses the renewal after another device has taken the account over, and the daemon then signs out as before; it still never starts a login on its own. The `account.connection` sign-out event gains a `renewal` field with the outcome and WeChat's code, and a successful renewal is recorded as `account.connection` with `state: "renewed"`.

- [#1061](https://github.com/thisnick/agent-wechat/pull/1061) [`7f2385f`](https://github.com/thisnick/agent-wechat/commit/7f2385f3c02fe3fe8585cc95592f388239cce343) Thanks [@thisnick](https://github.com/thisnick)! - Contact and group search (`wx contacts find`, `wx groups find`, and `search` on `GET /v1/accounts/{account}/contacts` and `/groups`) now also matches pinyin, as the official client's search does: `hg` or `haogang` finds 昊罡. It uses the pinyin WeChat's server stores for each name and remark, ignoring case and spaces, and derives it only for a name that has none. Contacts also match their label names and description, and groups match both their name and your remark for them. Nothing is stored and the profile is not changed; only what a search reads is wider.

- [#1053](https://github.com/thisnick/agent-wechat/pull/1053) [`b1b31b9`](https://github.com/thisnick/agent-wechat/commit/b1b31b993bc2f68a365e250b3e06820c054e76f1) Thanks [@thisnick](https://github.com/thisnick)! - A refused transfer accept or refuse now says why in `refusal`: `real_name_required` when the account hasn't completed real-name verification for WeChat Pay (the refusal seen in live testing), or `other`. WeChat's own message stays in `errorMessage`.

## 4.0.0

### Major Changes

- [#905](https://github.com/thisnick/agent-wechat/pull/905) [`307a32a`](https://github.com/thisnick/agent-wechat/commit/307a32a6263db6391a0824b2ef00cd0661a99fbb) Thanks [@thisnick](https://github.com/thisnick)! - Remove nine HTTP routes that duplicated another route and that `wx`, the SDK and the desktop app never called. Use the route on the right instead:

  | Removed                                                    | Use                                                                                           |
  | ---------------------------------------------------------- | --------------------------------------------------------------------------------------------- |
  | `GET`, `POST /v1/access-tokens`                            | `GET`, `POST /v1/tokens`                                                                      |
  | `DELETE /v1/access-tokens/{id}`                            | `DELETE /v1/tokens/{id}`                                                                      |
  | `GET /v1/accounts/{account}/event-log`                     | `GET /v1/accounts/{account}/events`                                                           |
  | `POST /v1/accounts/{account}/login-attempts`               | `POST /v1/accounts/{account}/auth/login`                                                      |
  | `GET`, `DELETE /v1/accounts/{account}/login-attempts/{id}` | `GET`, `DELETE /v1/accounts/{account}/operations/{id}`                                        |
  | `POST /v1/accounts/{account}/login-attempts/{id}/cancel`   | `DELETE /v1/accounts/{account}/operations/{id}` (the method changes; there is no `POST` form) |
  | `GET /v1/accounts/{account}/login-attempts/{id}/qr`        | `GET /v1/accounts/{account}/operations/{id}/qr`                                               |

  Request bodies and responses are unchanged. A client that used a removed route now gets `404`.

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

- [#1000](https://github.com/thisnick/agent-wechat/pull/1000) [`68b0890`](https://github.com/thisnick/agent-wechat/commit/68b0890f32403141e423e37f7f9831cbe83eb515) Thanks [@thisnick](https://github.com/thisnick)! - Pats (拍一拍) are received, shown, sent and recalled. A received pat, in a direct chat or a group, is stored the way the official client stores it, as a type 49 subtype 62 line, and no longer skipped. Reads give its sentence filled in with current names and a `summary` of kind `pat` (`fromId`, `pattedId`, `targetsSelf`, `template`, `suffix`); a group pat has no `senderId`. A pat never counts as unread and raises no desktop notification. Send one with `POST /sends` `{"kind": "pat", "threadId", "userId", "referenceMessageId"?}` or `wx messages send CHAT --pat USER [--pat-message MESSAGE]`; your own pat is stored from WeChat's reply. Recall your own pat within 120 seconds with the usual recall route. A recalled pat's row is deleted, as in the official client, and its `message.recalled` event says `removed: true`. The desktop app shows pats as centred grey lines, with "Pat" on a member's avatar menu and "Recall" on your own pat for two minutes. OpenClaw keeps pats in history but never starts a turn for one.

- [#994](https://github.com/thisnick/agent-wechat/pull/994) [`c1ff5f0`](https://github.com/thisnick/agent-wechat/commit/c1ff5f0272e36335ebc16d405b81e5e86d9cc5db) Thanks [@thisnick](https://github.com/thisnick)! - A received file now replaces its upload notice in place, as the official client does, instead of showing as a second message. While the sender uploads, the notice reads `[File uploading] name` with `summary.size`, the chat list shows `[File] name`, and asking for its attachment returns `file_upload_pending` (409). When the file arrives, the same message ID becomes the file, the chat keeps its place and unread count, and the daemon emits `message.updated` with `change: "file_upload_completed"`. A notice whose file arrived first, or in the same sync, or that is delivered again after its file, is dropped; when the file was already saved or was recalled first, the notice is deleted and announced with `change: "file_upload_removed"`; a file that names a message that isn't a notice is skipped with its raw bytes kept; a recall aimed at the replaced notice within 300 seconds reaches the file. Only new messages are reconciled: notices already saved stay as they are.

  The client shows a file still uploading as a file card marked "Uploading…" with no actions, which turns into the normal file card. `wx messages list` prints the notice's size. OpenClaw never starts a turn for the notice and takes in the completed file as one incoming file.

  `wechat-profile` gains `apply_file_upload_completion` with `FileUploadCompletion`, which overwrites an upload-notice row with its file, and `apply_file_upload_notice_removal`.

### Patch Changes

- [#993](https://github.com/thisnick/agent-wechat/pull/993) [`7f88ff5`](https://github.com/thisnick/agent-wechat/commit/7f88ff5c57f5f42c98431774140e2bbc83c6e5c2) Thanks [@thisnick](https://github.com/thisnick)! - OpenClaw now gives the model a shared sticker (app message subtype 8) as an image, as it does for an ordinary sticker, instead of "[Unsupported WeChat app message subtype 8]"; `wechat_history` lists it as a sticker. The other upload-notice form (131), Relative Card records (2002) and the other transfer form (2011) never start a turn and are left out of group context, like upload notices, transfers and red packets already. `wx messages list` prints `[File]`, `[Sticker]`, `[Chat History]`, `[Mini Program]` or `[Channels]` for an app message with no text, instead of `[Shared content]`.

- [#952](https://github.com/thisnick/agent-wechat/pull/952) [`a4f8890`](https://github.com/thisnick/agent-wechat/commit/a4f8890025885e4cd0bef8d7b2f80cd21bcc855c) Thanks [@thisnick](https://github.com/thisnick)! - Fix a call that ends as soon as it is placed, for example when the other side declines at once, sometimes reporting `uncertain` before `ended`. The client shows `uncertain` as a call whose outcome is unknown.

- [#980](https://github.com/thisnick/agent-wechat/pull/980) [`75b52d4`](https://github.com/thisnick/agent-wechat/commit/75b52d40a24bb4c2c5c1d529d00d2199c817d655) Thanks [@thisnick](https://github.com/thisnick)! - Ring for as long as the official WeChat clients do, and end an unanswered call the way they do (#969). An incoming direct call now stays answerable for 58 seconds from when it arrives (a conference invitation for 45), instead of 30 seconds from when it was sent, and an invitation sent more than 60 seconds ago is ignored. When nobody answers in time, the daemon now tells WeChat that it stopped ringing, as the official clients do, instead of dropping the call silently. An outgoing call that nobody answers within 60 seconds is now cancelled as unanswered rather than as hung up, and those 60 seconds now count from when the Invite is submitted, as in the official clients, instead of from WeChat's reply to it.

- [#973](https://github.com/thisnick/agent-wechat/pull/973) [`d50eb70`](https://github.com/thisnick/agent-wechat/commit/d50eb70b1907904a2239d2414a52d31d11ea168e) Thanks [@thisnick](https://github.com/thisnick)! - `wx calls session wait --state offered` now matches an incoming call, which arrives as a `call.offered` event. In a conference, `--control-kind` with `--control-value` now also matches a member's microphone or camera in `participant.updated`; `--control-kind` alone still matches only a direct call's `call.control`, as the help now says. A `wait` request with an unknown state, status, membership or control kind is now refused instead of never matching.

  `wx calls session hangup` now prints the call's state beside `Ended`, so a cancel the service has not confirmed yet reads `Ended: No` with `State: uncertain`. The JSON output gains a `state` field.

  The help for `wait` and `--after` now says that, without `--after` or `--call-id`, events of earlier calls in the session match too.

- [#972](https://github.com/thisnick/agent-wechat/pull/972) [`13372e5`](https://github.com/thisnick/agent-wechat/commit/13372e59f781e1d88d7d9872badd9f2b8f98aabf) Thanks [@thisnick](https://github.com/thisnick)! - Report more API errors with their own code and a matching HTTP status instead of `500 operation_failed` (#965). Each of these is returned directly to the request that caused it:

  - `503 service_stopping`: a group change, contact change, recall, forward or retry of a finished upload sent while the daemon is shutting down. Nothing was admitted; send it again once the daemon is back.
  - `503 session_superseded` and `503 push_session_superseded`: the account's sign-in or connection changed while a live WeChat read ran (contact lookup and search, group member lookup, the sticker pack feed and pack contents). The same request can be sent again.
  - `503 authorization_generation_changed`, `409 media_disconnected` and `409 completed_upload_retry_not_admitted`: answers to `POST /jobs/{id}/retry-completed-upload` when the sign-in changed during the retry, the account is disconnected, or the job cannot reuse its finished upload.
  - `409 read_notification_boundary_unavailable`: marking a chat read when it has no saved message with a server ID to mark read through.
  - `409 media_voice_length_missing` and `409 media_server_id_missing`: listing or downloading a voice note whose message lacks its length or server ID.
  - `502 sticker_pack_list_rejected` and `502 sticker_pack_captions_rejected`: WeChat refused the sticker pack feed or a pack's captions.
  - `404 sticker_pack_item_not_found`: an added-pack sticker's bytes asked for after the item left the official profile's pack.
  - `409 profile_format_key_required`: finding an official profile when the daemon was started without a profile format key.

  The SDK marks 4xx errors as not retryable, and `wx` exits with 9 instead of 3 for them. Codes that still mean an internal failure keep `500 operation_failed`.

- [#1004](https://github.com/thisnick/agent-wechat/pull/1004) [`aba33f7`](https://github.com/thisnick/agent-wechat/commit/aba33f7c4534813d78181cad9c2229db22c1bff3) Thanks [@thisnick](https://github.com/thisnick)! - Start-up recovery, hourly clean-up and media listings no longer take the local database's write lock when they have nothing to change (#988). Recovering interrupted sends, media jobs and calls, retrying held sync batches, removing a saved note and each step of sidecar retention now check for matching rows first, and listing media refreshes an attachment's idle clock only when it is a day old. The received-media worker no longer takes the account lock every second: it first checks, without the lock, that an automatic download is queued and that the account is connected and can start transfers, so an idle or disconnected account's worker takes no lock.

- [#981](https://github.com/thisnick/agent-wechat/pull/981) [`345db4a`](https://github.com/thisnick/agent-wechat/commit/345db4a230b7a11b079c6e316c2fa3b82a18ae6a) Thanks [@thisnick](https://github.com/thisnick)! - An idle signed-in account reads its local database less often (#979). Each pass of the account's worker no longer looks up the account in the registry once more before every sidecar read, the daemon keeps a copy of its registered accounts in memory and checks or looks up an account there instead of querying the registry, a sidecar connection already in use is not asked for its schema version again on every read, and one check of the saved login against the profile reads the login, the profile's location and the key file once each: an idle pass now runs 43 database statements instead of 217. Accounts added to or removed from `registry.sqlite` by hand while the daemon runs are not seen until it restarts; editing that file while the daemon runs is not supported.

- [#981](https://github.com/thisnick/agent-wechat/pull/981) [`a0c81b2`](https://github.com/thisnick/agent-wechat/commit/a0c81b2365dca5dfe4d67d781d6a6f776f5b939f) Thanks [@thisnick](https://github.com/thisnick)! - Receiving messages writes to the local database less often (#979). A received text's event and the record that it was applied are now saved together, a batch's live or catch-up label is saved with the batch, and the mark that catch-up has finished is not saved again once set: one received text now takes 7 write transactions instead of 10, and 10 texts 25 instead of 37. Saving the batch label with the batch also means a batch whose label could not be saved after it was staged (for example when the daemon stopped in between) is no longer treated as catch-up when it is applied after a restart.

- [#911](https://github.com/thisnick/agent-wechat/pull/911) [`e7c74cf`](https://github.com/thisnick/agent-wechat/commit/e7c74cff9868ab7d7f742c867e22a9aac4a11bb1) Thanks [@thisnick](https://github.com/thisnick)! - Fix combine-and-forward (`49/19`) record serialization when forwarding Channels posts or other CDATA-bearing messages, and migrate outgoing/profile XML builders to `quick-xml::Writer`.

  - Encode `<recorditem>` in `wechat-protocol::forward::combine_record_xml` as XML-escaped PCDATA instead of CDATA, and re-serialize preserved child fragments (`<finderFeed>`, `<finderLive>`, `<emojiitem>`, `<appbranditem>`, `<weappinfo>`, `<musicShareItem>`) and nested `<recordinfo>` subtrees without inner CDATA sections so WeChat's server no longer re-indents split CDATA joins and truncates Channels cards or subsequent messages.
  - Migrate hand-rolled XML builders across `wechat-protocol` (`forward`, `quote_send`, `media_send`, `contact_card`), `wechat-core` (`quote_send`, `mention_send`, `sticker_send`, `payments`, `forwards`, `big_xml`), and `wechat-profile` (`recalls`) to `quick-xml::Writer`.

- [#918](https://github.com/thisnick/agent-wechat/pull/918) [`6299b35`](https://github.com/thisnick/agent-wechat/commit/6299b3506e4457f21e1f691be664410a461655ec) Thanks [@thisnick](https://github.com/thisnick)! - Say why a sync batch is still held (#915). `wx store recover-projection`, and the `projection` part of a `wx sync` result, now include `heldBatches`: the batches that run tried and left held, up to 20, each with its `batchId`, `stream` (`message` or `contact`), `blockedCommandCount`, `truncated`, and up to 50 `commands` with the same fields a `projection.blocked` event carries (`commandId`, `reason`, and `errorCode` when the error is an identifier-shaped code). Before, the reason was reported only once, in a `projection.blocked` event, and was lost once the event log trimmed it.

  `wx store recover-projection` retries batches blocked earlier, so it lists those too; `wx sync` lists only batches it blocked itself. Only the first 20 held batches are listed; `pendingBatches` still counts them all. A `projection.blocked` event for the contact stream now includes `errorCode` too.

- [#961](https://github.com/thisnick/agent-wechat/pull/961) [`05aa5b8`](https://github.com/thisnick/agent-wechat/commit/05aa5b8ca2e102f8704231fb656ae6ff72e4fad4) Thanks [@thisnick](https://github.com/thisnick)! - Let other work on an account go ahead while an image is uploading (#941). An image send used to keep the account locked for its whole CDN upload and while it read the upload back, so other sends and changes on the same account waited behind a slow upload. Image sends now release the account while the bytes move, as file and video sends already did.

  After each of those transfers the daemon checks that the account's login is unchanged, as it does for files and videos. If the account's credentials changed during the upload or readback, the job stops before sending the message, with state `needs_review` and error `media_authorization_changed`, and keeps the uploaded copies' details for review. A logout during either transfer also stops the job before it sends, as before.

- [#931](https://github.com/thisnick/agent-wechat/pull/931) [`92987aa`](https://github.com/thisnick/agent-wechat/commit/92987aa5a490a075d3c1a1aae5db3d5b79574eff) Thanks [@thisnick](https://github.com/thisnick)! - Send files over 25 MiB faster by no longer downloading the whole file again before the message is sent (#894). After a large upload the daemon used to download every byte back and compare its SHA-256, which on a slow download path added a third or more to the send. It now makes one request for the first 512 KiB, checks that the server reports the uploaded total size and MD5, and compares the decrypted bytes with the start of the source file. The official client sends the message without reading the upload back at all.

  For these sends the job's `result.verifiedSha256` is now an empty list and `result.uploadReadbackScope` is `first_range`; `result.uploadReadbackVerified` is still `true`. Files of 25 MiB or less, images and videos are checked as before. The `wechat-protocol` crate gains `CdnClient::download_first_range_async`.

- [#953](https://github.com/thisnick/agent-wechat/pull/953) [`6301a4f`](https://github.com/thisnick/agent-wechat/commit/6301a4f120fd5a8a5d67f56b8e9f9b939847be42) Thanks [@thisnick](https://github.com/thisnick)! - Check sticker and preparation IDs the same way on the Saved sticker, sticker download and sticker preparation routes. A malformed ID now gets `400` before any lookup, as `PATCH` and `DELETE /v1/accounts/{account}/custom-stickers/{id}` already did:

  | Request                                                                                                            | Before                                                                                    | Now                      |
  | ------------------------------------------------------------------------------------------------------------------ | ----------------------------------------------------------------------------------------- | ------------------------ |
  | `GET /v1/accounts/{account}/custom-stickers/{id}` with an `id` that is not 32 hexadecimal characters               | `404 custom_sticker_not_found`                                                            | `400 invalid_sticker_id` |
  | `POST /v1/accounts/{account}/sticker-downloads` with only a malformed `stickerId`                                  | `404 custom_sticker_not_found`                                                            | `400 invalid_sticker_id` |
  | `GET /v1/accounts/{account}/sticker-preparations/{id}` with an `id` over 100 characters or with control characters | `404 not_found`                                                                           | `400 invalid_request`    |
  | `POST /v1/accounts/{account}/custom-stickers` with such a `preparationId`                                          | `404 not_found`, or the admission error (for example `409 auth_required`) when signed out | `400 invalid_request`    |

  Sticker IDs in uppercase hexadecimal now name the same sticker as their lowercase form on these routes too: `GET .../custom-stickers/{id}` and a Saved `sticker-downloads` request find the item instead of returning `404`, and an uppercase `afterId` in `PATCH .../custom-stickers/{id}` is matched like a lowercase one. Requests that use the IDs the daemon returns are unchanged. A retry that spans the upgrade, reuses its idempotency key and sends an uppercase `stickerId` in a pack `sticker-downloads` request or an uppercase `afterId` gets `409 idempotency_conflict`, because the ID is now lowercased before the request is recorded.

- [#973](https://github.com/thisnick/agent-wechat/pull/973) [`ff52dee`](https://github.com/thisnick/agent-wechat/commit/ff52dee58a700c04c7c949a2a3a0628530476936) Thanks [@thisnick](https://github.com/thisnick)! - Two requests now report the right error (#971):

  - A signed-out account gets `409 auth_required` from the sticker actions, as it does from other sends: sending a sticker, downloading a sticker pack, adding, moving or removing a custom sticker, adding or removing a sticker pack, and starting a sticker sync, which returned `500 operation_failed`. Downloading a custom sticker or a pack preview whose bytes aren't cached yet also returns `409 auth_required` instead of starting a download that failed later; cached bytes still complete without a sign-in.
  - Marking a chat read (`POST /threads/{thread}/read-state`) for a chat the account doesn't have returns `404 not_found`, as `GET /threads/{id}` does. A chat that exists but has no saved message with a server ID still returns `409 read_notification_boundary_unavailable`.

## 4.0.0-beta.2

## 4.0.0-beta.1

### Minor Changes

- [#996](https://github.com/thisnick/agent-wechat/pull/996) [`576aa67`](https://github.com/thisnick/agent-wechat/commit/576aa67250c5cf83b3cb7c46eafd6d607350aba5) Thanks [@thisnick](https://github.com/thisnick)! - Read Group Notes (接龙, `49/53`) and Channels contact cards (`49/50`) (#399). A Group Note's `body` is its whole text as the sender wrote it, and its `summary` is `{kind: "group_note", noteId, title, format, extra, authorId, entries}` with up to 200 entries, each with its sender, text and time; a note whose data can't be read keeps its `body` and has no `summary`. A Channels card's `summary` is a `contact_card` with `cardKind: "channels"`, its nickname, account name, verification line and verified mark, and `GET /messages/{id}/card-avatar` serves its avatar. `wx messages show` lists a note's entries, and OpenClaw passes both to the model as text. The simulator's `receive_media` control takes `group_note`, `group_note_joined` and `channels_card`.

- [#997](https://github.com/thisnick/agent-wechat/pull/997) [`5b998a2`](https://github.com/thisnick/agent-wechat/commit/5b998a20b587814445cb14eb04e0dbf1bd53a478) Thanks [@thisnick](https://github.com/thisnick)! - Send Group Notes (接龙) (#399). `POST /v1/accounts/{a}/sends` takes `kind: "group_note"` with `threadId`, `text` and either `title` (plus optional `format` and `extra`) to start a note, or `joinMessageId` to add your entry to one. A join builds on the newest copy of that note in the chat and keeps every earlier entry as written. The daemon builds the note as the official client does and sends it as one app message; the sender gets no echo, so its own copy is stored from the reply. An uncertain outcome stops at `needs_review` and is never retried. Text containing `]]>` is refused. `wx messages send` gains `--group-note-title`, `--group-note-format`, `--group-note-extra` and `--group-note-join`, used with `--text`, and the shared client gains `sendGroupNote`. Account capabilities report `groupNoteSend`.

- [#1009](https://github.com/thisnick/agent-wechat/pull/1009) [`170646c`](https://github.com/thisnick/agent-wechat/commit/170646c72e055155d585e0d56f10b8a95934a416) Thanks [@thisnick](https://github.com/thisnick)! - Rename `wx jobs` to `wx media-jobs` and `wx operations` to `wx account-operations`, so each name says which IDs it takes. The daemon now serves the same routes at `/v1/accounts/{account}/media-jobs/{id}` (with `cancel`, `retry` and `retry-completed-upload`) and `/v1/accounts/{account}/account-operations/{id}` (with `qr`). The old command names and the old `/jobs` and `/operations` paths keep working, with no planned removal. The CLI and the TypeScript SDK, and so the desktop app, the client UI and OpenClaw, now call the new paths; with a daemon from before the rename they fall back to the old paths. Giving a job ID (`job_…`) to `wx account-operations`, or another ID to `wx media-jobs`, now fails with a pointer to the right command. `wx account-operations retry` and `wx auth attempts retry` are removed, because an operation is never retried: run the original command again with the same idempotency key. `wx messages voice` help now lists `retry`, which it already accepted.

- [#1000](https://github.com/thisnick/agent-wechat/pull/1000) [`68b0890`](https://github.com/thisnick/agent-wechat/commit/68b0890f32403141e423e37f7f9831cbe83eb515) Thanks [@thisnick](https://github.com/thisnick)! - Pats (拍一拍) are received, shown, sent and recalled. A received pat, in a direct chat or a group, is stored the way the official client stores it, as a type 49 subtype 62 line, and no longer skipped. Reads give its sentence filled in with current names and a `summary` of kind `pat` (`fromId`, `pattedId`, `targetsSelf`, `template`, `suffix`); a group pat has no `senderId`. A pat never counts as unread and raises no desktop notification. Send one with `POST /sends` `{"kind": "pat", "threadId", "userId", "referenceMessageId"?}` or `wx messages send CHAT --pat USER [--pat-message MESSAGE]`; your own pat is stored from WeChat's reply. Recall your own pat within 120 seconds with the usual recall route. A recalled pat's row is deleted, as in the official client, and its `message.recalled` event says `removed: true`. The desktop app shows pats as centred grey lines, with "Pat" on a member's avatar menu and "Recall" on your own pat for two minutes. OpenClaw keeps pats in history but never starts a turn for one.

- [#994](https://github.com/thisnick/agent-wechat/pull/994) [`c1ff5f0`](https://github.com/thisnick/agent-wechat/commit/c1ff5f0272e36335ebc16d405b81e5e86d9cc5db) Thanks [@thisnick](https://github.com/thisnick)! - A received file now replaces its upload notice in place, as the official client does, instead of showing as a second message. While the sender uploads, the notice reads `[File uploading] name` with `summary.size`, the chat list shows `[File] name`, and asking for its attachment returns `file_upload_pending` (409). When the file arrives, the same message ID becomes the file, the chat keeps its place and unread count, and the daemon emits `message.updated` with `change: "file_upload_completed"`. A notice whose file arrived first, or in the same sync, or that is delivered again after its file, is dropped; when the file was already saved or was recalled first, the notice is deleted and announced with `change: "file_upload_removed"`; a file that names a message that isn't a notice is skipped with its raw bytes kept; a recall aimed at the replaced notice within 300 seconds reaches the file. Only new messages are reconciled: notices already saved stay as they are.

  The client shows a file still uploading as a file card marked "Uploading…" with no actions, which turns into the normal file card. `wx messages list` prints the notice's size. OpenClaw never starts a turn for the notice and takes in the completed file as one incoming file.

  `wechat-profile` gains `apply_file_upload_completion` with `FileUploadCompletion`, which overwrites an upload-notice row with its file, and `apply_file_upload_notice_removal`.

### Patch Changes

- [#993](https://github.com/thisnick/agent-wechat/pull/993) [`7f88ff5`](https://github.com/thisnick/agent-wechat/commit/7f88ff5c57f5f42c98431774140e2bbc83c6e5c2) Thanks [@thisnick](https://github.com/thisnick)! - OpenClaw now gives the model a shared sticker (app message subtype 8) as an image, as it does for an ordinary sticker, instead of "[Unsupported WeChat app message subtype 8]"; `wechat_history` lists it as a sticker. The other upload-notice form (131), Relative Card records (2002) and the other transfer form (2011) never start a turn and are left out of group context, like upload notices, transfers and red packets already. `wx messages list` prints `[File]`, `[Sticker]`, `[Chat History]`, `[Mini Program]` or `[Channels]` for an app message with no text, instead of `[Shared content]`.

- [#1004](https://github.com/thisnick/agent-wechat/pull/1004) [`aba33f7`](https://github.com/thisnick/agent-wechat/commit/aba33f7c4534813d78181cad9c2229db22c1bff3) Thanks [@thisnick](https://github.com/thisnick)! - Start-up recovery, hourly clean-up and media listings no longer take the local database's write lock when they have nothing to change (#988). Recovering interrupted sends, media jobs and calls, retrying held sync batches, removing a saved note and each step of sidecar retention now check for matching rows first, and listing media refreshes an attachment's idle clock only when it is a day old. The received-media worker no longer takes the account lock every second: it first checks, without the lock, that an automatic download is queued and that the account is connected and can start transfers, so an idle or disconnected account's worker takes no lock.

## 4.0.0-beta.0

### Major Changes

- [#905](https://github.com/thisnick/agent-wechat/pull/905) [`307a32a`](https://github.com/thisnick/agent-wechat/commit/307a32a6263db6391a0824b2ef00cd0661a99fbb) Thanks [@thisnick](https://github.com/thisnick)! - Remove nine HTTP routes that duplicated another route and that `wx`, the SDK and the desktop app never called. Use the route on the right instead:

  | Removed                                                    | Use                                                                                           |
  | ---------------------------------------------------------- | --------------------------------------------------------------------------------------------- |
  | `GET`, `POST /v1/access-tokens`                            | `GET`, `POST /v1/tokens`                                                                      |
  | `DELETE /v1/access-tokens/{id}`                            | `DELETE /v1/tokens/{id}`                                                                      |
  | `GET /v1/accounts/{account}/event-log`                     | `GET /v1/accounts/{account}/events`                                                           |
  | `POST /v1/accounts/{account}/login-attempts`               | `POST /v1/accounts/{account}/auth/login`                                                      |
  | `GET`, `DELETE /v1/accounts/{account}/login-attempts/{id}` | `GET`, `DELETE /v1/accounts/{account}/operations/{id}`                                        |
  | `POST /v1/accounts/{account}/login-attempts/{id}/cancel`   | `DELETE /v1/accounts/{account}/operations/{id}` (the method changes; there is no `POST` form) |
  | `GET /v1/accounts/{account}/login-attempts/{id}/qr`        | `GET /v1/accounts/{account}/operations/{id}/qr`                                               |

  Request bodies and responses are unchanged. A client that used a removed route now gets `404`.

### Minor Changes

- [#943](https://github.com/thisnick/agent-wechat/pull/943) [`2f80e18`](https://github.com/thisnick/agent-wechat/commit/2f80e18e696f1c9524199a718d86c7236976214a) Thanks [@thisnick](https://github.com/thisnick)! - Download the images, videos and files inside a forwarded chat history (#828). Each item that carries one has its own media routes: `GET /v1/accounts/{account}/messages/{id}/items/{itemId}/media` lists its copies and `POST …/items/{itemId}/media-transfers` downloads one, using the item IDs from the message's `chatHistory`. Media assets of an item carry `itemId`. The CDN file types follow the official client: an image's original asks for file type 1 and, when the CDN answers -5103017, once more for 2, kept as the standard copy; a thumbnail asks for its `thumbfiletype` when that is 1–3 (else 1), then 3; a video 4; a file 5 up to 25 MiB and 7 above. The copies are kept in the daemon's media files only (`officialWriteback: unsupported`) and are not downloaded automatically.

  `GET /v1/accounts/{account}/messages/{id}/media` on a forwarded chat history now answers 409 `chat_history_item_required` instead of `unsupported_application_media`. `wx messages media` takes `--item <ID>`; without it, a chat history's message lists the items to choose from. The SDK adds `chatHistoryItemMedia` and `transferChatHistoryItemMedia`.

- [#943](https://github.com/thisnick/agent-wechat/pull/943) [`5e9989d`](https://github.com/thisnick/agent-wechat/commit/5e9989d6079bda7ddc9ae07a4bdfae5a1599b8ff) Thanks [@thisnick](https://github.com/thisnick)! - Show the messages inside a forwarded chat history as items (#828). A Combine and Forward message (`49/19`, or an expanded `49/40` stub) now carries `chatHistory`: its title, a `truncated` flag, and one item per forwarded message with an `id`, `kind`, `dataType`, sender name and ID, send time, title, text, file extension, advertised size, video length, link URL, and the items of a nested history. An item's ID is its position at each level joined by underscores, as the official client numbers them (`3_0` is the first message of the history nested as item `3`) and stays the same for the message. `wx messages get` prints the items as a tree with their IDs.

  The message's `body` text now labels items that have no text: `[Image]`, `[Video]`, `[File] report.pdf`, `[Sticker]` and so on instead of `[media]`, and a file shows its name after `[File]`.

- [#921](https://github.com/thisnick/agent-wechat/pull/921) [`a0095b4`](https://github.com/thisnick/agent-wechat/commit/a0095b45b84fbc5ffc1efbc921690a1876cb81b5) Thanks [@thisnick](https://github.com/thisnick)! - Add multi-select message download across the native daemon, HTTP API, `wx` CLI, shared SDK, Tauri desktop app, and client UI.

  - Daemon & HTTP API: add ephemeral `/v1/accounts/{account}/downloads/preview`, `/downloads`, `/downloads/{id}`, and `/downloads/{id}/content` routes (with `capabilities.messageDownload: true`) that keep zero state in `control.sqlite`, default to `original` quality with automatic fallback to the best available copy, stream single-item selections as raw files, and stream multi-item selections as ZIP archives (`messages.txt`, `manifest.json`, and numbered media files) in constant memory.
  - CLI: add `wx messages download` (`--dry-run`, `--standard`, `--cached-only`, `--format zip|dir`, `--output`, `--detach`, `--wait`) and `wx messages downloads <get|save|cancel>`.
  - Desktop & Client UI: generalize multi-select to allow selecting downloadable messages including voice notes and WeCom cards, add a Download button and Preview/Progress dialog (showing estimated or unknown sizes, original-file toggle ON by default, and automatic fallback notices), and stream ready downloads directly from the desktop hub to disk without buffering bytes in WebView memory.

### Patch Changes

- [#952](https://github.com/thisnick/agent-wechat/pull/952) [`a4f8890`](https://github.com/thisnick/agent-wechat/commit/a4f8890025885e4cd0bef8d7b2f80cd21bcc855c) Thanks [@thisnick](https://github.com/thisnick)! - Fix a call that ends as soon as it is placed, for example when the other side declines at once, sometimes reporting `uncertain` before `ended`. The client shows `uncertain` as a call whose outcome is unknown.

- [#980](https://github.com/thisnick/agent-wechat/pull/980) [`75b52d4`](https://github.com/thisnick/agent-wechat/commit/75b52d40a24bb4c2c5c1d529d00d2199c817d655) Thanks [@thisnick](https://github.com/thisnick)! - Ring for as long as the official WeChat clients do, and end an unanswered call the way they do (#969). An incoming direct call now stays answerable for 58 seconds from when it arrives (a conference invitation for 45), instead of 30 seconds from when it was sent, and an invitation sent more than 60 seconds ago is ignored. When nobody answers in time, the daemon now tells WeChat that it stopped ringing, as the official clients do, instead of dropping the call silently. An outgoing call that nobody answers within 60 seconds is now cancelled as unanswered rather than as hung up, and those 60 seconds now count from when the Invite is submitted, as in the official clients, instead of from WeChat's reply to it.

- [#973](https://github.com/thisnick/agent-wechat/pull/973) [`d50eb70`](https://github.com/thisnick/agent-wechat/commit/d50eb70b1907904a2239d2414a52d31d11ea168e) Thanks [@thisnick](https://github.com/thisnick)! - `wx calls session wait --state offered` now matches an incoming call, which arrives as a `call.offered` event. In a conference, `--control-kind` with `--control-value` now also matches a member's microphone or camera in `participant.updated`; `--control-kind` alone still matches only a direct call's `call.control`, as the help now says. A `wait` request with an unknown state, status, membership or control kind is now refused instead of never matching.

  `wx calls session hangup` now prints the call's state beside `Ended`, so a cancel the service has not confirmed yet reads `Ended: No` with `State: uncertain`. The JSON output gains a `state` field.

  The help for `wait` and `--after` now says that, without `--after` or `--call-id`, events of earlier calls in the session match too.

- [#972](https://github.com/thisnick/agent-wechat/pull/972) [`13372e5`](https://github.com/thisnick/agent-wechat/commit/13372e59f781e1d88d7d9872badd9f2b8f98aabf) Thanks [@thisnick](https://github.com/thisnick)! - Report more API errors with their own code and a matching HTTP status instead of `500 operation_failed` (#965). Each of these is returned directly to the request that caused it:

  - `503 service_stopping`: a group change, contact change, recall, forward or retry of a finished upload sent while the daemon is shutting down. Nothing was admitted; send it again once the daemon is back.
  - `503 session_superseded` and `503 push_session_superseded`: the account's sign-in or connection changed while a live WeChat read ran (contact lookup and search, group member lookup, the sticker pack feed and pack contents). The same request can be sent again.
  - `503 authorization_generation_changed`, `409 media_disconnected` and `409 completed_upload_retry_not_admitted`: answers to `POST /jobs/{id}/retry-completed-upload` when the sign-in changed during the retry, the account is disconnected, or the job cannot reuse its finished upload.
  - `409 read_notification_boundary_unavailable`: marking a chat read when it has no saved message with a server ID to mark read through.
  - `409 media_voice_length_missing` and `409 media_server_id_missing`: listing or downloading a voice note whose message lacks its length or server ID.
  - `502 sticker_pack_list_rejected` and `502 sticker_pack_captions_rejected`: WeChat refused the sticker pack feed or a pack's captions.
  - `404 sticker_pack_item_not_found`: an added-pack sticker's bytes asked for after the item left the official profile's pack.
  - `409 profile_format_key_required`: finding an official profile when the daemon was started without a profile format key.

  The SDK marks 4xx errors as not retryable, and `wx` exits with 9 instead of 3 for them. Codes that still mean an internal failure keep `500 operation_failed`.

- [#981](https://github.com/thisnick/agent-wechat/pull/981) [`345db4a`](https://github.com/thisnick/agent-wechat/commit/345db4a230b7a11b079c6e316c2fa3b82a18ae6a) Thanks [@thisnick](https://github.com/thisnick)! - An idle signed-in account reads its local database less often (#979). Each pass of the account's worker no longer looks up the account in the registry once more before every sidecar read, the daemon keeps a copy of its registered accounts in memory and checks or looks up an account there instead of querying the registry, a sidecar connection already in use is not asked for its schema version again on every read, and one check of the saved login against the profile reads the login, the profile's location and the key file once each: an idle pass now runs 43 database statements instead of 217. Accounts added to or removed from `registry.sqlite` by hand while the daemon runs are not seen until it restarts; editing that file while the daemon runs is not supported.

- [#981](https://github.com/thisnick/agent-wechat/pull/981) [`a0c81b2`](https://github.com/thisnick/agent-wechat/commit/a0c81b2365dca5dfe4d67d781d6a6f776f5b939f) Thanks [@thisnick](https://github.com/thisnick)! - Receiving messages writes to the local database less often (#979). A received text's event and the record that it was applied are now saved together, a batch's live or catch-up label is saved with the batch, and the mark that catch-up has finished is not saved again once set: one received text now takes 7 write transactions instead of 10, and 10 texts 25 instead of 37. Saving the batch label with the batch also means a batch whose label could not be saved after it was staged (for example when the daemon stopped in between) is no longer treated as catch-up when it is applied after a restart.

- [#911](https://github.com/thisnick/agent-wechat/pull/911) [`e7c74cf`](https://github.com/thisnick/agent-wechat/commit/e7c74cff9868ab7d7f742c867e22a9aac4a11bb1) Thanks [@thisnick](https://github.com/thisnick)! - Fix combine-and-forward (`49/19`) record serialization when forwarding Channels posts or other CDATA-bearing messages, and migrate outgoing/profile XML builders to `quick-xml::Writer`.

  - Encode `<recorditem>` in `wechat-protocol::forward::combine_record_xml` as XML-escaped PCDATA instead of CDATA, and re-serialize preserved child fragments (`<finderFeed>`, `<finderLive>`, `<emojiitem>`, `<appbranditem>`, `<weappinfo>`, `<musicShareItem>`) and nested `<recordinfo>` subtrees without inner CDATA sections so WeChat's server no longer re-indents split CDATA joins and truncates Channels cards or subsequent messages.
  - Migrate hand-rolled XML builders across `wechat-protocol` (`forward`, `quote_send`, `media_send`, `contact_card`), `wechat-core` (`quote_send`, `mention_send`, `sticker_send`, `payments`, `forwards`, `big_xml`), and `wechat-profile` (`recalls`) to `quick-xml::Writer`.

- [#918](https://github.com/thisnick/agent-wechat/pull/918) [`6299b35`](https://github.com/thisnick/agent-wechat/commit/6299b3506e4457f21e1f691be664410a461655ec) Thanks [@thisnick](https://github.com/thisnick)! - Say why a sync batch is still held (#915). `wx store recover-projection`, and the `projection` part of a `wx sync` result, now include `heldBatches`: the batches that run tried and left held, up to 20, each with its `batchId`, `stream` (`message` or `contact`), `blockedCommandCount`, `truncated`, and up to 50 `commands` with the same fields a `projection.blocked` event carries (`commandId`, `reason`, and `errorCode` when the error is an identifier-shaped code). Before, the reason was reported only once, in a `projection.blocked` event, and was lost once the event log trimmed it.

  `wx store recover-projection` retries batches blocked earlier, so it lists those too; `wx sync` lists only batches it blocked itself. Only the first 20 held batches are listed; `pendingBatches` still counts them all. A `projection.blocked` event for the contact stream now includes `errorCode` too.

- [#961](https://github.com/thisnick/agent-wechat/pull/961) [`05aa5b8`](https://github.com/thisnick/agent-wechat/commit/05aa5b8ca2e102f8704231fb656ae6ff72e4fad4) Thanks [@thisnick](https://github.com/thisnick)! - Let other work on an account go ahead while an image is uploading (#941). An image send used to keep the account locked for its whole CDN upload and while it read the upload back, so other sends and changes on the same account waited behind a slow upload. Image sends now release the account while the bytes move, as file and video sends already did.

  After each of those transfers the daemon checks that the account's login is unchanged, as it does for files and videos. If the account's credentials changed during the upload or readback, the job stops before sending the message, with state `needs_review` and error `media_authorization_changed`, and keeps the uploaded copies' details for review. A logout during either transfer also stops the job before it sends, as before.

- [#931](https://github.com/thisnick/agent-wechat/pull/931) [`92987aa`](https://github.com/thisnick/agent-wechat/commit/92987aa5a490a075d3c1a1aae5db3d5b79574eff) Thanks [@thisnick](https://github.com/thisnick)! - Send files over 25 MiB faster by no longer downloading the whole file again before the message is sent (#894). After a large upload the daemon used to download every byte back and compare its SHA-256, which on a slow download path added a third or more to the send. It now makes one request for the first 512 KiB, checks that the server reports the uploaded total size and MD5, and compares the decrypted bytes with the start of the source file. The official client sends the message without reading the upload back at all.

  For these sends the job's `result.verifiedSha256` is now an empty list and `result.uploadReadbackScope` is `first_range`; `result.uploadReadbackVerified` is still `true`. Files of 25 MiB or less, images and videos are checked as before. The `wechat-protocol` crate gains `CdnClient::download_first_range_async`.

- [#953](https://github.com/thisnick/agent-wechat/pull/953) [`6301a4f`](https://github.com/thisnick/agent-wechat/commit/6301a4f120fd5a8a5d67f56b8e9f9b939847be42) Thanks [@thisnick](https://github.com/thisnick)! - Check sticker and preparation IDs the same way on the Saved sticker, sticker download and sticker preparation routes. A malformed ID now gets `400` before any lookup, as `PATCH` and `DELETE /v1/accounts/{account}/custom-stickers/{id}` already did:

  | Request                                                                                                            | Before                                                                                    | Now                      |
  | ------------------------------------------------------------------------------------------------------------------ | ----------------------------------------------------------------------------------------- | ------------------------ |
  | `GET /v1/accounts/{account}/custom-stickers/{id}` with an `id` that is not 32 hexadecimal characters               | `404 custom_sticker_not_found`                                                            | `400 invalid_sticker_id` |
  | `POST /v1/accounts/{account}/sticker-downloads` with only a malformed `stickerId`                                  | `404 custom_sticker_not_found`                                                            | `400 invalid_sticker_id` |
  | `GET /v1/accounts/{account}/sticker-preparations/{id}` with an `id` over 100 characters or with control characters | `404 not_found`                                                                           | `400 invalid_request`    |
  | `POST /v1/accounts/{account}/custom-stickers` with such a `preparationId`                                          | `404 not_found`, or the admission error (for example `409 auth_required`) when signed out | `400 invalid_request`    |

  Sticker IDs in uppercase hexadecimal now name the same sticker as their lowercase form on these routes too: `GET .../custom-stickers/{id}` and a Saved `sticker-downloads` request find the item instead of returning `404`, and an uppercase `afterId` in `PATCH .../custom-stickers/{id}` is matched like a lowercase one. Requests that use the IDs the daemon returns are unchanged. A retry that spans the upgrade, reuses its idempotency key and sends an uppercase `stickerId` in a pack `sticker-downloads` request or an uppercase `afterId` gets `409 idempotency_conflict`, because the ID is now lowercased before the request is recorded.

- [#973](https://github.com/thisnick/agent-wechat/pull/973) [`ff52dee`](https://github.com/thisnick/agent-wechat/commit/ff52dee58a700c04c7c949a2a3a0628530476936) Thanks [@thisnick](https://github.com/thisnick)! - Two requests now report the right error (#971):

  - A signed-out account gets `409 auth_required` from the sticker actions, as it does from other sends: sending a sticker, downloading a sticker pack, adding, moving or removing a custom sticker, adding or removing a sticker pack, and starting a sticker sync, which returned `500 operation_failed`. Downloading a custom sticker or a pack preview whose bytes aren't cached yet also returns `409 auth_required` instead of starting a download that failed later; cached bytes still complete without a sign-in.
  - Marking a chat read (`POST /threads/{thread}/read-state`) for a chat the account doesn't have returns `404 not_found`, as `GET /threads/{id}` does. A chat that exists but has no saved message with a server ID still returns `409 read_notification_boundary_unavailable`.

## 3.10.0

### Minor Changes

- [#895](https://github.com/thisnick/agent-wechat/pull/895) [`6079662`](https://github.com/thisnick/agent-wechat/commit/60796628588e7c9a96d868caf94791d6faf843ac) Thanks [@thisnick](https://github.com/thisnick)! - Sort contacts, groups, and group members alphabetically (with Chinese pinyin support) across the native daemon, CLI, and client UI, and close remaining pinyin projection gaps:

  - Native daemon & crates: sort paginated `/contacts`, `/groups`, and `/groups/{id}/members` views in `wechat-core` using stored official pinyin columns (`remark_quan_pin`, `remark_pin_yin_initial`, `quan_pin`, `pin_yin_initial`) with an in-memory Hanzi-to-pinyin fallback for room display names and rows without stored pinyin, placing letters and Chinese pinyin before digits and symbols (`#`) while keeping encrypted pagination cursors stable across renames.
  - Protocol & group projection: add `decode_group_member_pinyin` / `GroupMemberPinyin` in `wechat-protocol` and persist server-supplied member nickname pinyin from CGI 119/120 replies, clear stale group pinyin on rename (`op27`) until server sync updates it, add `ProfileReader::contact_pinyin` / `ContactPinyin` in `wechat-profile`, and populate server-format pinyin in `wechat-simulator`.
  - Client UI: preserve backend alphabetical order across the Contacts tab, pickers, group member lists, and OmniSearch (including when enriching saved contacts with matching contact requests), and apply consistent letter-before-symbol pinyin sorting to OmniSearch's merged "Other people" section.

### Patch Changes

- [#891](https://github.com/thisnick/agent-wechat/pull/891) [`5d1d5b2`](https://github.com/thisnick/agent-wechat/commit/5d1d5b229b3989c00182395af3b350d229a07e77) Thanks [@AllocatorXy](https://github.com/AllocatorXy)! - Cache admitted per-account `control.sqlite` SQLite connections in `Store` and close them cleanly on daemon shutdown.

  - Keep up to 64 admitted `control.sqlite` connections cached while the daemon is running so idle WAL-mode polling (such as `/events` SSE streams and background worker ticks) no longer creates, zero-fills, and unlinks 32 KiB `control.sqlite-shm` files on every read.
  - Preserve mid-run tamper detection on cached reuse, eviction, account removal, and shutdown, closing externally modified handles with `SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE` and releasing admission read handles before close on Windows.
  - Add `Store::close()` and invoke it after HTTP servers drain on graceful daemon stop so both `control.sqlite` and `registry.sqlite` checkpoint and unlink `-wal`/`-shm` cleanly for in-place reopen on restart.

- [#889](https://github.com/thisnick/agent-wechat/pull/889) [`36a365d`](https://github.com/thisnick/agent-wechat/commit/36a365d72db9091a6bf53d3f16d26400fa9627ec) Thanks [@thisnick](https://github.com/thisnick)! - Fix Windows startup and runtime failures when running elevated (for example via "Run as administrator" or under the built-in local Administrator account), where SQLite created `-wal`/`-shm` companion files owned by `BUILTIN\Administrators` and failed strict privacy checks (`database family must be private and stable`).

  - Set the Windows process token default owner (`TokenOwner`) to the current user (`TokenUser`) in `wx`, the desktop app, and `wechat-store` so newly created SQLite companions and helper directories are owned by the current user from creation.
  - Restore ownership back to the current user on startup when existing SQLite `-wal`/`-shm`/`-journal` companions are owned by `BUILTIN\Administrators` with a strictly private user-only ACL (`SYSTEM` + current user, no other allowed principals), without modifying database bytes or relaxing ACL checks.
  - Update `wx daemon doctor` to report elevated Windows tokens, identify `BUILTIN\Administrators`-owned SQLite companions distinctly, classify Windows `os error 5` / access-denied errors, and show Windows ownership guidance instead of Unix `chmod` commands.

## 3.9.0

### Minor Changes

- [#871](https://github.com/thisnick/agent-wechat/pull/871) [`abcabc7`](https://github.com/thisnick/agent-wechat/commit/abcabc7711790ea1e9d0ebd2f872050251e16e26) Thanks [@thisnick](https://github.com/thisnick)! - Add native WeChat contact card (`Type = 42`, plus incoming `42`/`66`/`67` projection) sending, receiving, and UI interactions (#806):

  - Support projecting incoming and outgoing contact cards in the official profile, resolving `contactId` (`"self"`, `wxid_*`, `gh_*`) via `POST /v1/accounts/{account}/sends` (`kind: "contact_card"`), and serving card avatars via `GET /v1/accounts/{account}/messages/{id}/card-avatar`.
  - Add `wx messages send --contact-card <CONTACT_ID>` CLI flag.
  - Add clickable contact cards, card detail inspection (including adding unsaved personal cards via `scene = 17`), a composer contact card picker, and a Share card destination dialog in the client UI.
  - Add the dedicated `wechat_send_contact_card` tool to the OpenClaw plugin (`"self"` in any permitted chat; other contacts restricted to owner invocations).

- [#883](https://github.com/thisnick/agent-wechat/pull/883) [`c92a7b0`](https://github.com/thisnick/agent-wechat/commit/c92a7b05ac70bf23ce0145fd8acacfd0b1fb5312) Thanks [@thisnick](https://github.com/thisnick)! - Add unified single-message and batch message forwarding (`separate` one-by-one and `combine` 49/19 chat-history records, plus optional trailing note):

  - Add native protocol support for static location forwarding (`Type = 48` over CGI `522`), preserved app-message forwarding and combine-and-forward (`49/19`) record building over CGI `222`, and official-profile echo reconciliation.
  - Add sidecar `message_forwards` storage (`V016__message_forwards.sql`) integrated into retention and operation recovery, exposed via `POST /v1/accounts/{account}/forwards` and `GET /v1/accounts/{account}/forwards/by-idempotency-key` (`NativeOperation`, `kind: "message_forward"`), reusing `/operations/{id}` for polling and cancellation.
  - Add `wx messages forward <TO_CHAT> <MESSAGE_ID>...` CLI command and `NativeWeChatClient.forwardMessages` / `forwardByKey` SDK methods.
  - Add the `wechat_forward` OpenClaw tool (batch `combine` by default, owner-gated with destination policy checks for cross-chat forwarding).
  - Add single-message hover Forward, multi-select batch forwarding (one-by-one and combine-and-forward with combinability checks), and `ForwardMessagesDialog` (destination picker, mode toggle, title override, trailing note, durable idempotency custody).

### Patch Changes

- [#869](https://github.com/thisnick/agent-wechat/pull/869) [`cd3af77`](https://github.com/thisnick/agent-wechat/commit/cd3af77f74333b7a9ac7b2ab49f3df16a5d0b755) Thanks [@thisnick](https://github.com/thisnick)! - Speed up large CDN file transfers and harden CDN retries: pipeline up to four concurrent block requests during async multiphase uploads (`uploadblock`) and up to four concurrent range requests during async multi-range downloads (`/downloadbig`, `/download`, `/downloadstorage`), force a fresh TCP connection (`Connection: close`) on CDN retries and endpoint failovers, deprioritize failed CDN IPs for 120 seconds, and add a fifth transport retry attempt (#868).

## 3.8.0

### Minor Changes

- [#850](https://github.com/thisnick/agent-wechat/pull/850) [`fde0b29`](https://github.com/thisnick/agent-wechat/commit/fde0b29e0a28ddd92d99a5beaf2d79305a4fdbc7) Thanks [@HypoxanthineOvO](https://github.com/HypoxanthineOvO)! - Accept sticker downloads from Tencent CDN domain suffixes (`*.qpic.cn`, `*.tc.qq.com`, `*.tc.qq.com.cn`, `*.wechat.com`), send verified PNG, JPEG, GIF and WXGF stickers (including Saved WXGF alternates under their canonical Saved MD5) using their native format codes without requiring FFmpeg for inspection, and decode official store packs whose `.gif` entries carry PNG/JPEG bytes or whose `.wxgf` entries write back to the profile.

- [#863](https://github.com/thisnick/agent-wechat/pull/863) [`40c6e43`](https://github.com/thisnick/agent-wechat/commit/40c6e4340ff393b7cc8073f32fdea9a814a17955) Thanks [@thisnick](https://github.com/thisnick)! - Calls: support lip-synced synthetic audio/video and video interruption without toggling the camera off.

  - Negotiate call protocol version 4 alongside version 3 (`supportedProtocolVersions: [3, 4]`) so older clients and daemons stay compatible both ways.
  - Add opt-in `mediaSync: "shared_clock"` (with optional `maxSyncSkewMs`, default 400 ms, cap 1000 ms) on `media.attach` plus `timestampMicros` support on outgoing PCM so the daemon aligns bursted or skewed synthetic audio and video onto the wire together while keeping live calls unpaced with zero added delay.
  - Add `call.clear_video` and `wx calls session clear-video` to drop queued outgoing video immediately without turning the camera off for the other party, restarting cleanly on a keyframe with parameter sets.
  - Fix gradual outgoing audio drift (~1.9 ms/s) on multi-minute calls by pacing `CallService` audio output on a fixed cadence grid and keeping direct-call audio RTP timestamps advancing across underruns.

### Patch Changes

- [#855](https://github.com/thisnick/agent-wechat/pull/855) [`ddb008d`](https://github.com/thisnick/agent-wechat/commit/ddb008dc4c08146463ff9730634eb58d3a433830) Thanks [@thisnick](https://github.com/thisnick)! - Fix Saved sticker sync (`scope=saved` / `scope=all`) failing on multi-page lists when the service paginates using an opaque continuation token without a numeric index, and report specific Saved/pack/profile failure codes and safe diagnostics on media jobs instead of collapsing them to `media_processing_failed` (#813).

- [#852](https://github.com/thisnick/agent-wechat/pull/852) [`8e7e946`](https://github.com/thisnick/agent-wechat/commit/8e7e9465da9e36ab85269d12c7ba0697ef372e6b) Thanks [@thisnick](https://github.com/thisnick)! - Calls: send video with less delay. Frames used to wait for the frames after them in several places; now each one is sent as soon as it is encoded. Measured from camera to encoder output, this takes about 370 ms off the desktop app and 170 to 200 ms off `wx calls`. Video the daemon converts takes about 200 ms less, and received video it converts to JPEG about 65 ms less. On macOS, hardware encoding now calls VideoToolbox directly instead of through FFmpeg, which takes another 0.2 s off.

## 3.7.0

### Minor Changes

- [#847](https://github.com/thisnick/agent-wechat/pull/847) [`fc1bd59`](https://github.com/thisnick/agent-wechat/commit/fc1bd596f44560c23314e265a10a87a121210eaf) Thanks [@thisnick](https://github.com/thisnick)! - Show when a transfer or red packet expires. WeChat's expiry updates are saved in the profile's payment tables like the official app does, the original message's status changes, and WeChat's notices about a transfer appear in the chat: the payer's expiry notice, and the receiver's reminder, which becomes the expiry notice. The official Linux app leaves the receiver's first reminder unchanged. A transfer's receipt or refund now also updates the original request's status.

### Patch Changes

- [#841](https://github.com/thisnick/agent-wechat/pull/841) [`99efbb6`](https://github.com/thisnick/agent-wechat/commit/99efbb65bd95c1a3e626f09ebbdc6e80049a66ce) Thanks [@thisnick](https://github.com/thisnick)! - Calls: receive phone video at up to 640 wide instead of 320. The call setup now says that Vcodec1, the format phones often send, can be received.

- [#841](https://github.com/thisnick/agent-wechat/pull/841) [`4029af5`](https://github.com/thisnick/agent-wechat/commit/4029af5dee291b62f4ef9fa5f7fa04c42227c233) Thanks [@thisnick](https://github.com/thisnick)! - Calls: receive smoother video from phones. Reports to the server no longer carry a made-up bandwidth estimate, which made phones send 10 frames a second instead of 15 at 640 wide.

- [#841](https://github.com/thisnick/agent-wechat/pull/841) [`e1daf98`](https://github.com/thisnick/agent-wechat/commit/e1daf98f111a040415e520da7857fecd3b513f86) Thanks [@thisnick](https://github.com/thisnick)! - Calls: show incoming video from phones with far fewer misplaced blocks. Phones often send WeChat's own Vcodec1 format, where a block marked as skipped does not move; the converted H.264 stream let decoders guess a movement for it.

- [#841](https://github.com/thisnick/agent-wechat/pull/841) [`e6c557e`](https://github.com/thisnick/agent-wechat/commit/e6c557eb7fa854cd649c255e994ae10f91aa3289) Thanks [@thisnick](https://github.com/thisnick)! - Calls: show incoming video at its new size when the picture grows or turns during a call. The decoder kept the first size, so a video that started small stayed small.

## 3.6.0

### Minor Changes

- [#836](https://github.com/thisnick/agent-wechat/pull/836) [`a9cbae5`](https://github.com/thisnick/agent-wechat/commit/a9cbae5fc62f4ed7ef8b7e57c1a7fe6287176310) Thanks [@thisnick](https://github.com/thisnick)! - Calls: let a client say whether it watches the incoming video. `call.watch` and `wx calls session watch on|off` turn it off and on during a video call, for everyone or for one participant. While it is off, the daemon doesn't decode or deliver the video, asks for a lower bitrate in direct calls, and unsubscribes from the participant in group calls.

### Patch Changes

- [#835](https://github.com/thisnick/agent-wechat/pull/835) [`979661d`](https://github.com/thisnick/agent-wechat/commit/979661d535a173da9cc3a96857069de177b50d6a) Thanks [@thisnick](https://github.com/thisnick)! - In calls, notice a video frame of which nothing arrived: wait briefly for it, then ask for a full picture instead of showing a damaged one. A lost frame that no later frame needs no longer freezes the picture.

- [#834](https://github.com/thisnick/agent-wechat/pull/834) [`3fe419b`](https://github.com/thisnick/agent-wechat/commit/3fe419b459d9cfd6b7a1feef3ed84a40fa9b2eaa) Thanks [@thisnick](https://github.com/thisnick)! - Report a frozen call video the way official clients do: once, when a picture ends the freeze, and no freeze for the wait before the first picture. A freeze itself no longer lowers the reported bandwidth. In group calls, a freeze that ends while another member's report is sent goes into the member's next report.

## 3.5.0

### Patch Changes

- [#816](https://github.com/thisnick/agent-wechat/pull/816) [`47c0d67`](https://github.com/thisnick/agent-wechat/commit/47c0d67d5c8f753fdad7264dc83d6bfed22a58c0) Thanks [@thisnick](https://github.com/thisnick)! - When a call client sends audio faster than it plays and fills the daemon's eight-second queue, the media socket now sends `call.error` with code `capacity` before it closes, and the daemon logs `media-pcm-queue-full`. Previously the call ended without a reason. The limit is unchanged: clients keep longer replies in their own buffer and send them as they play. Audio sent while a call is ending no longer fills the queue.

- [#809](https://github.com/thisnick/agent-wechat/pull/809) [`8da1985`](https://github.com/thisnick/agent-wechat/commit/8da1985bcac8c2d4f4ac4fede3ed74fb6a24a15d) Thanks [@teest114514](https://github.com/teest114514)! - Calls connect, answer and hang up faster: call requests on the async transport reuse the account's recent security handshake, for at most 15 minutes, instead of doing a new one for every request. If a request's exchange with the server fails, the next one starts with a new handshake; the failed request is never resent.

- [#814](https://github.com/thisnick/agent-wechat/pull/814) [`95bd0c5`](https://github.com/thisnick/agent-wechat/commit/95bd0c5f1aa9d87de1afcfdf115d15bd49a3b75b) Thanks [@thisnick](https://github.com/thisnick)! - The daemon now starts when another SQLite program opened one of its databases while it was stopped and left a 0-byte `-wal` beside a 32 KiB `-shm` ("database WAL index references a missing log"). It starts only when the `-shm` and the database's size both show that every commit in the log was already saved into the database. Otherwise it still refuses, with the files unchanged. `wx daemon doctor` reports the same result, and its bug report now includes the part of the `-shm` header that records this.

  When this device's hub stops with an error, the desktop app now shows that error instead of the hint to run `wx feedback`.

- [#831](https://github.com/thisnick/agent-wechat/pull/831) [`e30c69a`](https://github.com/thisnick/agent-wechat/commit/e30c69a3c2c7bc77cbb6b99ae5234710ec5d164b) Thanks [@thisnick](https://github.com/thisnick)! - In one-to-one video calls, report on the other person's video from the start. An Android phone can send no video until it gets a report, so its video stayed black for about 2 minutes 40 seconds.

- [#808](https://github.com/thisnick/agent-wechat/pull/808) [`3ead26d`](https://github.com/thisnick/agent-wechat/commit/3ead26dba30266c5797e5f9f1afca81e99ba41f0) Thanks [@teest114514](https://github.com/teest114514)! - After a lost video frame, calls keep showing the last good picture until a full picture arrives, for up to 5 s instead of 1.2 s, instead of switching to a damaged one. Video quality reports use the same limit.

## 3.4.1

### Patch Changes

- [#802](https://github.com/thisnick/agent-wechat/pull/802) [`141129c`](https://github.com/thisnick/agent-wechat/commit/141129c3c39dcdb70e32ac195776b268098481e7) Thanks [@thisnick](https://github.com/thisnick)! - Received stickers download from every sticker CDN host in the official client's approved list, plus the emoticon path on `mmbiz.qpic.cn`. These stickers previously failed with `sticker_source_not_allowed`.

  - Any path: `snsvideo.hk.wechat.com`, `snsvideo.c2c.qq.com.cn`, `wxapp.tc.qq.com.cn`, `wxappthumb.tc.qq.com` and `wxappthumb.tc.qq.com.cn`.
  - The numeric `/<region>/<id>/stodownload` path only, like `vweixinf.tc.qq.com`: `weixinf.tc.qq.com`, `vweixinthumb.tc.qq.com` and their `.com.cn` names.
  - `mmbiz.qpic.cn/mmemoticon/<id>/<digits>` only.

  A failed sticker download can be requested again, as images and voice notes already could: a new transfer request starts a fresh download instead of returning the failed job. Failed image, voice note and sticker assets now report `retryable: true`. The desktop and web client show **Retry** for them, and the OpenClaw media tools start the fresh download instead of reporting the old failure. Inbound message delivery still reports the earlier failure without fetching again. **Retry** also reruns a cancelled download. Automatic downloads no longer restart a download that already failed or was cancelled.

## 3.4.0

### Minor Changes

- [#791](https://github.com/thisnick/agent-wechat/pull/791) [`2fd87b7`](https://github.com/thisnick/agent-wechat/commit/2fd87b7d4395e7e31446d6fdfa9c7bd03381b226) Thanks [@thisnick](https://github.com/thisnick)! - Add a typed `summary` (`MessageSummary`) field to messages, embedded quotes, and thread previews, with localized read-only UI cards and OpenClaw formatting while keeping plain-text `body` fallbacks.

### Patch Changes

- [#787](https://github.com/thisnick/agent-wechat/pull/787) [`f2bf146`](https://github.com/thisnick/agent-wechat/commit/f2bf14659bcd64394983a2461433610d7c107621) Thanks [@thisnick](https://github.com/thisnick)! - Use macOS VideoToolbox hardware encoding (`hevc_videotoolbox` / `h264_videotoolbox`) for outgoing call video when available with automatic runtime fallback to `libx265`/`libx264` (and `WX_CALL_SW_ENCODE=1` opt-out), and cache FFmpeg camera listings with fresh enumeration before opening macOS cameras.

- [#781](https://github.com/thisnick/agent-wechat/pull/781) [`478a7e3`](https://github.com/thisnick/agent-wechat/commit/478a7e396e30dbd26922692bbfa4e8bf2a465efb) Thanks [@teest114514](https://github.com/teest114514)! - Parse shared contact cards across message types `42` (personal, Official Account, Photo Account), `66` (WeCom / OpenIM), and `67` (WeCom Customer Support) into structured `MessageSummary::ContactCard` payloads, including `@chatroom` / `@im.chatroom` prefix handling, verified Official Account metadata, WeCom organization labels (`openimdesc`), and quoted `42` / `66` cards.

- [#778](https://github.com/thisnick/agent-wechat/pull/778) [`13c63f3`](https://github.com/thisnick/agent-wechat/commit/13c63f3f371e4279bbbf4cd72247e8b0ea05f7ff) Thanks [@teest114514](https://github.com/teest114514)! - `OwnedAccount` caches the SHA-256 digest of the owner's stored credentials, excluding the cookie, so `begin`, `check`, `check_logout`, and `accept_*` do not re-hash the stored account state on every protocol exchange. `accept_cookie` still hashes and validates the worker-returned state.

- [#784](https://github.com/thisnick/agent-wechat/pull/784) [`f338dfa`](https://github.com/thisnick/agent-wechat/commit/f338dface9314c5ee2696a845238489afc8eb53a) Thanks [@teest114514](https://github.com/teest114514)! - Parse stored VoIP call records (type `50`) and read-only AppMsg subtypes (`24` notes, `33`/`36` Mini Programs, `63` Channels Live, `2000` WeChat Transfers with status/amount/memo, and `2001` Red Packets and group Split Bills) into structured `MessageSummary` payloads while omitting private transport IDs, payment tokens, and upgrade links.

## 3.3.0

### Minor Changes

- [#766](https://github.com/thisnick/agent-wechat/pull/766) [`c802d21`](https://github.com/thisnick/agent-wechat/commit/c802d21ea659b2b7db920845c68e2e29d7b294eb) Thanks [@thisnick](https://github.com/thisnick)! - Add `wx feedback [--open]` to print (or open in a browser) the repository link and a pre-filled GitHub bug-report URL with non-sensitive version, install-method and platform details. Add a one-time GitHub star notice on stderr after accepted sends across 3 local days and 15 sends (stored in `support-prompt.json` next to `client.toml`, suppressed by `AGENT_WECHAT_NO_PROMPTS=1`, `CI`, or piped non-JSON output), and include `"report": "wx feedback --json"` (and a human-mode hint) on unclassified exit-1 errors. Passing `--token-stdin` with local-only commands (`daemon`, `store`, `config`, `profiles`, `feedback`) now exits with code `2` (`invalid_configuration_or_input`) instead of `1` (`operation_failed`).

- [#769](https://github.com/thisnick/agent-wechat/pull/769) [`37a61d1`](https://github.com/thisnick/agent-wechat/commit/37a61d1358362b50df3a044825a3c00bfcb6c6b8) Thanks [@thisnick](https://github.com/thisnick)! - Add `wx daemon doctor` for read-only local daemon diagnostics (`--all`, `--fix`, `--json`), checking SQLite WAL/SHM/journal shapes via the startup admission checks, schema versions, free space and filesystem type, ownership and permissions, stale `process.json` records, port occupancy, `--official` profile writeability and overlaps, `daemon.log` errors, FFmpeg/FFprobe availability, and live account/storage diagnostics via `GET /v1/accounts/{a}/storage`. Include the last `daemon.log` error and a pointer to `wx daemon doctor` when `wx daemon start`, `wx daemon status`, or `wx serve` fails.

- [#765](https://github.com/thisnick/agent-wechat/pull/765) [`a98948b`](https://github.com/thisnick/agent-wechat/commit/a98948b767163b687139897f3bab2f0fd01ad9c3) Thanks [@thisnick](https://github.com/thisnick)! - Add `wx daemon install`, `wx daemon uninstall`, and `wx daemon restart` to manage a Linux systemd user service or restart a CLI-managed local daemon without changing process ownership rules. On Unix, npm postinstall now maintains a stable native binary symlink under the agent-wechat data directory (`bin/wx`) so systemd units survive package upgrades, and prints a `wx daemon restart` notice when a running local daemon is older than the installed CLI.

- [#764](https://github.com/thisnick/agent-wechat/pull/764) [`6fec5ee`](https://github.com/thisnick/agent-wechat/commit/6fec5ee5c5271dd3f6465a5c91c24e88eabdf64f) Thanks [@thisnick](https://github.com/thisnick)! - Classify local and remote connection failures across `wx` commands (distinguishing `daemon_not_running`, desktop-hub or daemon key mismatches, and remote `endpoint_unavailable`), add structured `next` command hints to JSON and human errors, add interactive first-run prompts to start the local daemon or choose/create an account, add a `client` section to `wx status`, lead `wx --help` with the local first-run flow, and print human-mode next steps after a successful `wx auth login`.

- [#738](https://github.com/thisnick/agent-wechat/pull/738) [`d68e787`](https://github.com/thisnick/agent-wechat/commit/d68e78773c14f84c82ecee060abadd05bb4c433a) Thanks [@thisnick](https://github.com/thisnick)! - Add headless, automation-friendly `wx calls session` commands with synthetic audio/video sources, live FFT and video metrics, frame snapshots, WAV/video recording, and event/media wait predicates. Emit direct-call `call.peer_status` signaling updates on Calls Protocol v3, propagate direct voice call mute/unmute state over `SwitchAV`, and ignore unknown future post-handshake call server event types in Rust and TypeScript clients.

  Because `call.peer_status` is emitted on protocol v3 and older released clients disconnect on unknown event types, upgrade call clients (`wx`, desktop app, OpenClaw plugin, and `@agent-wechat/shared` SDK consumers) together with the daemon.

- [#758](https://github.com/thisnick/agent-wechat/pull/758) [`b23d6a2`](https://github.com/thisnick/agent-wechat/commit/b23d6a20e62b0e9c8ba67920425173be17937ba5) Thanks [@thisnick](https://github.com/thisnick)! - Put `wx` on `PATH` during global npm installs when npm's global bin folder is not on `PATH` by linking `~/.local/bin/wx` to npm's `wx` launcher (when `~/.local/bin` is on `PATH` and has no existing file or foreign symlink), warning when another `wx` with a different version is already on `PATH`, or printing the shell profile `PATH` line. Expose the same behavior as `wx-native-install --link` for pnpm and `--ignore-scripts` installs.

- [#762](https://github.com/thisnick/agent-wechat/pull/762) [`ecd8106`](https://github.com/thisnick/agent-wechat/commit/ecd8106d3e421646c5116787b945a14763d69193) Thanks [@thisnick](https://github.com/thisnick)! - Add `wx completions <bash|zsh|fish|powershell>` to generate shell completion scripts for `wx`, excluding hidden legacy commands and aliases.

### Patch Changes

- [#746](https://github.com/thisnick/agent-wechat/pull/746) [`e117dde`](https://github.com/thisnick/agent-wechat/commit/e117ddee0297d4191dcc0568db58e172f5da528a) Thanks [@teest114514](https://github.com/teest114514)! - Split `PlaybackHandle`'s producer resampler lock from the audio output queue lock so real-time audio drain never blocks on producer resampling, while preserving stale-token checks and resampling capacity preflight.

- [#745](https://github.com/thisnick/agent-wechat/pull/745) [`fad3078`](https://github.com/thisnick/agent-wechat/commit/fad3078288019c5c5b2e7206091387f937162fe0) Thanks [@teest114514](https://github.com/teest114514)! - Reduce direct-call setup and media-startup latency by caching lease-fenced `AppSession` identities per account and reusing ringing-phase UDP relay pre-connection for outgoing calls as well as incoming calls.

- [#775](https://github.com/thisnick/agent-wechat/pull/775) [`12041da`](https://github.com/thisnick/agent-wechat/commit/12041da9b5a65b99bc79b980e42f96d77fa64e87) Thanks [@thisnick](https://github.com/thisnick)! - Accept server-transcoded CDN original images (such as iPhone HEIC photos delivered as larger JPEGs) without failing with `media_integrity_failed`, and write/read their `_h.dat` cache entries in official profiles via the exact `MessageResourceDetail` (`type = 65537`) resource join. In `wechat-protocol`, non-strict (`strict_size: false`) `MediaQuality::Original` downloads now enforce `expected_bytes` unless the CDN reply explicitly carries a transcoded JPEG (`rsppicformat=1`, `substituteftype=1`, JPEG header).

- [#777](https://github.com/thisnick/agent-wechat/pull/777) [`5fda5bd`](https://github.com/thisnick/agent-wechat/commit/5fda5bd3250362d9cb150baf07b9ef9d2796996f) Thanks [@thisnick](https://github.com/thisnick)! - Stop setting `RLIMIT_AS` on the `ffmpeg` subprocess used for WXGF still previews so dynamically linked `ffmpeg` builds with many shared libraries and pipeline threads do not fail in `pthread_create()` while resident memory stays small. Clamp the remaining Unix `setrlimit` caps (`RLIMIT_CPU`, `RLIMIT_FSIZE`, `RLIMIT_NOFILE`) against inherited limits via `getrlimit`, and pass `-max_pixels 16777216` to enforce the pixel bound inside `libavcodec`.

- [#757](https://github.com/thisnick/agent-wechat/pull/757) [`d83c022`](https://github.com/thisnick/agent-wechat/commit/d83c022926025d3866ba73913831e1482c3ecee9) Thanks [@thisnick](https://github.com/thisnick)! - Cache native binary verification in an atomic metadata stamp written at install time so the npm `wx` launcher checks file metadata (`size`, `mtime`, `ctime`, `inode`, `device`), manifest SHA-256, and cached identity instead of re-hashing the binary and running `wx --json version` on every command. Any missing, invalid, or mismatched stamp falls back to full verification.

- [#760](https://github.com/thisnick/agent-wechat/pull/760) [`8f3602d`](https://github.com/thisnick/agent-wechat/commit/8f3602d16b5bd370573937bb3e470eb595880d34) Thanks [@thisnick](https://github.com/thisnick)! - The daemon now starts when an interrupted open (for example after a crash, power loss, or full disk) leaves SQLite's 3-byte `-shm` file beside `registry.sqlite` or `control.sqlite`. It keeps a pre-open copy in `.sqlite-recovery-…`, verifies any `-wal` log standalone, and lets SQLite rebuild the `-shm` index. Unexpected 3-byte contents and other non-block `-shm` lengths are still refused with existing files preserved.

## 3.2.1

### Patch Changes

- [#737](https://github.com/thisnick/agent-wechat/pull/737) [`9cf4e29`](https://github.com/thisnick/agent-wechat/commit/9cf4e294fa92a818131115a23585350ee6655df1) Thanks [@thisnick](https://github.com/thisnick)! - Group member lists fill faster after setting up a new profile: background group refreshes now run in batches of 5 per pass, wake the account loop on enqueue and while due groups remain, yield the account writer lock around each metadata request, and back off individual failing groups so one failure does not block healthy ones.

- [#732](https://github.com/thisnick/agent-wechat/pull/732) [`45e9ace`](https://github.com/thisnick/agent-wechat/commit/45e9ace80a901c7e3448837c740dd6aa350ee187) Thanks [@thisnick](https://github.com/thisnick)! - Clear saved group member display names and opaque member fields in `chat_room.ext_buffer` when a roster refresh omits them for returned members, matching the official Linux client while preserving unchanged delta members and unknown extension chunks. Also omit field 2 locally when clearing your own group display name via `MyName`, and update `wechat_profile::NativeMemberPatch` fields to `NativeFieldPatch<T>` (`Keep`, `Clear`, `Set`).

- [#733](https://github.com/thisnick/agent-wechat/pull/733) [`52b49b9`](https://github.com/thisnick/agent-wechat/commit/52b49b97942dd222053b4cb49799932cbe90f933) Thanks [@thisnick](https://github.com/thisnick)! - Expire operational notes in `control.sqlite` that previously grew forever with traffic, and retire permanently superseded metadata receipts (#730).

  - Contact phase markers (`contact-notifications:`, `contact-pinning:`, `contact-pinning-time:`, `contact-privacy-observation:`), non-sync `friend-attention-stage:` markers, and finished or held group refresh markers (`incoming-group-done:`, `incoming-group-held:`) are now removed after 30 days once their owning sync batch, metadata receipt or contact change has finished. Held group refreshes keep their sealed diagnostic response bodies under `incoming-group-receipt:` for 7 days.
  - Login QR images (`qr:`) and orphaned `metadata-hydrated:` checkpoints are removed once their login or metadata request finishes. Login idempotency keys (`login-key:`), superseded saved-login journals (`saved-login-superseded:`) and raw bytes of applied sync controls (`sync-control:` not paired with `skipped-control:` or referenced by `recall-control:`) are removed after 7 days.
  - Skipped WAL conversion event receipts (`event:profile-wal-conversion-skipped:`) now hash the error text to bound key size and expire after 30 days.
  - Permanently superseded or unrequested metadata receipts are retired from `metadata-pending:` instead of looping on every recovery pass and blocking profile exports.

- [#726](https://github.com/thisnick/agent-wechat/pull/726) [`324b065`](https://github.com/thisnick/agent-wechat/commit/324b065a2d3652b4435239986b99ea444fa20a43) Thanks [@thisnick](https://github.com/thisnick)! - Stop a group refresh from repeating forever and stop interrupted starts from keeping database copies on a full disk (#722).

  - When a group changed again while its information was being refreshed, the daemon kept fetching that group's details from WeChat on every pass and wrote ever-longer rows into `control.sqlite`. It now fetches once more and stops. Rows earlier versions left behind are removed by the regular cleanup after seven days, and the database shrinks once there is room to compact it.
  - Copies that an interrupted start left in `.sqlite-admission-*` folders are now removed before the daemon copies a database again, not only after a start succeeds. A start that failed for lack of disk space used to keep them, so it could never free the space it needed. A copy left while the daemon was already opening the database is still kept until a start succeeds. When the disk is full, the error now says how much free space the check needs.

- [#736](https://github.com/thisnick/agent-wechat/pull/736) [`11d6ba6`](https://github.com/thisnick/agent-wechat/commit/11d6ba6f4da5f25c18453de452f412fa5f2a2787) Thanks [@thisnick](https://github.com/thisnick)! - Fix freezing and blurry incoming video in direct video calls.

  - Large keyframes now assemble. Phones send a big keyframe in several bursts, each with its own timestamp, and the daemon treated every new timestamp as a new frame, so these keyframes never completed and video froze until a smaller one arrived.
  - Lost video packets are now retransmitted. Our NACKs set byte 6 to a counter, which official senders treat as an unknown format and ignore, so it is now 0 as they expect. Retransmitted packets (`0x67`, sent as Live98 with extension byte 4) are accepted and added to their frame, and P2S reports count them in the ARQ field.
  - When the other side NACKs our video, the daemon resends the requested packets once from the last 300 ms of sent video, as the official client does.
  - Incomplete frames are held for 500 ms of sender time, instead of a fixed number of frames, so retransmissions have time to arrive. NACKs wait 20–100 ms depending on jitter, are sent once per gap, and stop after 300 ms.
  - Live98 NACKs and retransmissions carry a separate counter in the sequence field, so they no longer go through the video replay check, where a repeated value could close the media channel.

  `wechat_protocol::calls::video_packet::encode_video_nack` no longer takes an `arq_seq` argument, `VideoNack::arq_seq` is now `VideoNack::format`, `VideoChannelPayload` has a new `ArqResponse` variant, and the new `wechat_protocol::calls::video_arq` module provides the sender-side retransmission cache.

- [#731](https://github.com/thisnick/agent-wechat/pull/731) [`9076c39`](https://github.com/thisnick/agent-wechat/commit/9076c39d0a9f2a7fdcabeb6d0ddbe9edda73cdd2) Thanks [@thisnick](https://github.com/thisnick)! - Retention of the daemon's internal `control.sqlite` notes now comes from one list of every kind of note, and keeps every note for as long as before. The general way the daemon saves such a note now refuses keys over 16 KiB, which only a bug can produce (#722 grew keys to 86 KB).

## 3.2.0

### Patch Changes

- [#714](https://github.com/thisnick/agent-wechat/pull/714) [`bf35510`](https://github.com/thisnick/agent-wechat/commit/bf35510da240d02b7ea7d2e5c3740b24bb18b162) Thanks [@thisnick](https://github.com/thisnick)! - The daemon's account requests, QR and saved-device login (including LAN risk challenges), session renewal, logout, long-link notifications and call signaling now use the native async transport (Tokio sockets and a pooled HTTP/1.1 client) instead of blocking sockets. Request, receipt and retry behaviour is unchanged.

- [#714](https://github.com/thisnick/agent-wechat/pull/714) [`91f8056`](https://github.com/thisnick/agent-wechat/commit/91f8056a72a2b3a9858354663c9b73745918b5a0) Thanks [@thisnick](https://github.com/thisnick)! - The daemon's CDN uploads and downloads, file-backed uploads, and avatar, sticker, link-thumbnail, Enterprise WeChat and Channels video downloads now use the native async transport; message media URLs go through `NativeHttpTransport` with `DestinationPolicy::PublicOnly`. `wechat-protocol` adds `HttpTransport::send_streaming` (with `HttpBodySink` and `HttpResponseHead`) so long downloads report progress and stop per piece, streams Channels videos through it, and adds `TransportError::Interrupted` so CDN transfers retry the same address after a connection drops mid-request, as the blocking session does.

## 3.1.1

### Patch Changes

- [#709](https://github.com/thisnick/agent-wechat/pull/709) [`239a696`](https://github.com/thisnick/agent-wechat/commit/239a69674dda2e970cdf14f32fb3df9cad2492cb) Thanks [@thisnick](https://github.com/thisnick)! - Make large-file uploads (files and original videos over 25 MiB) handle CDN errors like the official client, and say why an upload stopped:

  - A CDN error that the reply marks as retryable (`isretry`), or a code the official client retries, is retried with a new sequence number on the next CDN address. The retry waits `retrysec` when given, otherwise the official backoff. At most 8 server errors are retried per upload, waiting 15 minutes in total at most. Before, any CDN error stopped the upload.
  - A successful reply's `isretry`, `retrysec`, `isoverload` and `isgetcdn` no longer stop the upload, as in the official client.
  - An empty or unreadable CDN reply is retried like a dropped connection on every CDN transfer, uploads and downloads, resending the same request.
  - A CDN rejection now sets `serviceStage: "large_file_upload"` and `serviceCode` on the job, with reason `media_service_rejected`, instead of `media_processing_failed` with no detail. A large-file job that stops during the transfer also includes `result.cdnUploadFailure` with the request (`apply`, `uploadblock`, `fin` or `complete`), the block, the attempts for that request, the server errors retried and a fixed cause.

## 3.1.0

### Patch Changes

- [#697](https://github.com/thisnick/agent-wechat/pull/697) [`30df28c`](https://github.com/thisnick/agent-wechat/commit/30df28cc1f9c7263910f69288ce3b57bc9efc73f) Thanks [@thisnick](https://github.com/thisnick)! - Align incoming voice message downloads and decoding with official WeChat clients to fix intermittent `media_processing_failed` and `media_integrity_failed` errors (#681).

  - Support SILK DTX silence frames (`0x0000` via `lostFlag = 1`), `0xFFFF` EOF trailers, headerless `#!SILK_V3` and relaxed leading bytes, and incoming voice notes over 60 seconds in `wechat-protocol::silk`.
  - Add `#!OPUS_RAW_V1` decoding (`decode_raw_opus_v1`) in `wechat-calls::opus`, plus AMR/WAV/MP3 FFmpeg fallback for playable WAV conversion.
  - Store raw downloaded voice bytes on `--quality encoded` without forcing SILK decode, matching official clients, and add additive CDN voice download support (`VoiceCdnDescriptor` / `CdnClient::download_voice_with_progress`, `filetype = 15`, 16 MiB cap) with fallback to CGI 128 (`downloadvoice`).
  - Relax CGI 128 response validation to tolerate server offset/buffer-length drift, shorter transcoded responses (via 3 consecutive empty chunks), and single-chunk overflow past the advertised XML length; handle `cancelflag=1` and streaming `endflag=0 -> 1` in-place updates (`wechat_profile::apply_voice_message_update`); and emit download progress after each chunk.
  - Record non-secret `voiceDownloadFailure` diagnostics on failed voice jobs, allow explicit re-download of failed voice assets, and map `media_job_not_retryable` (`409`), `media_queue_full` (`503`), and `voice_cancelled` / `media_cancelled` (`410`) instead of `500 operation_failed`.

- [#692](https://github.com/thisnick/agent-wechat/pull/692) [`4718a4d`](https://github.com/thisnick/agent-wechat/commit/4718a4d972fd3893ff83834fac0872b12a100ab5) Thanks [@thisnick](https://github.com/thisnick)! - Add an opt-in `pure-rust-crypto` Cargo feature to `wechat-protocol` alongside the default-enabled `openssl-crypto` backend so consumers can build without vendored OpenSSL (`default-features = false, features = ["pure-rust-crypto"]`), and switch `wechat-calls` (`native-runtime`), the shipped `wx` CLI/daemon, and the desktop sidecar build to use `wechat-protocol`'s `pure-rust-crypto` backend (SQLCipher profile and store encryption continue to use OpenSSL). Add portable `crypto::Curve`, `crypto::Ecdh::generate_for`, `crypto::Ecdh::from_private_for`, `crypto::cbc_encrypt`, and `crypto::cbc_decrypt` APIs; OpenSSL-typed `Ecdh::generate`, `Ecdh::from_private`, and `crypto::cbc` remain available when `openssl-crypto` is enabled. Callers setting `default-features = false` must select at least one crypto backend (`openssl-crypto` or `pure-rust-crypto`).

- [#695](https://github.com/thisnick/agent-wechat/pull/695) [`92e543e`](https://github.com/thisnick/agent-wechat/commit/92e543e3bac1305213dccebd5ed02340f9ab7433) Thanks [@thisnick](https://github.com/thisnick)! - Make native CDN chunked uploads and downloads reuse a pooled HTTP/1.1 connection per transfer instead of creating a new client with `Connection: close` per chunk, retry transient transport drops and 5xx/408/429 responses with bounded backoff while honoring cancellation/logout fences, and fail over across authenticated CDN server IPs.

## 3.0.0

### Major Changes

- [#635](https://github.com/thisnick/agent-wechat/pull/635) [`d74e89f`](https://github.com/thisnick/agent-wechat/commit/d74e89f2f5ed5258eba62aa2288059a911edf0d7) Thanks [@thisnick](https://github.com/thisnick)! - Add native direct and conference video calling and move call WebSockets to protocol version 3.

  - Upgrade the call control and media WebSocket protocol from version 2 to version 3. Media WebSockets now carry binary `WXCM` v3 frames (36-byte big-endian header) for both PCM audio and video (`h265`, `h264`, `jpeg`) instead of base64 JSON audio frames, and support single-use `?ticket=` authentication from `POST /v1/accounts/{account}/calls/tickets` alongside `Authorization: Bearer`. Older v2 clients are rejected with `unsupported_protocol_version`; upgrade the daemon, `wx` CLI, `@agent-wechat/shared` SDK, and OpenClaw plugin together.
  - Add direct (`voip-2p`) and conference (`voip-mt`) video calling to the native Rust daemon (`wechat-protocol`, `wechat-calls`, `wechat-core`, `wechat-api`), including standard H.265/H.264 pass-through and FFmpeg transcoding fallback, mid-call camera toggling, automatic conference video subscription, RSM video packetization/reassembly with GF(2^8) Reed-Solomon FEC recovery, and orientation metadata propagation.
  - Breaking Rust crate change in `wechat-protocol`: add `CallOperation::Subscribe` to the exhaustive `CallOperation` enum.
  - Extend `wx calls` (`dial`, `answer`, `monitor`, `conference start/join`, `devices`, `status`) with `--video`, `--camera`, `--camera-off`, and `--muted`, live mid-call camera toggling (`v`), inline 24-bit TrueColor half-block terminal video preview, FFmpeg camera capture (`auto`, `off`, `test`, `file:<path>`, or a device path/name), and smoother microphone/speaker playout jitter handling.
  - Update `@agent-wechat/shared` with Calls Protocol v3 (`WXCM` binary audio/video codecs, `NativeWeChatClient.issueCallTicket()`, `NativeCallsClient.setCamera()`, `NativeCallMediaClient.requestKeyframe()`, and video capabilities), and upgrade the OpenClaw plugin's voice calling client to protocol v3 (audio-only).

### Minor Changes

- [#642](https://github.com/thisnick/agent-wechat/pull/642) [`11c3d1c`](https://github.com/thisnick/agent-wechat/commit/11c3d1cbdce2c99dbdf783b334598f6bb7284684) Thanks [@thisnick](https://github.com/thisnick)! - Extract shared Calls Protocol v3 contracts and native audio/video media client crates (`wechat-call-contracts` and `wechat-call-client`), add macOS CoreAudio device enumeration and explicit device selection in `wechat-audio`, and add macOS/Windows FFmpeg camera listing so both `wx calls` and desktop share one media implementation.

- [#660](https://github.com/thisnick/agent-wechat/pull/660) [`7c2fa97`](https://github.com/thisnick/agent-wechat/commit/7c2fa97ac5569d66336e87a5280eafe536a69067) Thanks [@thisnick](https://github.com/thisnick)! - Support downloading Enterprise WeChat (WeCom) encrypted HTTP media (`tpurl`, `tphdurl`, `tpthumburl`, `tpvideourl`) for images, files, videos, stickers, quoted WeCom stickers, and `@im.chatroom` external groups (including live sync projection).

### Patch Changes

- [#683](https://github.com/thisnick/agent-wechat/pull/683) [`33f4494`](https://github.com/thisnick/agent-wechat/commit/33f449407450d3b2488e4e3c6940f26852981290) Thanks [@thisnick](https://github.com/thisnick)! - Fix audio in both directions on video calls with official Android clients: video offers and answers no longer advertise bit 17 of the audio extended-capability field, which made Android peers stop sending and playing call audio. Acknowledge the in-band `0x50` reliable messages official clients send during a call, so they stop retransmitting them.

- [#685](https://github.com/thisnick/agent-wechat/pull/685) [`fced109`](https://github.com/thisnick/agent-wechat/commit/fced109a37a0dd73ae8e768d916f4f57ab55a39c) Thanks [@thisnick](https://github.com/thisnick)! - Fix missing incoming video on calls with official Android clients when the opening keyframe arrives before the relay connection is ready. Video P2S reports are now framed and filled as official clients send them, which lets WeChat's server adapt the sender's stream; when the server switches a sender to WeChat's Vcodec1 packaging, the daemon rewraps it as standard H.264. A stream still waiting for a keyframe asks for a smaller picture size, which makes the sender restart its encoder. Group calls also acknowledge in-band `0x50` messages.

- [#653](https://github.com/thisnick/agent-wechat/pull/653) [`e70b27a`](https://github.com/thisnick/agent-wechat/commit/e70b27ae1286fcdae13a79cce1b54908e8acacf1) Thanks [@thisnick](https://github.com/thisnick)! - Expand oversized merged-forward chat history cards arriving as app message subtype `40` (`49:40`) in place, and show an explicit unavailable fallback when expansion cannot complete.

  - Add CGI `221` (`downloadappattach`) chunked download support to `wechat-protocol` (`AppAttachRequest`, `AppAttachChunk`, `download_app_attach_chunk`, `Service::AppAttachment`) and in-place subtype-`40` expansion updates to `wechat-profile` (`AppMessageExpansion`, `apply_app_message_expansion`).
  - Automatically download and expand incoming `49:40` messages in `wechat-core`, rewriting the official `Msg_*` row to its inner subtype (such as `49:19`) and emitting `message.updated` if a later retry succeeds after an initial failure.
  - Render unexpanded `49:40` forwarded cards with an explicit `[Chat History unavailable]` fallback instead of `body: null` across the daemon API, OpenClaw extension, and browser client UI, and allow quoting expanded `49:19` cards up to the 1 MiB forwarded-XML limit.

- [#648](https://github.com/thisnick/agent-wechat/pull/648) [`3c7803d`](https://github.com/thisnick/agent-wechat/commit/3c7803d82c7f0c5156543c358b370c5f1aedbe7f) Thanks [@thisnick](https://github.com/thisnick)! - Add native Desktop voice and video calling backed by `wechat-call-client`, `wechat-audio`, and the bundled `ffmpeg` binary, including Tauri IPC media channels, live camera preview and self-view, bundled `AgentWechatSoftRing.wav` ringtone, macOS camera/microphone entitlements and usage descriptions, and passive OS incoming-call and group-call notification coordination. Also fail closed on macOS when no camera is reported by FFmpeg instead of falling back to AVFoundation index `0` (which can be a screen capture device), and suppress Windows console windows for FFmpeg subprocesses in both Desktop and `wx`.

- [#654](https://github.com/thisnick/agent-wechat/pull/654) [`cb66b2f`](https://github.com/thisnick/agent-wechat/commit/cb66b2f41cc87b195d3b0a5266c8f30a7fa3668e) Thanks [@thisnick](https://github.com/thisnick)! - Match the gap between the voice and video call buttons in the chat header to the rest of the header toolbar across desktop, narrow, and compact layouts. Also drain all ready nonblocking PulseAudio mainloop events per audio poll on Linux so multiplexed capture and playback do not stall into playback queue overflows.

- [#666](https://github.com/thisnick/agent-wechat/pull/666) [`ee575c1`](https://github.com/thisnick/agent-wechat/commit/ee575c14f2813cd8b01db5bcffcd1f38ea8a81e7) Thanks [@thisnick](https://github.com/thisnick)! - Fix VoIP relay check-in failing on IPv6 addresses and add dual-stack IPv4/IPv6 relay support across direct audio, direct video, and conference calls (#662).

  - Accept IPv4, IPv6, or empty strings (up to 45 bytes) in `RelayS2CCheckinResp` `clientIpStr` (field 12) and `svrIpStr` (field 13), preserving the learned text verbatim and setting the numeric IPv4 fields to `0` for IPv6/empty values matching the official client while keeping UDP pinned to the actual relay endpoint.
  - Add end-to-end dual-stack IPv4/IPv6 UDP relay selection and transport (`SelectedRelay::endpoint`, `TwoRttRelay::new`, `TwoRttRelay::receive` now take/expose `std::net::SocketAddr`), strategy candidate enumeration with local route probing and legacy `Strategy.udp_addrs` fallback, and 1-RTT `merge_mode` (`is_merged_response`) support with 2-RTT fallback.
  - Classify relay handshake errors as `relay_setup_failed` and record `call-media-diagnostic` for incoming direct calls as well as outgoing direct calls.
  - Breaking Rust crate change in `wechat-protocol`: `SelectedRelay::endpoint`, `TwoRttRelay::new`, and `TwoRttRelay::receive` now use `std::net::SocketAddr` instead of `std::net::SocketAddrV4`.

- [#669](https://github.com/thisnick/agent-wechat/pull/669) [`72c6055`](https://github.com/thisnick/agent-wechat/commit/72c6055abac1eaff737cc431f9e4288d4aa7a3a4) Thanks [@thisnick](https://github.com/thisnick)! - Fix incoming direct video calls failing to receive and decode remote video.

  - Send `mode.av_status()` (`3` for video, `1` for voice) in `AckReq` field 13, set `group` field 7 (`member_flag`) to `1` after `AckRsp` on incoming joins, and send `network_type = 4` in `RelayCheckIn` field 13 so peers stream video on incoming direct video calls.
  - Buffer non-check-in datagrams arriving during the UDP relay handshake (`connect_relay_with_early`) and match the 200 ms check-in retransmit interval so incoming video frame #0 IDR bursts are preserved instead of discarded.
  - Stop dropping real RSM video packets whose `EncFecHeader` byte 13 bit 4 (`0x10`) bandwidth-probe flag is set (mobile H.264 IDR keyframe packets carry this bit alongside valid SPS/PPS/IDR bytes), while keeping `f_tot_pkts == 0 || f_pkt_idx == 0 || s_per_group == 0` filtering for degenerate/padding-only headers.
  - Advertise `HW265` (`0x04` and fields 21/22) plus standard video feature bits (`0x3f9d`, excluding proprietary `Vcodec1`/`MixVcodec1`), accept `extension_byte <= 2` on `0x20`/`0x40` video packets, send the initial `0x70` control probe after relay Ready, align `encode_p2s` with the nested `inner.f1` + `inner.f3.f1` wire layout, and encode 64-bit `lost_point_seq` and `force` in `encode_irequest_with_force`.

- [#674](https://github.com/thisnick/agent-wechat/pull/674) [`a59d3ab`](https://github.com/thisnick/agent-wechat/commit/a59d3ab67274c74070f49f926b8b74443cb1f36c) Thanks [@thisnick](https://github.com/thisnick)! - Improve direct video call startup and keyframe recovery, including camera-off answers.

  - Cache the latest contiguous inbound video GOP (or latest JPEG frame) per active receive track in `CallService` and replay it immediately when a client attaches its media socket (`attach_media`), eliminating the early-keyframe drop race between call connection and media WebSocket setup; if pre-attach frames arrived without a contiguous keyframe, trigger `request_video_keyframe` immediately on attach.
  - Apply receive P-frame loss gating and cached VPS/SPS/PPS parameter-set prepending to passthrough (`H.264`/`H.265`) tracks as well as transcoded tracks, so passthrough WebCodecs/H.264 decoders do not stall on unreferenced P-frames or bare recovery IDRs.
  - Join and invite direct video calls with the video status bit set (`av_status = 3`) even when `cameraEnabled` is `false` (while keeping local camera send inactive) so the relay forwards initial keyframe requests, then send `SwitchAV` to clear the camera bit once the first remote frame arrives or the startup grace window elapses.
  - Send unforced (`force = false`) direct-call `0x66` `IRequest` packets by default so remote hardware encoders run their keyframe-request callback, escalating to `force = true` after unanswered retries and pacing retries at 1000 ms.

- [#676](https://github.com/thisnick/agent-wechat/pull/676) [`9b47c28`](https://github.com/thisnick/agent-wechat/commit/9b47c28ecd88826b013e33c4ffbf6f7eb51b8de8) Thanks [@thisnick](https://github.com/thisnick)! - Fix incoming MP/iLink RSM video keyframe parity decoding and out-of-order FEC reassembly.

  - Sum the three wire RS parity fields (`r_lo2 + r_mid2 + r_hi4`, max 21) additively instead of bit-shifting them (`r_lo2 | (r_mid2 << 2) | (r_hi4 << 4)`), matching `s_per_group` and `pkg_idx_in_group`. Bit-shifting inflated high-parity keyframes (`r >= 10`) past `MAX_FEC_PARITY (64)` so every keyframe packet was silently dropped even without packet loss, and corrupted `r = 4..9` RS erasure recovery.
  - Hold completed newer frames in a bounded in-order ready queue while an older incomplete keyframe (up to 4 frames) or FEC-protected P-frame (up to 2 frames) is still receiving paced packets or parity, instead of immediately evicting the older frame when a smaller subsequent P-frame completes first, and expose `RsmVideoReassembler::pop_ready` / `ConferenceReceiver::pop_ready_video` so callers drain all newly unblocked frames without pipeline lag. Completed recovery keyframes continue to evict strictly older incomplete assemblies immediately.
  - Expand bounded keyframe, FEC recovery, drop, and ingest-error logging under `WX_CALL_VIDEO_TRACE=1`.

- [#679](https://github.com/thisnick/agent-wechat/pull/679) [`e195410`](https://github.com/thisnick/agent-wechat/commit/e1954100cb43ed991081730a7c716d52da809057) Thanks [@thisnick](https://github.com/thisnick)! - Improve incoming video call keyframe recovery under packet loss, add direct ringing relay pre-connect, and clean up conference remote-end teardown.

  - Track missing 16-bit `pkg_seq` ranges on direct and conference incoming video streams and send bounded `0x06` ARQ/NACK retransmission requests matched to the active `Live96`/`Live98` relay framing, report live `0x0b` MP P2S video/link telemetry (separating received `recv_fps` from playable `play_fps` and reporting heavy freeze while awaiting initial or post-drop keyframe sync so QoS servers trigger `u8IRequestFlag` on hardware H.264 peers), and send immediate forced `0x66` `IRequest` recovery before the first self-contained keyframe arrives.
  - Reassemble 1D multi-group RSM video frames whose trailing FEC group carries fewer source packets than group 0, and recover 2D multi-group frames across full-group loss via vertical Reed-Solomon parity.
  - Advertise the video transport capability bit (`1 << 17`) in `Cap11` field 7 on video offers while leaving audio-only offers unchanged.
  - Bound mid-stream post-drop P-frame holds to 1200 ms on initialized video streams so playback resumes with periodic background keyframe requests if a peer drops recovery IDRs, while still requiring a fresh IDR after a transcoder reset.
  - Pre-connect the incoming direct UDP relay during the ringing phase when `ConfAck` returns relay candidates, buffering early post-Ready packets (such as initial `seq = 0` keyframes) and handing off a fresh matching socket to the media session on `Join`.
  - Require a startup grace window before resetting an FFmpeg receive transcoder for zero output, drain transcoder output during synchronous early-conference replay, and clear stale conference cache entries when a track ends.
  - Reconcile early-announced conference tracks, exit the conference receive control loop promptly when all remote members leave, and extend the CLI media-closed-before-control-end grace window so remote conference teardown reports clean completion instead of `termination outcome unknown`.

- [#661](https://github.com/thisnick/agent-wechat/pull/661) [`c38356d`](https://github.com/thisnick/agent-wechat/commit/c38356da36129e6dc5fc8323d1afc5c81575d00c) Thanks [@thisnick](https://github.com/thisnick)! - Fix video calling orientation, conference join/create reliability, local preview smoothness, incoming CLI/transcoded video recovery, and OpenClaw call-end media teardown:

  - Pre-rotate outgoing call video 90° CCW across native capture (`LocalVideoCapture`), browser WebCodecs H.264, and daemon TX transcoding while signaling wire `orientation = 1` (+90° CW) in both `EncFecHeader` and `workMode = 3` virtual-frame metadata packets (`pkg_seq = 0`, `hdr[12] = 0x07`, `hdr[15] = 0x00`, `VideoPktExtHeader` fields `1..=9` and `16` with `f2 = 0`), with desktop `SelfViewDecoder` undoing the rotation for upright local self-view so outgoing video displays upright on Android, iOS/iPadOS, Official Linux, and native clients.
  - Fix conference media mutex starvation by releasing the conference roster lock before media encoding/decoding and UDP reads, allow `connected()` to race ahead of `Admitted` without regressing state, accept initial `sequence = 0` and proto3-omitted zero values in `AVMemberList`, preserve conference `video_flags = 100`, add periodic UDP relay check-in retransmits and bounded `SubscribeVideo` retries, and hide the desktop self-view corner tile until the call is connected.
  - Reduce desktop camera preview and in-call self-view lag with event-driven drop-oldest MJPEG capture (`480x360 @ 24 fps`, `-fflags nobuffer -flags low_delay`), low-latency single-threaded `SelfViewDecoder` without `fps=10` rate-conversion buffering, and single-in-flight `createImageBitmap` canvas coalescing.
  - Prevent incoming transcoded video (`wx calls monitor` / JPEG clients) from stalling on `Waiting for video...` by caching codec parameter sets (`VPS`/`SPS`/`PPS`), requiring parameter sets before latching the keyframe gate, resetting exited or stalled FFmpeg transcoders, upgrading `wechat-calls` JPEG extraction to segment-aware marker scanning, tracking the peer's observed `stream_id` for `IRequest`, and sending bounded initial keyframe requests.
  - Avoid spurious `needs_review` escalation in OpenClaw `CallsService` when `media_closed` races slightly ahead of a concurrent `call.state(ended)` control event.

- [#663](https://github.com/thisnick/agent-wechat/pull/663) [`a36a58f`](https://github.com/thisnick/agent-wechat/commit/a36a58fbc79e51ca3c54320c0e557294a2b86aef) Thanks [@thisnick](https://github.com/thisnick)! - Improve native video calling across desktop UI, `wx calls`, and daemon transcoding:

  - Render local self-capture directly inside the local participant's conference grid tile (with local speaking, mute, and camera indicators), hide the redundant corner self-view overlay when the self tile is visible, avoid duplicating the local participant in the conference roster drawer, and raise desktop self-view resolution to 640x480 without `-fflags nobuffer` IDR drops.
  - Fix incoming transcoded MJPEG video stalling on `Waiting for video...` under FFmpeg 7.1/8.0 (such as Homebrew FFmpeg on macOS) by explicitly converting MJPEG encoder frames to full-range YUV (`out_range=full`, `-strict unofficial -pix_fmt yuv420p -color_range pc`), forwarding control-socket track events into `wx calls` video reception, and using per-track latest-frame decoding. Also normalize WebSocket close teardown errors so `wx calls` does not print raw `Sending after closing is not allowed` errors.
  - Reduce desktop video lag, choppiness, and macroblocking by dropping unreferenced P-frames after packet/queue loss until the next IDR keyframe (including carrying eviction drop flags across multi-packet RSM reassembly), replacing the 16-frame FIFO JPEG transcoder buffer with a latest-frame slot and AUD frame flushing, keeping receive queues shallow for independent JPEG frames (2) while preserving deeper bursts for inter-frame H.264/H.265 tracks (16), skipping SQLite `spawn_blocking` grant lookups for owner bearer tokens on media frames, pacing desktop WebView JPEG IPC with `requestAnimationFrame` acknowledgements, and deduplicating steady-state audio level updates.

- [#650](https://github.com/thisnick/agent-wechat/pull/650) [`514baf5`](https://github.com/thisnick/agent-wechat/commit/514baf59fc2bc9c08c33ad90719e1a99a623f57c) Thanks [@thisnick](https://github.com/thisnick)! - Open received stickers served by the Tencent `vweixinf.tc.qq.com` sticker download endpoint.

## 3.0.0-beta.6

### Patch Changes

- [#676](https://github.com/thisnick/agent-wechat/pull/676) [`9b47c28`](https://github.com/thisnick/agent-wechat/commit/9b47c28ecd88826b013e33c4ffbf6f7eb51b8de8) Thanks [@thisnick](https://github.com/thisnick)! - Fix incoming MP/iLink RSM video keyframe parity decoding and out-of-order FEC reassembly.

  - Sum the three wire RS parity fields (`r_lo2 + r_mid2 + r_hi4`, max 21) additively instead of bit-shifting them (`r_lo2 | (r_mid2 << 2) | (r_hi4 << 4)`), matching `s_per_group` and `pkg_idx_in_group`. Bit-shifting inflated high-parity keyframes (`r >= 10`) past `MAX_FEC_PARITY (64)` so every keyframe packet was silently dropped even without packet loss, and corrupted `r = 4..9` RS erasure recovery.
  - Hold completed newer frames in a bounded in-order ready queue while an older incomplete keyframe (up to 4 frames) or FEC-protected P-frame (up to 2 frames) is still receiving paced packets or parity, instead of immediately evicting the older frame when a smaller subsequent P-frame completes first, and expose `RsmVideoReassembler::pop_ready` / `ConferenceReceiver::pop_ready_video` so callers drain all newly unblocked frames without pipeline lag. Completed recovery keyframes continue to evict strictly older incomplete assemblies immediately.
  - Expand bounded keyframe, FEC recovery, drop, and ingest-error logging under `WX_CALL_VIDEO_TRACE=1`.

- [#679](https://github.com/thisnick/agent-wechat/pull/679) [`e195410`](https://github.com/thisnick/agent-wechat/commit/e1954100cb43ed991081730a7c716d52da809057) Thanks [@thisnick](https://github.com/thisnick)! - Improve incoming video call keyframe recovery under packet loss, add direct ringing relay pre-connect, and clean up conference remote-end teardown.

  - Track missing 16-bit `pkg_seq` ranges on direct and conference incoming video streams and send bounded `0x06` ARQ/NACK retransmission requests matched to the active `Live96`/`Live98` relay framing, report live `0x0b` MP P2S video/link telemetry (separating received `recv_fps` from playable `play_fps` and reporting heavy freeze while awaiting initial or post-drop keyframe sync so QoS servers trigger `u8IRequestFlag` on hardware H.264 peers), and send immediate forced `0x66` `IRequest` recovery before the first self-contained keyframe arrives.
  - Reassemble 1D multi-group RSM video frames whose trailing FEC group carries fewer source packets than group 0, and recover 2D multi-group frames across full-group loss via vertical Reed-Solomon parity.
  - Advertise the video transport capability bit (`1 << 17`) in `Cap11` field 7 on video offers while leaving audio-only offers unchanged.
  - Bound mid-stream post-drop P-frame holds to 1200 ms on initialized video streams so playback resumes with periodic background keyframe requests if a peer drops recovery IDRs, while still requiring a fresh IDR after a transcoder reset.
  - Pre-connect the incoming direct UDP relay during the ringing phase when `ConfAck` returns relay candidates, buffering early post-Ready packets (such as initial `seq = 0` keyframes) and handing off a fresh matching socket to the media session on `Join`.
  - Require a startup grace window before resetting an FFmpeg receive transcoder for zero output, drain transcoder output during synchronous early-conference replay, and clear stale conference cache entries when a track ends.
  - Reconcile early-announced conference tracks, exit the conference receive control loop promptly when all remote members leave, and extend the CLI media-closed-before-control-end grace window so remote conference teardown reports clean completion instead of `termination outcome unknown`.

## 3.0.0-beta.5

### Patch Changes

- [#674](https://github.com/thisnick/agent-wechat/pull/674) [`a59d3ab`](https://github.com/thisnick/agent-wechat/commit/a59d3ab67274c74070f49f926b8b74443cb1f36c) Thanks [@thisnick](https://github.com/thisnick)! - Improve direct video call startup and keyframe recovery, including camera-off answers.

  - Cache the latest contiguous inbound video GOP (or latest JPEG frame) per active receive track in `CallService` and replay it immediately when a client attaches its media socket (`attach_media`), eliminating the early-keyframe drop race between call connection and media WebSocket setup; if pre-attach frames arrived without a contiguous keyframe, trigger `request_video_keyframe` immediately on attach.
  - Apply receive P-frame loss gating and cached VPS/SPS/PPS parameter-set prepending to passthrough (`H.264`/`H.265`) tracks as well as transcoded tracks, so passthrough WebCodecs/H.264 decoders do not stall on unreferenced P-frames or bare recovery IDRs.
  - Join and invite direct video calls with the video status bit set (`av_status = 3`) even when `cameraEnabled` is `false` (while keeping local camera send inactive) so the relay forwards initial keyframe requests, then send `SwitchAV` to clear the camera bit once the first remote frame arrives or the startup grace window elapses.
  - Send unforced (`force = false`) direct-call `0x66` `IRequest` packets by default so remote hardware encoders run their keyframe-request callback, escalating to `force = true` after unanswered retries and pacing retries at 1000 ms.

## 3.0.0-beta.4

### Patch Changes

- [#669](https://github.com/thisnick/agent-wechat/pull/669) [`72c6055`](https://github.com/thisnick/agent-wechat/commit/72c6055abac1eaff737cc431f9e4288d4aa7a3a4) Thanks [@thisnick](https://github.com/thisnick)! - Fix incoming direct video calls failing to receive and decode remote video.

  - Send `mode.av_status()` (`3` for video, `1` for voice) in `AckReq` field 13, set `group` field 7 (`member_flag`) to `1` after `AckRsp` on incoming joins, and send `network_type = 4` in `RelayCheckIn` field 13 so peers stream video on incoming direct video calls.
  - Buffer non-check-in datagrams arriving during the UDP relay handshake (`connect_relay_with_early`) and match the 200 ms check-in retransmit interval so incoming video frame #0 IDR bursts are preserved instead of discarded.
  - Stop dropping real RSM video packets whose `EncFecHeader` byte 13 bit 4 (`0x10`) bandwidth-probe flag is set (mobile H.264 IDR keyframe packets carry this bit alongside valid SPS/PPS/IDR bytes), while keeping `f_tot_pkts == 0 || f_pkt_idx == 0 || s_per_group == 0` filtering for degenerate/padding-only headers.
  - Advertise `HW265` (`0x04` and fields 21/22) plus standard video feature bits (`0x3f9d`, excluding proprietary `Vcodec1`/`MixVcodec1`), accept `extension_byte <= 2` on `0x20`/`0x40` video packets, send the initial `0x70` control probe after relay Ready, align `encode_p2s` with the nested `inner.f1` + `inner.f3.f1` wire layout, and encode 64-bit `lost_point_seq` and `force` in `encode_irequest_with_force`.

## 3.0.0-beta.3

### Patch Changes

- [#666](https://github.com/thisnick/agent-wechat/pull/666) [`ee575c1`](https://github.com/thisnick/agent-wechat/commit/ee575c14f2813cd8b01db5bcffcd1f38ea8a81e7) Thanks [@thisnick](https://github.com/thisnick)! - Fix VoIP relay check-in failing on IPv6 addresses and add dual-stack IPv4/IPv6 relay support across direct audio, direct video, and conference calls (#662).

  - Accept IPv4, IPv6, or empty strings (up to 45 bytes) in `RelayS2CCheckinResp` `clientIpStr` (field 12) and `svrIpStr` (field 13), preserving the learned text verbatim and setting the numeric IPv4 fields to `0` for IPv6/empty values matching the official client while keeping UDP pinned to the actual relay endpoint.
  - Add end-to-end dual-stack IPv4/IPv6 UDP relay selection and transport (`SelectedRelay::endpoint`, `TwoRttRelay::new`, `TwoRttRelay::receive` now take/expose `std::net::SocketAddr`), strategy candidate enumeration with local route probing and legacy `Strategy.udp_addrs` fallback, and 1-RTT `merge_mode` (`is_merged_response`) support with 2-RTT fallback.
  - Classify relay handshake errors as `relay_setup_failed` and record `call-media-diagnostic` for incoming direct calls as well as outgoing direct calls.
  - Breaking Rust crate change in `wechat-protocol`: `SelectedRelay::endpoint`, `TwoRttRelay::new`, and `TwoRttRelay::receive` now use `std::net::SocketAddr` instead of `std::net::SocketAddrV4`.

## 3.0.0-beta.2

### Patch Changes

- [#663](https://github.com/thisnick/agent-wechat/pull/663) [`a36a58f`](https://github.com/thisnick/agent-wechat/commit/a36a58fbc79e51ca3c54320c0e557294a2b86aef) Thanks [@thisnick](https://github.com/thisnick)! - Improve native video calling across desktop UI, `wx calls`, and daemon transcoding:

  - Render local self-capture directly inside the local participant's conference grid tile (with local speaking, mute, and camera indicators), hide the redundant corner self-view overlay when the self tile is visible, avoid duplicating the local participant in the conference roster drawer, and raise desktop self-view resolution to 640x480 without `-fflags nobuffer` IDR drops.
  - Fix incoming transcoded MJPEG video stalling on `Waiting for video...` under FFmpeg 7.1/8.0 (such as Homebrew FFmpeg on macOS) by explicitly converting MJPEG encoder frames to full-range YUV (`out_range=full`, `-strict unofficial -pix_fmt yuv420p -color_range pc`), forwarding control-socket track events into `wx calls` video reception, and using per-track latest-frame decoding. Also normalize WebSocket close teardown errors so `wx calls` does not print raw `Sending after closing is not allowed` errors.
  - Reduce desktop video lag, choppiness, and macroblocking by dropping unreferenced P-frames after packet/queue loss until the next IDR keyframe (including carrying eviction drop flags across multi-packet RSM reassembly), replacing the 16-frame FIFO JPEG transcoder buffer with a latest-frame slot and AUD frame flushing, keeping receive queues shallow for independent JPEG frames (2) while preserving deeper bursts for inter-frame H.264/H.265 tracks (16), skipping SQLite `spawn_blocking` grant lookups for owner bearer tokens on media frames, pacing desktop WebView JPEG IPC with `requestAnimationFrame` acknowledgements, and deduplicating steady-state audio level updates.

## 3.0.0-beta.1

### Minor Changes

- [#660](https://github.com/thisnick/agent-wechat/pull/660) [`7c2fa97`](https://github.com/thisnick/agent-wechat/commit/7c2fa97ac5569d66336e87a5280eafe536a69067) Thanks [@thisnick](https://github.com/thisnick)! - Support downloading Enterprise WeChat (WeCom) encrypted HTTP media (`tpurl`, `tphdurl`, `tpthumburl`, `tpvideourl`) for images, files, videos, stickers, quoted WeCom stickers, and `@im.chatroom` external groups (including live sync projection).

### Patch Changes

- [#653](https://github.com/thisnick/agent-wechat/pull/653) [`e70b27a`](https://github.com/thisnick/agent-wechat/commit/e70b27ae1286fcdae13a79cce1b54908e8acacf1) Thanks [@thisnick](https://github.com/thisnick)! - Expand oversized merged-forward chat history cards arriving as app message subtype `40` (`49:40`) in place, and show an explicit unavailable fallback when expansion cannot complete.

  - Add CGI `221` (`downloadappattach`) chunked download support to `wechat-protocol` (`AppAttachRequest`, `AppAttachChunk`, `download_app_attach_chunk`, `Service::AppAttachment`) and in-place subtype-`40` expansion updates to `wechat-profile` (`AppMessageExpansion`, `apply_app_message_expansion`).
  - Automatically download and expand incoming `49:40` messages in `wechat-core`, rewriting the official `Msg_*` row to its inner subtype (such as `49:19`) and emitting `message.updated` if a later retry succeeds after an initial failure.
  - Render unexpanded `49:40` forwarded cards with an explicit `[Chat History unavailable]` fallback instead of `body: null` across the daemon API, OpenClaw extension, and browser client UI, and allow quoting expanded `49:19` cards up to the 1 MiB forwarded-XML limit.

- [#654](https://github.com/thisnick/agent-wechat/pull/654) [`cb66b2f`](https://github.com/thisnick/agent-wechat/commit/cb66b2f41cc87b195d3b0a5266c8f30a7fa3668e) Thanks [@thisnick](https://github.com/thisnick)! - Match the gap between the voice and video call buttons in the chat header to the rest of the header toolbar across desktop, narrow, and compact layouts. Also drain all ready nonblocking PulseAudio mainloop events per audio poll on Linux so multiplexed capture and playback do not stall into playback queue overflows.

- [#661](https://github.com/thisnick/agent-wechat/pull/661) [`c38356d`](https://github.com/thisnick/agent-wechat/commit/c38356da36129e6dc5fc8323d1afc5c81575d00c) Thanks [@thisnick](https://github.com/thisnick)! - Fix video calling orientation, conference join/create reliability, local preview smoothness, incoming CLI/transcoded video recovery, and OpenClaw call-end media teardown:

  - Pre-rotate outgoing call video 90° CCW across native capture (`LocalVideoCapture`), browser WebCodecs H.264, and daemon TX transcoding while signaling wire `orientation = 1` (+90° CW) in both `EncFecHeader` and `workMode = 3` virtual-frame metadata packets (`pkg_seq = 0`, `hdr[12] = 0x07`, `hdr[15] = 0x00`, `VideoPktExtHeader` fields `1..=9` and `16` with `f2 = 0`), with desktop `SelfViewDecoder` undoing the rotation for upright local self-view so outgoing video displays upright on Android, iOS/iPadOS, Official Linux, and native clients.
  - Fix conference media mutex starvation by releasing the conference roster lock before media encoding/decoding and UDP reads, allow `connected()` to race ahead of `Admitted` without regressing state, accept initial `sequence = 0` and proto3-omitted zero values in `AVMemberList`, preserve conference `video_flags = 100`, add periodic UDP relay check-in retransmits and bounded `SubscribeVideo` retries, and hide the desktop self-view corner tile until the call is connected.
  - Reduce desktop camera preview and in-call self-view lag with event-driven drop-oldest MJPEG capture (`480x360 @ 24 fps`, `-fflags nobuffer -flags low_delay`), low-latency single-threaded `SelfViewDecoder` without `fps=10` rate-conversion buffering, and single-in-flight `createImageBitmap` canvas coalescing.
  - Prevent incoming transcoded video (`wx calls monitor` / JPEG clients) from stalling on `Waiting for video...` by caching codec parameter sets (`VPS`/`SPS`/`PPS`), requiring parameter sets before latching the keyframe gate, resetting exited or stalled FFmpeg transcoders, upgrading `wechat-calls` JPEG extraction to segment-aware marker scanning, tracking the peer's observed `stream_id` for `IRequest`, and sending bounded initial keyframe requests.
  - Avoid spurious `needs_review` escalation in OpenClaw `CallsService` when `media_closed` races slightly ahead of a concurrent `call.state(ended)` control event.

## 3.0.0-beta.0

### Major Changes

- [#635](https://github.com/thisnick/agent-wechat/pull/635) [`d74e89f`](https://github.com/thisnick/agent-wechat/commit/d74e89f2f5ed5258eba62aa2288059a911edf0d7) Thanks [@thisnick](https://github.com/thisnick)! - Add native direct and conference video calling and move call WebSockets to protocol version 3.

  - Upgrade the call control and media WebSocket protocol from version 2 to version 3. Media WebSockets now carry binary `WXCM` v3 frames (36-byte big-endian header) for both PCM audio and video (`h265`, `h264`, `jpeg`) instead of base64 JSON audio frames, and support single-use `?ticket=` authentication from `POST /v1/accounts/{account}/calls/tickets` alongside `Authorization: Bearer`. Older v2 clients are rejected with `unsupported_protocol_version`; upgrade the daemon, `wx` CLI, `@agent-wechat/shared` SDK, and OpenClaw plugin together.
  - Add direct (`voip-2p`) and conference (`voip-mt`) video calling to the native Rust daemon (`wechat-protocol`, `wechat-calls`, `wechat-core`, `wechat-api`), including standard H.265/H.264 pass-through and FFmpeg transcoding fallback, mid-call camera toggling, automatic conference video subscription, RSM video packetization/reassembly with GF(2^8) Reed-Solomon FEC recovery, and orientation metadata propagation.
  - Breaking Rust crate change in `wechat-protocol`: add `CallOperation::Subscribe` to the exhaustive `CallOperation` enum.
  - Extend `wx calls` (`dial`, `answer`, `monitor`, `conference start/join`, `devices`, `status`) with `--video`, `--camera`, `--camera-off`, and `--muted`, live mid-call camera toggling (`v`), inline 24-bit TrueColor half-block terminal video preview, FFmpeg camera capture (`auto`, `off`, `test`, `file:<path>`, or a device path/name), and smoother microphone/speaker playout jitter handling.
  - Update `@agent-wechat/shared` with Calls Protocol v3 (`WXCM` binary audio/video codecs, `NativeWeChatClient.issueCallTicket()`, `NativeCallsClient.setCamera()`, `NativeCallMediaClient.requestKeyframe()`, and video capabilities), and upgrade the OpenClaw plugin's voice calling client to protocol v3 (audio-only).

### Minor Changes

- [#642](https://github.com/thisnick/agent-wechat/pull/642) [`11c3d1c`](https://github.com/thisnick/agent-wechat/commit/11c3d1cbdce2c99dbdf783b334598f6bb7284684) Thanks [@thisnick](https://github.com/thisnick)! - Extract shared Calls Protocol v3 contracts and native audio/video media client crates (`wechat-call-contracts` and `wechat-call-client`), add macOS CoreAudio device enumeration and explicit device selection in `wechat-audio`, and add macOS/Windows FFmpeg camera listing so both `wx calls` and desktop share one media implementation.

### Patch Changes

- [#648](https://github.com/thisnick/agent-wechat/pull/648) [`3c7803d`](https://github.com/thisnick/agent-wechat/commit/3c7803d82c7f0c5156543c358b370c5f1aedbe7f) Thanks [@thisnick](https://github.com/thisnick)! - Add native Desktop voice and video calling backed by `wechat-call-client`, `wechat-audio`, and the bundled `ffmpeg` binary, including Tauri IPC media channels, live camera preview and self-view, bundled `AgentWechatSoftRing.wav` ringtone, macOS camera/microphone entitlements and usage descriptions, and passive OS incoming-call and group-call notification coordination. Also fail closed on macOS when no camera is reported by FFmpeg instead of falling back to AVFoundation index `0` (which can be a screen capture device), and suppress Windows console windows for FFmpeg subprocesses in both Desktop and `wx`.

- [#650](https://github.com/thisnick/agent-wechat/pull/650) [`514baf5`](https://github.com/thisnick/agent-wechat/commit/514baf59fc2bc9c08c33ad90719e1a99a623f57c) Thanks [@thisnick](https://github.com/thisnick)! - Open received stickers served by the Tencent `vweixinf.tc.qq.com` sticker download endpoint.

## 2.9.0

### Minor Changes

- [#623](https://github.com/thisnick/agent-wechat/pull/623) [`265bd45`](https://github.com/thisnick/agent-wechat/commit/265bd4554c03e1436cc0c07c7e3de94aaafa1271) Thanks [@thisnick](https://github.com/thisnick)! - Stop letting commands the daemon can't apply hold back the sync position.

  - **Skipped, not blocked.** A sync command this build can't apply no longer keeps its batch blocked. This covers status and system controls with no supported effect (including session exit, status opcode 5), updates to your own profile, unknown commands, and message types the profile writer doesn't support, such as contact cards. Deleting an existing contact through an unsupported path, and a recall in a form the daemon doesn't accept, still wait, so neither leaves stale content behind. The daemon applies whatever it supports first; a chat-open or chat-exit notice still clears unread state. Then it keeps the command's raw bytes, emits `account.control_observed` with `projection: "skipped"` and a label of its kind, and lets the batch finish, so the profile's saved sync position moves on. The raw bytes and a note of what was skipped are kept, so a later version can apply them; `wx store usage` lists them under `skippedControls`.
  - **Still waiting.** A command that waits on other local work, such as a group refresh, sticker reconciliation or a contact update with unresolved fields, still holds its batch and emits `projection.blocked`.
  - **Old blocked batches retry on start.** When the daemon starts, it replays batches an earlier version left blocked, the same way `wx store recover-projection` does, so they finish without a manual step.

### Patch Changes

- [#630](https://github.com/thisnick/agent-wechat/pull/630) [`997b28e`](https://github.com/thisnick/agent-wechat/commit/997b28e934afacbdcdbea8f79c790090b3d90689) Thanks [@thisnick](https://github.com/thisnick)! - Acknowledge sync updates whose follow-up is local work, and finish them in the background, so they no longer hold back the sync position.

  - **Group changes** are acknowledged as soon as their fields are saved. The group refresh that fetches the group's members and announcement runs separately and writes them when it succeeds. A refresh that has given up no longer holds the update forever.
  - **Contact changes** with fields whose order the daemon can't establish, or with field controls it can't read, are acknowledged. One exact lookup of the contact is queued; it refreshes the contact's other fields and a controlled remark. A controlled flag keeps its saved value, and uncertain mute and pin state still keeps notifications suppressed until a newer known update arrives.
  - **An older pinned-chat change** that a newer one superseded is acknowledged without applying it, and the contact is looked up again.
  - **Sticker sync notices** are acknowledged at once. Sticker reconciliation still runs after the sync.
  - **A message already saved under a different time** is finished without writing a second row (label `message_already_in_profile`).
  - **A business-account record the profile writer refuses** (for example no contact type for a new row) is skipped with its raw bytes kept (label `business_contact_unwritable`).
  - **Diagnostics.** A `projection.blocked` entry for a plain error now includes `errorCode` when the error is an identifier-shaped code.

- [#620](https://github.com/thisnick/agent-wechat/pull/620) [`c27fe1c`](https://github.com/thisnick/agent-wechat/commit/c27fe1cad90158e36d4c1a777b0410acb4568c1b) Thanks [@thisnick](https://github.com/thisnick)! - Complete the recorded WeChatOut, UpdateWxaUsageListNotify and deleteMessages sync controls so they no longer hold a sync batch after the other commands have applied.

  After recovery, `wx store usage` counts only the commands that still block a batch.

- [#612](https://github.com/thisnick/agent-wechat/pull/612) [`309f731`](https://github.com/thisnick/agent-wechat/commit/309f73192979ddf6f90eb870d34509b9cf617e59) Thanks [@thisnick](https://github.com/thisnick)! - When signing in to an existing account fails, or its phone prompt goes unanswered or is declined, without showing a QR code, the sign-in screen now offers **Sign in with a QR code instead** under **Try again**. It skips the saved sign-in and shows a QR code for the same account, so the account keeps its chats, like `wx auth login --force-qr`. Before, **Try again** only repeated the saved sign-in, and **Add WeChat account** created a new, empty account.

  A failed sign-in's result now names the step WeChat refused and the code it returned, in `service` and `serviceCode`, when WeChat returned one. The sign-in screen shows them on a **Details** line.

- [#616](https://github.com/thisnick/agent-wechat/pull/616) [`b7ff268`](https://github.com/thisnick/agent-wechat/commit/b7ff268f2ece94c7cb04a8f459addc9ec0f2259a) Thanks [@thisnick](https://github.com/thisnick)! - Apply status controls the official client has no handler for, and stop keeping expired sticker store previews.

  - **Status controls without a handler.** A type-51 status control now completes when every operation in it uses an ID the official Linux client has no handler for (anything other than 1, 2, 4, 5, 7, 9, 11, 13, 14 and 21), whatever the operation contains or who sent it. Before, only the recorded forms of opcodes 3, 15, 16 and 23 completed, so other forms such as opcode 24 kept their sync batch blocked. A control that also carries an operation with a handler still blocks.
  - **Sticker store previews.** Pack icons, covers and sticker thumbnails listed from the sticker store are removed from `control.sqlite` once their one-day window ends, unless a download for them is queued or running. Reading a removed preview returns `not_found` (404), as an expired one could no longer be downloaded or read anyway; browsing the store again lists new ones. Before, each day's listing added rows that were never removed.

- [#627](https://github.com/thisnick/agent-wechat/pull/627) [`325d400`](https://github.com/thisnick/agent-wechat/commit/325d40031b4d6dd2e8e05034fa92c70ea363aaaa) Thanks [@thisnick](https://github.com/thisnick)! - **Behavior change for scripts:** without `--after`, event watches and listings no longer start at cursor 0. Pass `--after 0` to keep the old behavior.

  `wx events watch`, `wx events --watch` and `wx messages watch` now start from the newest event when you don't pass `--after`. Before, they started at cursor 0, and on an account with more than 10,000 events, which is more than the daemon keeps, they failed immediately with `event_cursor_expired`. A cursor file still takes priority. A new cursor file is now written as soon as the watch connects, so the next run resumes from that point even if no event arrived.

  `wx events list` and `wx events` without `--after` now show the most recent events instead of the oldest ones.

  An explicit `--after` or a saved cursor that is older than the kept events still fails, now with a message that says so and how to start from the newest event.

  The daemon's `GET /v1/accounts/{account}/events` and `/events/stream` accept `newest=true`: a page holds the most recent events, and the stream sends only events added after it connects. It cannot be combined with `after`.

## 2.8.0

### Patch Changes

- [#558](https://github.com/thisnick/agent-wechat/pull/558) [`75bd2a4`](https://github.com/thisnick/agent-wechat/commit/75bd2a485105f74af8e1386e4290e9aa05f23481) Thanks [@Schatt3n](https://github.com/Schatt3n)! - Let message and contact reads use the account lock between chunks of incoming message replay. Interrupted replay resumes from the saved batch, and the profile checkpoint still waits for pending work to finish.

  A received recall hides the original message during catch-up. The recall event is sent when its command is replayed.

- [#598](https://github.com/thisnick/agent-wechat/pull/598) [`eabe990`](https://github.com/thisnick/agent-wechat/commit/eabe990b84a677d7c2faab7aa6aac30a710b8ec9) Thanks [@thisnick](https://github.com/thisnick)! - Read relationship privacy with contact details and lists using account read access. Open contact cards using those settings, refresh details and privacy together, and preserve unsaved changes when a newer saved version arrives. Privacy edits still require account administrator access.

## 2.7.1

### Patch Changes

- [#592](https://github.com/thisnick/agent-wechat/pull/592) [`cb35c93`](https://github.com/thisnick/agent-wechat/commit/cb35c93f20b07a9faa1c7d017b0d2c6c656e33e3) Thanks [@thisnick](https://github.com/thisnick)! - Fix listing friend requests failing with `profile_unavailable` (409) on profiles the official client wrote. Requests stored with empty (SQL NULL) columns, such as the remark and labels, couldn't be read, so `wx contacts requests list`, `GET contact-requests` and the OpenClaw `wechat_contact_request` tool failed for every request. Empty columns now read as empty text or zero, and accepting, updating or deleting a request keeps an empty column empty unless the change gives it a value, so the stored row keeps its form. New request rows are written as before.

## 2.7.0

### Minor Changes

- [#562](https://github.com/thisnick/agent-wechat/pull/562) [`cc1f5f1`](https://github.com/thisnick/agent-wechat/commit/cc1f5f1b51e04547cb4e2652ee9189fd3432c998) Thanks [@thisnick](https://github.com/thisnick)! - Add relationship privacy reads and versioned contact updates, optional initial privacy for friend requests, and a shared contact detail card with privacy and contact removal. Add CLI contact updates that preserve omitted fields and retain the original merged input for recovery.

- [#570](https://github.com/thisnick/agent-wechat/pull/570) [`3f4247c`](https://github.com/thisnick/agent-wechat/commit/3f4247ce1b1cf648082860a02b598a121ee0344d) Thanks [@thisnick](https://github.com/thisnick)! - Bound the growth of each account's `agent/control.sqlite`. Maintenance now reduces finished sync batches, text and media sends, group and contact changes, recalls and call actions to small receipts. Download records, which hold no payload, are kept. It removes finished metadata receipts, expired pagination views and old duplicate guards, and gives freed space back to the file system. Unfinished, blocked and still-uncertain work keeps its full records.

  Uncertain (`needs_review`) records expire after 7 days, or once more than 100 newer ones exist in the same family. Expiry keeps the record and its unknown outcome but drops its sealed request and reply bytes; nothing is resent. Old receipts are removed after 90 days (text and media sends) or 365 days (group and contact changes and recalls). Their idempotency keys are kept as short digests, so reusing one returns `idempotency_key_expired` (409) instead of starting new work, and reading a removed send, media send job or operation returns `operation_expired` (410).

  The voice fallback now reads the same newest 256 retained message batches as recall evidence, instead of up to 10,000. Add `wx store usage` to show a stopped account's sidecar size, its largest record families and the unfinished work that keeps records whole.

- [#562](https://github.com/thisnick/agent-wechat/pull/562) [`8208b47`](https://github.com/thisnick/agent-wechat/commit/8208b474e2794561f74dafd9d58088c120adedb0) Thanks [@thisnick](https://github.com/thisnick)! - Add account-bound contact discovery and friend request history, sending, acceptance, local history deletion and contact removal through the Rust libraries, HTTP API and CLI. Add optional private-owner OpenClaw contact tools and unified contact, group and message search in the client UI.

### Patch Changes

- [#578](https://github.com/thisnick/agent-wechat/pull/578) [`0627dcf`](https://github.com/thisnick/agent-wechat/commit/0627dcf0a1904251731591bcda479cd7d7fd64fc) Thanks [@thisnick](https://github.com/thisnick)! - Keep blocked sync batches and the event log from growing, and apply more session-entry controls.

  - **Session entry.** A type-51 session-entry control (status opcode 2) now completes for a group or an ordinary contact once its unread clear is written, and for the built-in session holders the official Linux client ignores. Service accounts the official client's account classifier recognizes, `notifymessage`-style aggregates and hidden sessions still keep their batch blocked, because the official client does more for them. Session exit (opcode 5) and the other unmapped controls stay blocked.
  - **Blocked batches.** A blocked batch outside the newest 256 keeps only the commands not yet written to the profile, plus contact records. Each blocked status or system control leaves a small record of its kind and peer type (never the peer), and `wx store usage` lists them under `blockedControls`.
  - **Attachments never downloaded.** Message attachment rows that were listed but never downloaded, and aren't queued for automatic download, are removed after 7 days. Voice rows are kept. Reading one returns `operation_expired` (410) until listing the message's media again recreates it with the same ID.
  - **Event log.** Consecutive `job.updated` events for the same job that differ only in transfer progress replace each other, so the 10,000-event log covers more time. No state is lost: the newest event for each state a job passed through stays.

- [#562](https://github.com/thisnick/agent-wechat/pull/562) [`6de620e`](https://github.com/thisnick/agent-wechat/commit/6de620ee73cc3fad4d2e974f8cb448e4facbe509) Thanks [@thisnick](https://github.com/thisnick)! - Show contact, group and message search results as each source responds, default Contacts search to its contact scope, and simplify the shared contact card with icon details actions, collapsed history and a single contextual footer.

  Report stored contact membership evidence in the existing relation field. Keep unknown people out of the saved-contact list and offer a separate lookup and friend-request review from their contact cards.

  Contact lists now default to confirmed saved friends across the API and CLI. Use the API relation filter or `wx contacts list --all` for other cached people. Exact reads and server discovery are unchanged.

  Local contact search defaults to saved friends. When a query is entered, show other cached people in a separate Other people section. Show server discovery separately under Add someone on WeChat, label friends Contact and confirmed non-contacts Not friends yet, and omit a relationship label when membership is unknown.

  Separate Friends and Other people search tabs, route Contacts + to Other people, page each section independently, and show original dates and times on message matches.

  Limit message-search snippets to two lines while keeping the conversation name, original timestamp and View action visible.

- [#573](https://github.com/thisnick/agent-wechat/pull/573) [`6eac2a5`](https://github.com/thisnick/agent-wechat/commit/6eac2a5512864bc837a064c93ccea5aa1aae403e) Thanks [@thisnick](https://github.com/thisnick)! - Shrink two kinds of encrypted plans in each account's `agent/control.sqlite` that repeated bytes the account already keeps.

  - **Voice notes.** A voice attachment's plan no longer keeps the note's encoded audio when the official profile holds the note; a download reads the profile's copy first and otherwise fetches by server ID as before. Storage maintenance rewrites existing plans the same way, one row at a time, only after the profile returns identical bytes. Media cache repair is unchanged: it uses only owned bytes and never starts a transfer.
  - **Sticker jobs.** A finished pack acquisition among the newest five of its pack keeps only the pack, item IDs, captions and archive locator, which is what adding the pack again reads to reuse its owned archive. Older and failed acquisitions and finished pack, Saved and send jobs drop their plans once nothing reads them: after a day, and only when they are not waiting for a profile write. Their job records and idempotency keys stay. New sticker job plans store raw bytes as base64 text instead of JSON number arrays; earlier plans still read.

  An earlier version can't read sticker job plans written or reduced by this one. After downgrading, an unfinished sticker job or one awaiting a profile write fails, and adding a pack again doesn't reuse an earlier download. Voice plans stay readable.

## 2.6.0

### Minor Changes

- [#541](https://github.com/thisnick/agent-wechat/pull/541) [`49d3614`](https://github.com/thisnick/agent-wechat/commit/49d36143a1b7dd5e4f11330b6ef12e86eea40ca1) Thanks [@thisnick](https://github.com/thisnick)! - The desktop app's local hub now runs only while the app needs it. It runs while **This device** is selected and stops when you switch to another hub, unless the new **Settings → Keep this device’s hub running** option is on; turn that on if the `wx` command or another app used this device's hub while the window showed a remote hub. Quitting with ⌘Q, from the Dock or by logging out now stops the hub too; before, only **Quit AgentWechat** in the tray or menu bar did, and the other ways left the hub running and holding its port. If an earlier session left its hub running, the app says so instead of failing to open the selected hub, and offers **Stop leftover hub**, which checks that the hub uses this app's data and key before stopping it.

  `wx serve --exit-with-parent` stops the daemon gracefully once the process that started it exits, and `wx --json version` lists it as the `serve-exit-with-parent` capability. The desktop app starts its hub with it, so a crash or forced quit no longer leaves the hub behind. OpenClaw managed mode passes it too when the `wx` it finds reports that capability, so a Gateway that crashes or is killed no longer leaves its daemon holding the port; an older `wx` starts as before.

## 2.5.0

### Minor Changes

- [#525](https://github.com/thisnick/agent-wechat/pull/525) [`aca8954`](https://github.com/thisnick/agent-wechat/commit/aca8954edb2129f44142acea9b1e1990b5d7e4eb) Thanks [@thisnick](https://github.com/thisnick)! - Stickers are no longer limited to 240 pixels. Images and GIFs up to 1024 pixels, the largest sticker WeChat saves, keep their size and encoding, so larger stickers stay sharp on high-resolution screens. A larger file is refused unless you ask to shrink it: `fit` now shrinks to 1024 pixels, and the new `maxEdge` option (`--max-edge` in the CLI) shrinks the longest side to any size from 16 to 1024 pixels. Stickers made from video can set their size with `maxEdge` and their frame rate with the new `fps` option (`--fps`, 1–30); they default to 240 pixels at 10 fps as before. A trim now applies before the 200-frame and 10-second checks, so part of a longer GIF can be kept. Preparing a large animation no longer needs memory for every frame at once.

## 2.4.2

### Patch Changes

- [#515](https://github.com/thisnick/agent-wechat/pull/515) [`f9ce53a`](https://github.com/thisnick/agent-wechat/commit/f9ce53a3cfee711d7cfe51008b385bf56b116e7f) Thanks [@thisnick](https://github.com/thisnick)! - Received WeChat Channels cards now show the post's cover, publisher, description and length instead of WeChat's "please upgrade" notice, and the message body no longer contains that notice or its link. The post's video is listed as a `video` asset that downloads only on request: open it in the desktop app, run `wx messages media CHAT MESSAGE_ID --quality normal`, or have an OpenClaw agent call `wechat_media`. Each request fetches a fresh copy from WeChat, and the downloaded video is kept in the daemon's media files. OpenClaw agents get the post text and cover by default. Media tools in a sandboxed OpenClaw agent now say a downloaded file isn't reachable from the agent's shell instead of returning a path it can't open.

- [#509](https://github.com/thisnick/agent-wechat/pull/509) [`1cb9d4a`](https://github.com/thisnick/agent-wechat/commit/1cb9d4a274ef1877071760ae4324f8ab7b7b3e14) Thanks [@thisnick](https://github.com/thisnick)! - Add `wx groups members list --search` to find members of one group by ID, WeChat ID, nickname, remark or name in the group. Member search now also matches a member's nickname, WeChat ID and name in the group when you have given them a remark, so mention suggestions find them too. Group member rows now include `nickname` and `alias`. Correct the help text for `wx contacts lookup` and `wx groups lookup`: both ask WeChat directly and don't save the result, and contact lookup accepts one or two IDs.

- [#514](https://github.com/thisnick/agent-wechat/pull/514) [`ccdaa7b`](https://github.com/thisnick/agent-wechat/commit/ccdaa7b2e467ae8456cbeb1ec9f3e863d87c0b07) Thanks [@HypoxanthineOvO](https://github.com/HypoxanthineOvO)! - Fix received normal-quality videos that failed to download with `media_integrity_failed` when WeChat served a different playback copy than the message advertised. The daemon now accepts that copy after checking it against the checksum WeChat sends with it, including for videos received before this release. A reply that marks a different copy but has no valid checksum still fails, and original-quality copies must still match the message exactly.

## 2.4.1

### Patch Changes

- [#494](https://github.com/thisnick/agent-wechat/pull/494) [`711bfa3`](https://github.com/thisnick/agent-wechat/commit/711bfa32272141a5a1fca45081efdb42af680aab) Thanks [@thisnick](https://github.com/thisnick)! - Preserve stored sender names when quoting messages from contacts hidden from the contact list. Check retained contact rows directly during deletion reconciliation so catalog filtering cannot treat an existing row as absent.

- [#495](https://github.com/thisnick/agent-wechat/pull/495) [`7bcef20`](https://github.com/thisnick/agent-wechat/commit/7bcef20d8c3c0e8fa7b57e438b32f7c929b9469a) Thanks [@thisnick](https://github.com/thisnick)! - Fix adding larger custom stickers by splitting encrypted upload requests across transport records. Preserve collection revision headers in the desktop app so moving and removing Saved stickers reaches the daemon with the required precondition.

  Make Add to Saved use one primary Add button, show saving progress, and return to Saved after successful imports. Keep partial failures open for retry without resubmitting completed items.

  Simplify import review to previews and file selection by removing fit, start and duration controls.

  Accept verified complete-upload acknowledgements when adding previously uploaded stickers again. Show sticker job failures separately from connection errors, and show the dragged sticker and its drop position while reordering Saved. Keep edit controls still instead of jiggling.

## 2.4.0

### Minor Changes

- [#477](https://github.com/thisnick/agent-wechat/pull/477) [`28290b3`](https://github.com/thisnick/agent-wechat/commit/28290b31140fd9bf027bb3237d995fc98be8220b) Thanks [@thisnick](https://github.com/thisnick)! - Images can now be sent at full resolution. Pass `--image-quality original` to `wx messages send --image`, or `"imageQuality": "original"` to `POST /sends`. A JPEG within the supported source limits is then sent unchanged as the image's original copy, and other formats are converted to JPEG once at full resolution. The CLI and HTTP API default to `standard`, offering only compressed standard and thumbnail copies without an Original download option. Existing saved upload receipts retain their previous original availability. OpenClaw image sends automatically request original quality and allow large image transfers and delayed local receipts to finish without resubmitting the send.

  JPEG images up to 8,192 pixels per edge and 64 million pixels can now also be downloaded and read back; previously images wider or taller than 4,096 pixels were rejected.

  Rust image sends now use one `NativeClient::send_image` method for both qualities, matching video sends. `UploadedImage.original` is now `Option<UploadedMedia>`: use `None` for standard and thumbnail only, or `Some(original)` to include an original. This is a breaking Rust API change included in this minor release; callers constructing the struct must wrap their original in `Some(...)` and handle its possible absence when reading it. The account-scoped method, request builder and local metadata helper use the same optional-original model.

- [#481](https://github.com/thisnick/agent-wechat/pull/481) [`e9f2b12`](https://github.com/thisnick/agent-wechat/commit/e9f2b126cbf61869f8fe21214847742c4f276fa2) Thanks [@thisnick](https://github.com/thisnick)! - Add Saved sticker import, placement, removal, preparation and sends, plus official pack browsing, details, membership, media acquisition and one-pack GIF export. The composer gains a sticker tray, in-tray editing, import review and pack browsing. REST resources, generated contracts and account-bound Rust operations share durable jobs and official profile storage. OpenClaw manages Saved, sends existing references through the standard message action, delivers visual previews and transfers files through the host's execution-workspace bridge. Outbound media honors the host's remote file reader.

### Patch Changes

- [#481](https://github.com/thisnick/agent-wechat/pull/481) [`6098ebf`](https://github.com/thisnick/agent-wechat/commit/6098ebfa592b4695617f09b52f39297ed796e904) Thanks [@thisnick](https://github.com/thisnick)! - Share recent sticker catalog metadata across clients and release the account writer during sticker operations, contact and room lookups, group mutations and recalls. Preserve operation ordering, accepted receipts and session fences. Read added packs and already indexed message media on consistent snapshots. Show confirmed pack membership before refreshing previews.

- [#482](https://github.com/thisnick/agent-wechat/pull/482) [`527f766`](https://github.com/thisnick/agent-wechat/commit/527f766aff88e5c8fc946d3edbbfb73a713a51ad) Thanks [@juangrukat](https://github.com/juangrukat)! - Match catalog searches without regard to letter case, combining words across saved contact fields. Keep Unicode matching consistent between profile queries and the account catalog, including paginated contact and group-member results.

- [#489](https://github.com/thisnick/agent-wechat/pull/489) [`c765365`](https://github.com/thisnick/agent-wechat/commit/c7653653809aee3baf842825eac83f3d7e75df43) Thanks [@juangrukat](https://github.com/juangrukat)! - Exclude deleted rows from the saved contact catalog when the official profile exposes a deletion marker. Keep nullable markers and readable layouts without that column working, and preserve historical chat labels and group rosters.

  Add `ProfileReader::contact` for exact reads of retained contact and group rows. Group admission uses this lookup so hiding deleted catalog entries preserves its existing eligibility checks and errors. Ambiguous stored usernames are rejected.

- [#487](https://github.com/thisnick/agent-wechat/pull/487) [`f62795a`](https://github.com/thisnick/agent-wechat/commit/f62795a1a2d7de4a56df9a9a37cef2d57c9e8903) Thanks [@juangrukat](https://github.com/juangrukat)! - Retrieve normal videos when WeChat selects a different verified response representation. Preserve strict original identity checks, range and response-metadata validation, transfer limits and unsupported representation rejection.

- [#481](https://github.com/thisnick/agent-wechat/pull/481) [`cc3de22`](https://github.com/thisnick/agent-wechat/commit/cc3de2290c243e4a8d5084c8943bd4eb454de061) Thanks [@thisnick](https://github.com/thisnick)! - Use the cross-platform file identity check when cleaning up a resumed sticker download, fixing the Windows CLI build.

- [#481](https://github.com/thisnick/agent-wechat/pull/481) [`d0a391c`](https://github.com/thisnick/agent-wechat/commit/d0a391c29441600dbf5be82dbc3782e92d2aa07d) Thanks [@thisnick](https://github.com/thisnick)! - Preserve successful operations when concurrent requests re-encrypt identical session credentials. Continue to reject stale credential, cookie, connection and logout state.

## 2.3.2

### Patch Changes

- [#462](https://github.com/thisnick/agent-wechat/pull/462) [`e52cb77`](https://github.com/thisnick/agent-wechat/commit/e52cb7704fc82e072358e41fdc9c004e97cc0098) Thanks [@thisnick](https://github.com/thisnick)! - Fix large file downloads when the CDN omits redundant source-size metadata, while retaining transfer length, decrypted size, and checksum validation.

- [#465](https://github.com/thisnick/agent-wechat/pull/465) [`a49200c`](https://github.com/thisnick/agent-wechat/commit/a49200c49a8c439e367eb0c688f65bad39414818) Thanks [@thisnick](https://github.com/thisnick)! - Stop the daemon from filling the disk with database copies and from keeping every attachment inside each account's `control.sqlite`.

  - Starting the daemon no longer copies a database that is already up to date and was closed cleanly. Copies left behind when a start was interrupted (`.sqlite-admission-*` folders) are removed the next time that database opens. The desktop app now waits up to ten minutes for a hub that is still starting instead of stopping it after 30 seconds.
  - Images, files, videos and voice notes that were saved into the WeChat profile are read from there; the daemon no longer keeps a second copy. Stickers, link thumbnails and quoted images, which the profile has no place for, are kept as encrypted files in `accounts/<id>/agent/media/`.
  - Existing databases are upgraded in the background after start: stored attachments are moved out, files nothing refers to are deleted, and the database file shrinks. An upload is deleted a day after every send that used it has finished; stage the file again to send it later.
  - The viewable preview of a WXGF image is converted when requested and is no longer stored.
  - If an attachment's file is deleted from the profile or from `agent/media/`, fetching it returns `media_not_cached`. Nothing is downloaded again automatically.

## 2.3.1

## 2.3.0

### Patch Changes

- [#441](https://github.com/thisnick/agent-wechat/pull/441) [`1b4c215`](https://github.com/thisnick/agent-wechat/commit/1b4c2152d4fcfa302c6bebc48a473eab97064f0f) Thanks [@Lazily01](https://github.com/Lazily01)! - Add a native OpenIM avatar lookup path and optional group context to avatar refresh. Keep server-returned OpenIM failure codes available in operation results. A controlled macOS ARM64 account accepted two group-member avatar downloads; broader account and platform acceptance remains separate.

- [#441](https://github.com/thisnick/agent-wechat/pull/441) [`1b4c215`](https://github.com/thisnick/agent-wechat/commit/1b4c2152d4fcfa302c6bebc48a473eab97064f0f) Thanks [@Lazily01](https://github.com/Lazily01)! - Expose the sender's supplied display name as optional `quote.senderName` in received quoted replies, including replies quoting OpenIM members. The name comes from the delivered reply payload.

  Desktop quoted replies show the supplied author name, with cached-name fallback for older replies.

## 2.2.1

### Patch Changes

- [#435](https://github.com/thisnick/agent-wechat/pull/435) [`072f7fb`](https://github.com/thisnick/agent-wechat/commit/072f7fb529e26b1e3f87b4d5606c1198a7177f86) Thanks [@thisnick](https://github.com/thisnick)! - Send `.opus`, `.oga`, `.caf` and `.amr` audio as voice notes. OpenClaw text-to-speech replies, which are written as `.opus`, no longer fail with "Voice sending requires an explicit audio attachment", and a remote file served with a generic content type is classified by its name. The daemon now also converts CAF and AMR sources. An unsupported local voice source is now rejected before OpenClaw records the send as dispatched.

## 2.2.0

### Patch Changes

- [#432](https://github.com/thisnick/agent-wechat/pull/432) [`a2524b9`](https://github.com/thisnick/agent-wechat/commit/a2524b92e41a91000673755f2057e17e59db4394) Thanks [@thisnick](https://github.com/thisnick)! - Allow up to five minutes for the npm installer to download the native executable.

- [#431](https://github.com/thisnick/agent-wechat/pull/431) [`82938af`](https://github.com/thisnick/agent-wechat/commit/82938affc9db1faf110639dd0bc4f4fb272bc840) Thanks [@thisnick](https://github.com/thisnick)! - Resume only the original group update after refreshing group metadata, instead of retrying every blocked sync batch. Unsupported commands remain retained for local repair.

## 2.1.0

### Patch Changes

- [#420](https://github.com/thisnick/agent-wechat/pull/420) [`7cc33c9`](https://github.com/thisnick/agent-wechat/commit/7cc33c96adaa1998a69d453d88846bd8d8d6dc47) Thanks [@thisnick](https://github.com/thisnick)! - Every `wx` command argument and flag now has `--help` text, and every OpenClaw tool parameter has a description.

## 2.0.0

### Major Changes

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`e4efdf3`](https://github.com/thisnick/agent-wechat/commit/e4efdf3e00757571c7d7f07718e71679688c25d2) Thanks [@thisnick](https://github.com/thisnick)! - Make the Rust client own its account through `NativeClient::from_account`.
  Cloned client handles share accepted credentials, and async sync, heartbeat,
  text and call requests use temporary snapshots without locking across network
  waits. Explicit renewal fences prior credential generations; shutdown and
  one-time state handoff prevent late replies from restoring stopped credentials.

  Add shared-clock PCM mixing with per-track queue budgets, microphone controls,
  generation fencing, silence for missing sources and frame peak limiting.
  The daemon uses the same account owner for ordinary requests, notification
  polling and call signaling, while preserving encrypted journals and verified
  receipts across credential-storage failures. Conference runtime and live
  acceptance remain in progress.

  Move direct/incoming/conference session state machines into `wechat-calls`,
  with `native-runtime` as its default feature and a portable no-default build.
  Keep the daemon's private PCM envelope in Core. Add guarded conference creation,
  additional invitations, partial receipts and creator cancellation/leave state;
  these paths still require the isolated API/CLI acceptance milestone.

  Keep leave requests valid across conference roster updates and avoid duplicate exit requests after confirmed termination.

  Accept the creator's supported voice channel configuration without cancelling pending invitations when its channel health settings differ from a joiner's.

  Allow a verified empty SQLite WAL and rebuilt empty index during sidecar startup, retaining a recovery copy and validating the database before opening it.

  Keep legacy conference audio receivers running through authenticated nonce reuse, matching direct-call compatibility. Count reuse by packet family while retaining sender authentication, replay filtering and outgoing counter limits.

  Extract direct and conference media loops, relay setup, participant source tracking and interruption handoff gates into `wechat-calls`; retain daemon authorization, event conversion and encrypted journals in Core.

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

### Minor Changes

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`e4efdf3`](https://github.com/thisnick/agent-wechat/commit/e4efdf3e00757571c7d7f07718e71679688c25d2) Thanks [@thisnick](https://github.com/thisnick)! - Add interactive conference start/join, dynamic receive tracks and timed mixed playback. Show an incoming audio meter for each verified participant while retaining microphone and speaker meters. Add speaker controls, in-call contact invitations, participant details and device selection without waiting for dialogs or command replies in the audio loop.

- [#403](https://github.com/thisnick/agent-wechat/pull/403) [`635fbc9`](https://github.com/thisnick/agent-wechat/commit/635fbc912fe1890dd4779c414a080746815888b1) Thanks [@thisnick](https://github.com/thisnick)! - Video sends now accept sources up to 512 MiB, matching ordinary files, instead of 50 MiB. The CLI, HTTP API capabilities, desktop and web composer, and OpenClaw extension all use the new limit; OpenClaw still applies `channels.agent-wechat.mediaMaxMb`, which defaults to 50. Original-quality videos of 25 MiB and above upload in blocks through the same path as large files.

### Patch Changes

- [#406](https://github.com/thisnick/agent-wechat/pull/406) [`f4f6b0b`](https://github.com/thisnick/agent-wechat/commit/f4f6b0b8fa87ce10047afc9968d26cf30f211b76) Thanks [@thisnick](https://github.com/thisnick)! - Move the shared per-account call admission state machine into wechat-calls.
  The daemon uses the same implementation and retains its account permissions,
  operation journals, stale-attempt checks and uncertain-outcome handling.

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`3aa61ba`](https://github.com/thisnick/agent-wechat/commit/3aa61bac037a0fdb3e4a8998437b45146ee11fdc) Thanks [@thisnick](https://github.com/thisnick)! - Report confirmed conference departures through participant updates and call rosters. Expose known participant signaling statuses and preserve unrecognized numeric codes in snapshots, events, SDK types and CLI displays. Keep microphone changes and invitation outcomes separate from membership. Acknowledge a voice consultation once, then wait for the result without triggering repeated progress speech; callers can still ask for status while the lookup runs.

- [#403](https://github.com/thisnick/agent-wechat/pull/403) [`635fbc9`](https://github.com/thisnick/agent-wechat/commit/635fbc912fe1890dd4779c414a080746815888b1) Thanks [@thisnick](https://github.com/thisnick)! - Received videos now download up to 512 MiB, matching the automatic-download setting, instead of stopping at 50 MiB. `wx messages media --output` saves videos up to the same size. Downloads whose bytes don't match the message's advertised size now fail as `media_integrity_failed`, as checksum mismatches already did, instead of `media_processing_failed`. For a received video up to 25 MiB, the job also records which sizes and checks differed.

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`8ca3bdf`](https://github.com/thisnick/agent-wechat/commit/8ca3bdfe2db721a0e1871cb4119c2714a893c4c1) Thanks [@thisnick](https://github.com/thisnick)! - Publish `wechat-calls` as the fifth coordinated Rust crate, after its protocol
  dependency. Include portable PCM/mixing and native Opus examples, feature and
  integration documentation, MIT/codec licenses and package checks. The current
  lower-level session/media APIs do not yet provide a high-level account-bound
  CallClient/CallHandle service; native workers retain their 20-minute safety limit.

  Keep optional internal dependencies synchronized when cutting versions. Use OIDC
  for existing crates and the protected bootstrap token only for new crate names;
  verify exact archive/source identity before resuming partial publications. npm
  publication waits for all five crates. Retain the Opus, opusic-c and local audio
  adapter licenses in the notices shipped with CLI packages, native executables
  and runtime images.

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`1bc8f55`](https://github.com/thisnick/agent-wechat/commit/1bc8f550f710319c9ab5cda507c07d5d899ed9ac) Thanks [@thisnick](https://github.com/thisnick)! - Add `wx config servers remove NAME` to remove a saved server entry. Removing the selected server clears the CLI's active server selection.

- [#402](https://github.com/thisnick/agent-wechat/pull/402) [`4e1f6a3`](https://github.com/thisnick/agent-wechat/commit/4e1f6a327d041000e04b7516bff3d43d0a58b9cd) Thanks [@thisnick](https://github.com/thisnick)! - The daemon starts again after a sudden stop of the computer, VM or WSL leaves an out-of-date `-shm` index beside one of its databases. It checks the log by itself, keeps a copy of the original files in a `.sqlite-recovery-…` folder and lets SQLite rebuild the index. If the index records changes that the log is missing, it still refuses to start. The error now names the database and links to recovery steps.

## 2.0.0-beta.1

### Patch Changes

- [#406](https://github.com/thisnick/agent-wechat/pull/406) [`f4f6b0b`](https://github.com/thisnick/agent-wechat/commit/f4f6b0b8fa87ce10047afc9968d26cf30f211b76) Thanks [@thisnick](https://github.com/thisnick)! - Move the shared per-account call admission state machine into wechat-calls.
  The daemon uses the same implementation and retains its account permissions,
  operation journals, stale-attempt checks and uncertain-outcome handling.

## 2.0.0-beta.0

### Major Changes

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`e4efdf3`](https://github.com/thisnick/agent-wechat/commit/e4efdf3e00757571c7d7f07718e71679688c25d2) Thanks [@thisnick](https://github.com/thisnick)! - Make the Rust client own its account through `NativeClient::from_account`.
  Cloned client handles share accepted credentials, and async sync, heartbeat,
  text and call requests use temporary snapshots without locking across network
  waits. Explicit renewal fences prior credential generations; shutdown and
  one-time state handoff prevent late replies from restoring stopped credentials.

  Add shared-clock PCM mixing with per-track queue budgets, microphone controls,
  generation fencing, silence for missing sources and frame peak limiting.
  The daemon uses the same account owner for ordinary requests, notification
  polling and call signaling, while preserving encrypted journals and verified
  receipts across credential-storage failures. Conference runtime and live
  acceptance remain in progress.

  Move direct/incoming/conference session state machines into `wechat-calls`,
  with `native-runtime` as its default feature and a portable no-default build.
  Keep the daemon's private PCM envelope in Core. Add guarded conference creation,
  additional invitations, partial receipts and creator cancellation/leave state;
  these paths still require the isolated API/CLI acceptance milestone.

  Keep leave requests valid across conference roster updates and avoid duplicate exit requests after confirmed termination.

  Accept the creator's supported voice channel configuration without cancelling pending invitations when its channel health settings differ from a joiner's.

  Allow a verified empty SQLite WAL and rebuilt empty index during sidecar startup, retaining a recovery copy and validating the database before opening it.

  Keep legacy conference audio receivers running through authenticated nonce reuse, matching direct-call compatibility. Count reuse by packet family while retaining sender authentication, replay filtering and outgoing counter limits.

  Extract direct and conference media loops, relay setup, participant source tracking and interruption handoff gates into `wechat-calls`; retain daemon authorization, event conversion and encrypted journals in Core.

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

### Minor Changes

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`e4efdf3`](https://github.com/thisnick/agent-wechat/commit/e4efdf3e00757571c7d7f07718e71679688c25d2) Thanks [@thisnick](https://github.com/thisnick)! - Add interactive conference start/join, dynamic receive tracks and timed mixed playback. Show an incoming audio meter for each verified participant while retaining microphone and speaker meters. Add speaker controls, in-call contact invitations, participant details and device selection without waiting for dialogs or command replies in the audio loop.

- [#403](https://github.com/thisnick/agent-wechat/pull/403) [`635fbc9`](https://github.com/thisnick/agent-wechat/commit/635fbc912fe1890dd4779c414a080746815888b1) Thanks [@thisnick](https://github.com/thisnick)! - Video sends now accept sources up to 512 MiB, matching ordinary files, instead of 50 MiB. The CLI, HTTP API capabilities, desktop and web composer, and OpenClaw extension all use the new limit; OpenClaw still applies `channels.agent-wechat.mediaMaxMb`, which defaults to 50. Original-quality videos of 25 MiB and above upload in blocks through the same path as large files.

### Patch Changes

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`3aa61ba`](https://github.com/thisnick/agent-wechat/commit/3aa61bac037a0fdb3e4a8998437b45146ee11fdc) Thanks [@thisnick](https://github.com/thisnick)! - Report confirmed conference departures through participant updates and call rosters. Expose known participant signaling statuses and preserve unrecognized numeric codes in snapshots, events, SDK types and CLI displays. Keep microphone changes and invitation outcomes separate from membership. Acknowledge a voice consultation once, then wait for the result without triggering repeated progress speech; callers can still ask for status while the lookup runs.

- [#403](https://github.com/thisnick/agent-wechat/pull/403) [`635fbc9`](https://github.com/thisnick/agent-wechat/commit/635fbc912fe1890dd4779c414a080746815888b1) Thanks [@thisnick](https://github.com/thisnick)! - Received videos now download up to 512 MiB, matching the automatic-download setting, instead of stopping at 50 MiB. `wx messages media --output` saves videos up to the same size. Downloads whose bytes don't match the message's advertised size now fail as `media_integrity_failed`, as checksum mismatches already did, instead of `media_processing_failed`. For a received video up to 25 MiB, the job also records which sizes and checks differed.

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`8ca3bdf`](https://github.com/thisnick/agent-wechat/commit/8ca3bdfe2db721a0e1871cb4119c2714a893c4c1) Thanks [@thisnick](https://github.com/thisnick)! - Publish `wechat-calls` as the fifth coordinated Rust crate, after its protocol
  dependency. Include portable PCM/mixing and native Opus examples, feature and
  integration documentation, MIT/codec licenses and package checks. The current
  lower-level session/media APIs do not yet provide a high-level account-bound
  CallClient/CallHandle service; native workers retain their 20-minute safety limit.

  Keep optional internal dependencies synchronized when cutting versions. Use OIDC
  for existing crates and the protected bootstrap token only for new crate names;
  verify exact archive/source identity before resuming partial publications. npm
  publication waits for all five crates. Retain the Opus, opusic-c and local audio
  adapter licenses in the notices shipped with CLI packages, native executables
  and runtime images.

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`1bc8f55`](https://github.com/thisnick/agent-wechat/commit/1bc8f550f710319c9ab5cda507c07d5d899ed9ac) Thanks [@thisnick](https://github.com/thisnick)! - Add `wx config servers remove NAME` to remove a saved server entry. Removing the selected server clears the CLI's active server selection.

- [#402](https://github.com/thisnick/agent-wechat/pull/402) [`4e1f6a3`](https://github.com/thisnick/agent-wechat/commit/4e1f6a327d041000e04b7516bff3d43d0a58b9cd) Thanks [@thisnick](https://github.com/thisnick)! - The daemon starts again after a sudden stop of the computer, VM or WSL leaves an out-of-date `-shm` index beside one of its databases. It checks the log by itself, keeps a copy of the original files in a `.sqlite-recovery-…` folder and lets SQLite rebuild the index. If the index records changes that the log is missing, it still refuses to start. The error now names the database and links to recovery steps.

## 1.5.1

### Patch Changes

- [#395](https://github.com/thisnick/agent-wechat/pull/395) [`7c08402`](https://github.com/thisnick/agent-wechat/commit/7c0840209458cc13c0822bccafc1feae390cf2c3) Thanks [@thisnick](https://github.com/thisnick)! - Fix image sends that fail when an automatically generated JPEG variant is larger than its source. Generated variants now fit within the source dimensions and the existing byte limit.

- [#394](https://github.com/thisnick/agent-wechat/pull/394) [`bf4ddd0`](https://github.com/thisnick/agent-wechat/commit/bf4ddd0ace76308d4992ebcb17ed0494ff17947e) Thanks [@thisnick](https://github.com/thisnick)! - `wx` starts again on Linux machines without PulseAudio, such as servers and slim containers. It now loads `libpulse` only when a call opens this computer's microphone and speakers, and reports what to install if it is missing; installing the package no longer fails there.

## 1.5.0

### Patch Changes

- [#386](https://github.com/thisnick/agent-wechat/pull/386) [`32a35c2`](https://github.com/thisnick/agent-wechat/commit/32a35c29cd0c888172c0943cf751eaec46b90423) Thanks [@thisnick](https://github.com/thisnick)! - Keep voice calls connected when a brief slowdown fills the caller audio queue. Forward recent caller audio and pace the OpenClaw voice reply so queued playback can stop promptly when the caller interrupts.

- [#386](https://github.com/thisnick/agent-wechat/pull/386) [`32a35c2`](https://github.com/thisnick/agent-wechat/commit/32a35c29cd0c888172c0943cf751eaec46b90423) Thanks [@thisnick](https://github.com/thisnick)! - Allow each account on a shared WeChat daemon to handle its own voice call. An active call still reserves that account's slot.

- [#389](https://github.com/thisnick/agent-wechat/pull/389) [`f5ec098`](https://github.com/thisnick/agent-wechat/commit/f5ec098aaa9665e7e2c96f0ab7c5af0c72326d9d) Thanks [@thisnick](https://github.com/thisnick)! - Retry the connection handshake once if a cryptographic error occurs before sending the call authentication request. Keep the original handshake timeout and send the call request only after a verified connection.

  Keep the OpenClaw call listener available for the next caller when the daemon withdraws an unanswered offer.

  Keep the voice connection active with paced silence when the speech model has no audio ready. Track how much of each reply played so an interruption can discard the rest. Let the voice model acknowledge a consultation while the OpenClaw agent works.

  Run every call consultation as a normal session turn of the selected agent, so it uses the agent's model, CLI runtime and fallbacks. Callers other than the verified owner stay limited to read-only tools. Remove `calls.voice.consultation.model`; delete it from your configuration if you set it.

  Log a warning when an incoming call is not answered, naming the step that failed. Also warn when a call ends after a failure, when calling stops until the channel restarts, and when an incoming call is ignored for that reason.

  Raise the default call limit (`maxDurationSeconds`) from 5 minutes to 1 hour, and log a warning when the limit ends a call. The native daemon still ends calls after 20 minutes.

  Keep calling available when the plugin ends a call after a failure and the WeChat hangup takes longer than two seconds. Previously the plugin treated the slow hangup as an unknown outcome and stopped answering calls until the channel restarted.

  Resume calling automatically after it stops: reconnect with backoff and accept calls again once the daemon reports no call in progress. Warnings now include the daemon's error code for media, hangup and event-stream failures.

## 1.4.0

### Minor Changes

- [#352](https://github.com/thisnick/agent-wechat/pull/352) [`498bd4e`](https://github.com/thisnick/agent-wechat/commit/498bd4e6f8a89e1f6bd9f435a1053fc2aae4c7bc) Thanks [@thisnick](https://github.com/thisnick)! - Add disabled-by-default direct voice calling: authenticated control/media WebSockets, single-call ownership, PCM SDK connections, CLI monitor/dial/answer controls, and an optional OpenClaw OpenAI audio bridge with separate calling allowlists. Add the opt-in native worker and internal call-media/audio libraries. Expose direct/conference kind and voice/video call type in call metadata, including same-account observer snapshots without ownership or audio access. Select call type when dialing and accept offers by identity/revision; remove redundant media flags and the unimplemented resume command. Advertise available calling capabilities only; missing flags mean unavailable. Use one `calls` API token scope for call state, control and owner-bound audio; messaging grants do not permit calls. Isolated live tests cover personal voice negotiation, duplex PCM and terminal handling. An accepted owner hangup completes known cleanup when it fences an unsent poll before the queued backend stop runs. Media security lifetime and physical device validation remain incomplete; the native worker is restricted to expiring isolated tests. Video and conference calling remain unavailable.

  Exchange raw PCM samples on media sockets with JSON stream setup; buffer, frame and pace client audio in the daemon instead of requiring CLI or OpenClaw clients to construct custom binary headers.

  Keep active direct voice calls connected across peer microphone mute and unmute updates without replacing their admitted media context.

  Report verified peer microphone mute/unmute as typed control events and current-call snapshots. Use WebSocket liveness for owner cleanup, attempt graceful call shutdown, and locally end abandoned sessions on restart while preserving uncertain network receipts.

  Configure voice and video permissions separately in OpenClaw. Group realtime speech settings, OpenAI SecretRef credentials and independent consultation model/timeouts under the voice configuration; keep unavailable video calls unclaimed.

- [#366](https://github.com/thisnick/agent-wechat/pull/366) [`76c3ac5`](https://github.com/thisnick/agent-wechat/commit/76c3ac55198ce43bccd249cd8a7774b4b9369b9f) Thanks [@thisnick](https://github.com/thisnick)! - Show readable CLI results by default, including tables for chats and message history. The message table shows the sender, a preview, the timestamp and a shortened ID. Use `--json` for full results, event streams and daemon startup records in scripts.

### Patch Changes

- [#363](https://github.com/thisnick/agent-wechat/pull/363) [`476a041`](https://github.com/thisnick/agent-wechat/commit/476a041e7616bcb1485393facc715f69270baaab) Thanks [@thisnick](https://github.com/thisnick)! - Include local microphone/speaker support in released executables, add local audio-device discovery, and show live signal-level meters during interactive calls. Keep passive/JSON output free of terminal meters and retain separate daemon calling permissions and native transmission guards. Linux executables now require libpulse0; daemon operation does not require audio devices or a sound server.

  Include the call API, native worker, codec and device adapters in normal Cargo builds. Use the same complete default features for development, CI and release artifacts, without feature-selection flags. Verify calling routes and a passive control connection in the packaged executable and image; runtime calling authorization remains separate.

- [#382](https://github.com/thisnick/agent-wechat/pull/382) [`13000ed`](https://github.com/thisnick/agent-wechat/commit/13000eda9c5286a0899a85b2667029330e5608c9) Thanks [@thisnick](https://github.com/thisnick)! - Reduce the time message sync holds the account lock on profiles with many conversations by checking the target conversation table's schema directly.

- [#368](https://github.com/thisnick/agent-wechat/pull/368) [`8c93201`](https://github.com/thisnick/agent-wechat/commit/8c9320117996e7bd91b71b5803a16fb506142d77) Thanks [@thisnick](https://github.com/thisnick)! - Install the CLI audio runtime dependency before verifying executables during Linux image publication.

- [#374](https://github.com/thisnick/agent-wechat/pull/374) [`bbb5f92`](https://github.com/thisnick/agent-wechat/commit/bbb5f92473d512bb56a32d4d6b21def3e688cd18) Thanks [@thisnick](https://github.com/thisnick)! - Show incoming calls after the ringing acknowledgment and let an accepted answer interrupt a pending pre-answer poll. Reduce account lock contention by starting read workers before taking the lock and releasing it during plain-text message exchanges.

- [#379](https://github.com/thisnick/agent-wechat/pull/379) [`443f3bd`](https://github.com/thisnick/agent-wechat/commit/443f3bdff5f48eb2b6666a2e2e18746f152beb37) Thanks [@thisnick](https://github.com/thisnick)! - Keep direct voice calls connected when the legacy WeChat relay audio path reuses a nonce across senders. Derive each sender's starting sequence from room media material and sender identity to reduce early overlap. Continue to reject replay and conflicting packets from the same sender, and stop before the local counter wraps.

- [#380](https://github.com/thisnick/agent-wechat/pull/380) [`3077cf7`](https://github.com/thisnick/agent-wechat/commit/3077cf797d335351574541c70997e521617888f6) Thanks [@thisnick](https://github.com/thisnick)! - Show a phone confirmation prompt while `wx auth login` waits for approval. With `--json`, report the waiting state on stderr and return the final result as JSON on stdout.

- [#370](https://github.com/thisnick/agent-wechat/pull/370) [`998830d`](https://github.com/thisnick/agent-wechat/commit/998830d5b2ab58f0ce13bbcf78bc35a78138d24c) Thanks [@thisnick](https://github.com/thisnick)! - Register the native call backend during normal daemon startup for authenticated accounts. Remove the separate test-startup flag and optional daemon/CLI calling/audio branches, retaining call ownership, credential, cleanup and media safety checks.

- [#364](https://github.com/thisnick/agent-wechat/pull/364) [`821eeb6`](https://github.com/thisnick/agent-wechat/commit/821eeb6cef8ed4fd049ded06bc11d0b9b1ab9f53) Thanks [@thisnick](https://github.com/thisnick)! - Fix group creation, member additions, and pin/mute preferences for contacts whose saved deletion flag is NULL. New contacts created by sparse updates default to a zero deletion flag while existing deletion state is preserved.

- [#366](https://github.com/thisnick/agent-wechat/pull/366) [`76c3ac5`](https://github.com/thisnick/agent-wechat/commit/76c3ac55198ce43bccd249cd8a7774b4b9369b9f) Thanks [@thisnick](https://github.com/thisnick)! - Use `accounts`, `profiles` and `config servers` as the canonical CLI groups and `select` to save account, profile and server choices. Keep previous singular names and selection verbs as hidden compatibility aliases. Alphabetize subcommands at every help level and add command descriptions, selection guidance and examples. Update bundled instructions and repository callers to use the canonical names.

  Use `wx auth logout --local` to sign out on the daemon and keep saved credentials without contacting WeChat. The old `logout-local` command remains available as a hidden alias.

  Use `wx chats list` to list chats. The previous `wx threads` command remains available as a hidden compatibility command.

  Use `wx contacts lookup` and `wx groups lookup` for lookups by ID. The previous top-level lookup commands remain available as hidden compatibility commands.

  Contact lookup skips blank remarks and nicknames when choosing a display name.

- [#362](https://github.com/thisnick/agent-wechat/pull/362) [`b82cf37`](https://github.com/thisnick/agent-wechat/commit/b82cf37245ba3c4a944d852295ca91908b7e6528) Thanks [@thisnick](https://github.com/thisnick)! - Keep an incoming call's actor available when an accepted reject fences an unsent poll before the reject command reaches the backend. Send the reject once, without resending the poll, and retain uncertain rejection receipts.

- [#382](https://github.com/thisnick/agent-wechat/pull/382) [`13000ed`](https://github.com/thisnick/agent-wechat/commit/13000eda9c5286a0899a85b2667029330e5608c9) Thanks [@thisnick](https://github.com/thisnick)! - Skip repeated message database schema scans when inserting a message into a conversation table already validated in the same transaction.

- [#366](https://github.com/thisnick/agent-wechat/pull/366) [`76c3ac5`](https://github.com/thisnick/agent-wechat/commit/76c3ac55198ce43bccd249cd8a7774b4b9369b9f) Thanks [@thisnick](https://github.com/thisnick)! - Shorten the interactive call prompts by removing the audio device startup message and the microphone status from the waiting prompt. Show which call controls require Enter and let users redisplay the keys with `?`.

  Set `WX_CALL_DEBUG=1` to trace call events, audio frame writes and WebSocket closure details on stderr.

## 1.4.0-beta.6

### Patch Changes

- [#382](https://github.com/thisnick/agent-wechat/pull/382) [`13000ed`](https://github.com/thisnick/agent-wechat/commit/13000eda9c5286a0899a85b2667029330e5608c9) Thanks [@thisnick](https://github.com/thisnick)! - Reduce the time message sync holds the account lock on profiles with many conversations by checking the target conversation table's schema directly.

- [#382](https://github.com/thisnick/agent-wechat/pull/382) [`13000ed`](https://github.com/thisnick/agent-wechat/commit/13000eda9c5286a0899a85b2667029330e5608c9) Thanks [@thisnick](https://github.com/thisnick)! - Skip repeated message database schema scans when inserting a message into a conversation table already validated in the same transaction.

## 1.4.0-beta.5

### Patch Changes

- [#379](https://github.com/thisnick/agent-wechat/pull/379) [`443f3bd`](https://github.com/thisnick/agent-wechat/commit/443f3bdff5f48eb2b6666a2e2e18746f152beb37) Thanks [@thisnick](https://github.com/thisnick)! - Keep direct voice calls connected when the legacy WeChat relay audio path reuses a nonce across senders. Derive each sender's starting sequence from room media material and sender identity to reduce early overlap. Continue to reject replay and conflicting packets from the same sender, and stop before the local counter wraps.

- [#380](https://github.com/thisnick/agent-wechat/pull/380) [`3077cf7`](https://github.com/thisnick/agent-wechat/commit/3077cf797d335351574541c70997e521617888f6) Thanks [@thisnick](https://github.com/thisnick)! - Show a phone confirmation prompt while `wx auth login` waits for approval. With `--json`, report the waiting state on stderr and return the final result as JSON on stdout.

## 1.4.0-beta.4

### Minor Changes

- [#366](https://github.com/thisnick/agent-wechat/pull/366) [`76c3ac5`](https://github.com/thisnick/agent-wechat/commit/76c3ac55198ce43bccd249cd8a7774b4b9369b9f) Thanks [@thisnick](https://github.com/thisnick)! - Show readable CLI results by default, including tables for chats and message history. The message table shows the sender, a preview, the timestamp and a shortened ID. Use `--json` for full results, event streams and daemon startup records in scripts.

### Patch Changes

- [#374](https://github.com/thisnick/agent-wechat/pull/374) [`bbb5f92`](https://github.com/thisnick/agent-wechat/commit/bbb5f92473d512bb56a32d4d6b21def3e688cd18) Thanks [@thisnick](https://github.com/thisnick)! - Show incoming calls after the ringing acknowledgment and let an accepted answer interrupt a pending pre-answer poll. Reduce account lock contention by starting read workers before taking the lock and releasing it during plain-text message exchanges.

- [#366](https://github.com/thisnick/agent-wechat/pull/366) [`76c3ac5`](https://github.com/thisnick/agent-wechat/commit/76c3ac55198ce43bccd249cd8a7774b4b9369b9f) Thanks [@thisnick](https://github.com/thisnick)! - Use `accounts`, `profiles` and `config servers` as the canonical CLI groups and `select` to save account, profile and server choices. Keep previous singular names and selection verbs as hidden compatibility aliases. Alphabetize subcommands at every help level and add command descriptions, selection guidance and examples. Update bundled instructions and repository callers to use the canonical names.

  Use `wx auth logout --local` to sign out on the daemon and keep saved credentials without contacting WeChat. The old `logout-local` command remains available as a hidden alias.

  Use `wx chats list` to list chats. The previous `wx threads` command remains available as a hidden compatibility command.

  Use `wx contacts lookup` and `wx groups lookup` for lookups by ID. The previous top-level lookup commands remain available as hidden compatibility commands.

  Contact lookup skips blank remarks and nicknames when choosing a display name.

- [#366](https://github.com/thisnick/agent-wechat/pull/366) [`76c3ac5`](https://github.com/thisnick/agent-wechat/commit/76c3ac55198ce43bccd249cd8a7774b4b9369b9f) Thanks [@thisnick](https://github.com/thisnick)! - Shorten the interactive call prompts by removing the audio device startup message and the microphone status from the waiting prompt. Show which call controls require Enter and let users redisplay the keys with `?`.

  Set `WX_CALL_DEBUG=1` to trace call events, audio frame writes and WebSocket closure details on stderr.

## 1.4.0-beta.3

### Patch Changes

- [#370](https://github.com/thisnick/agent-wechat/pull/370) [`998830d`](https://github.com/thisnick/agent-wechat/commit/998830d5b2ab58f0ce13bbcf78bc35a78138d24c) Thanks [@thisnick](https://github.com/thisnick)! - Register the native call backend during normal daemon startup for authenticated accounts. Remove the separate test-startup flag and optional daemon/CLI calling/audio branches, retaining call ownership, credential, cleanup and media safety checks.

## 1.4.0-beta.2

### Patch Changes

- [#368](https://github.com/thisnick/agent-wechat/pull/368) [`8c93201`](https://github.com/thisnick/agent-wechat/commit/8c9320117996e7bd91b71b5803a16fb506142d77) Thanks [@thisnick](https://github.com/thisnick)! - Install the CLI audio runtime dependency before verifying executables during Linux image publication.

## 1.4.0-beta.1

### Patch Changes

- [#363](https://github.com/thisnick/agent-wechat/pull/363) [`476a041`](https://github.com/thisnick/agent-wechat/commit/476a041e7616bcb1485393facc715f69270baaab) Thanks [@thisnick](https://github.com/thisnick)! - Include local microphone/speaker support in released executables, add local audio-device discovery, and show live signal-level meters during interactive calls. Keep passive/JSON output free of terminal meters and retain separate daemon calling permissions and native transmission guards. Linux executables now require libpulse0; daemon operation does not require audio devices or a sound server.

  Include the call API, native worker, codec and device adapters in normal Cargo builds. Use the same complete default features for development, CI and release artifacts, without feature-selection flags. Verify calling routes and a passive control connection in the packaged executable and image; runtime calling authorization remains separate.

- [#364](https://github.com/thisnick/agent-wechat/pull/364) [`821eeb6`](https://github.com/thisnick/agent-wechat/commit/821eeb6cef8ed4fd049ded06bc11d0b9b1ab9f53) Thanks [@thisnick](https://github.com/thisnick)! - Fix group creation, member additions, and pin/mute preferences for contacts whose saved deletion flag is NULL. New contacts created by sparse updates default to a zero deletion flag while existing deletion state is preserved.

- [#362](https://github.com/thisnick/agent-wechat/pull/362) [`b82cf37`](https://github.com/thisnick/agent-wechat/commit/b82cf37245ba3c4a944d852295ca91908b7e6528) Thanks [@thisnick](https://github.com/thisnick)! - Keep an incoming call's actor available when an accepted reject fences an unsent poll before the reject command reaches the backend. Send the reject once, without resending the poll, and retain uncertain rejection receipts.

## 1.4.0-beta.0

### Minor Changes

- [#352](https://github.com/thisnick/agent-wechat/pull/352) [`498bd4e`](https://github.com/thisnick/agent-wechat/commit/498bd4e6f8a89e1f6bd9f435a1053fc2aae4c7bc) Thanks [@thisnick](https://github.com/thisnick)! - Add disabled-by-default direct voice calling: authenticated control/media WebSockets, single-call ownership, PCM SDK connections, CLI monitor/dial/answer controls, and an optional OpenClaw OpenAI audio bridge with separate calling allowlists. Add the opt-in native worker and internal call-media/audio libraries. Expose direct/conference kind and voice/video call type in call metadata, including same-account observer snapshots without ownership or audio access. Select call type when dialing and accept offers by identity/revision; remove redundant media flags and the unimplemented resume command. Advertise available calling capabilities only; missing flags mean unavailable. Use one `calls` API token scope for call state, control and owner-bound audio; messaging grants do not permit calls. Isolated live tests cover personal voice negotiation, duplex PCM and terminal handling. An accepted owner hangup completes known cleanup when it fences an unsent poll before the queued backend stop runs. Media security lifetime and physical device validation remain incomplete; the native worker is restricted to expiring isolated tests. Video and conference calling remain unavailable.

  Exchange raw PCM samples on media sockets with JSON stream setup; buffer, frame and pace client audio in the daemon instead of requiring CLI or OpenClaw clients to construct custom binary headers.

  Keep active direct voice calls connected across peer microphone mute and unmute updates without replacing their admitted media context.

  Report verified peer microphone mute/unmute as typed control events and current-call snapshots. Use WebSocket liveness for owner cleanup, attempt graceful call shutdown, and locally end abandoned sessions on restart while preserving uncertain network receipts.

  Configure voice and video permissions separately in OpenClaw. Group realtime speech settings, OpenAI SecretRef credentials and independent consultation model/timeouts under the voice configuration; keep unavailable video calls unclaimed.

## 1.3.3

### Patch Changes

- [#356](https://github.com/thisnick/agent-wechat/pull/356) [`3433043`](https://github.com/thisnick/agent-wechat/commit/343304319d579f214d843d549ed23f209673cdd8) Thanks [@weirdseed](https://github.com/weirdseed)! - Improve outgoing voice-note quality with a higher SILK target bit rate and input peak limiting while preserving the 16 kHz sample rate and existing duration and splitting behavior.

- [#355](https://github.com/thisnick/agent-wechat/pull/355) [`b370487`](https://github.com/thisnick/agent-wechat/commit/b3704875d6f16a8e360d4604e7df535f38cc179f) Thanks [@weirdseed](https://github.com/weirdseed)! - Receive original stickers from the Tencent wxapp CDN and preserve specific errors for invalid or unavailable sticker media metadata.

## 1.3.2

### Patch Changes

- [#353](https://github.com/thisnick/agent-wechat/pull/353) [`e882dc3`](https://github.com/thisnick/agent-wechat/commit/e882dc3e2c8b4be4b1b6104a871aaf3152a48f4e) Thanks [@thisnick](https://github.com/thisnick)! - Fix slow startup by avoiding repeated full-profile reads for completed recall history.

## 1.3.1

### Patch Changes

- [#343](https://github.com/thisnick/agent-wechat/pull/343) [`139e9e8`](https://github.com/thisnick/agent-wechat/commit/139e9e85a9180fac8e40a4f139bafacbbd3cd396) Thanks [@thisnick](https://github.com/thisnick)! - Recognize MOV, 3GP, 3G2 and MJ2 attachments as videos and prepare them as MP4 playback, including older QuickTime movies without an `ftyp` header. Add an Original video choice in the desktop and web attachment review to include the unchanged source alongside playback. Use the verified container type for original-video download extensions and show a fallback when the browser cannot preview a selected video.

- [#345](https://github.com/thisnick/agent-wechat/pull/345) [`956459a`](https://github.com/thisnick/agent-wechat/commit/956459a75980a6099b1472bdceb1cdd72a4c1f47) Thanks [@thisnick](https://github.com/thisnick)! - Allow group mentions in quoted text replies, retaining the original mention names and quote reference across recovery. Add quotes for ordinary/shared stickers, music/video cards, shared contacts, static locations and forwarded-message summaries while keeping unsupported or recalled targets blocked.

## 1.3.1-beta.0

### Patch Changes

- [#343](https://github.com/thisnick/agent-wechat/pull/343) [`139e9e8`](https://github.com/thisnick/agent-wechat/commit/139e9e85a9180fac8e40a4f139bafacbbd3cd396) Thanks [@thisnick](https://github.com/thisnick)! - Recognize MOV, 3GP, 3G2 and MJ2 attachments as videos and prepare them as MP4 playback, including older QuickTime movies without an `ftyp` header. Add an Original video choice in the desktop and web attachment review to include the unchanged source alongside playback. Use the verified container type for original-video download extensions and show a fallback when the browser cannot preview a selected video.

- [#345](https://github.com/thisnick/agent-wechat/pull/345) [`956459a`](https://github.com/thisnick/agent-wechat/commit/956459a75980a6099b1472bdceb1cdd72a4c1f47) Thanks [@thisnick](https://github.com/thisnick)! - Allow group mentions in quoted text replies, retaining the original mention names and quote reference across recovery. Add quotes for ordinary/shared stickers, music/video cards, shared contacts, static locations and forwarded-message summaries while keeping unsupported or recalled targets blocked.

## 1.3.0

### Minor Changes

- [#328](https://github.com/thisnick/agent-wechat/pull/328) [`28f8ea8`](https://github.com/thisnick/agent-wechat/commit/28f8ea85f08d2811b162dc84b228a3ab6c25f690) Thanks [@thisnick](https://github.com/thisnick)! - Receive and read static location pins from profile history as structured coordinates, place names and addresses, with a readable text body. Location cards provide a place search near the shared coordinates, a direct Google Maps pin and coordinate copying, without converting coordinates. Preserve the supplied map type and leave the coordinate system unknown. Show location-sharing notices (application subtype 17) as supplied text without joining live tracking. OpenClaw applies its existing sender, mention and recall rules. Retained static pins can recover into ordinary profile history; live-tracking controls remain separate and unsupported. Location thumbnails and official preview-cache compatibility are not implemented.

- [#340](https://github.com/thisnick/agent-wechat/pull/340) [`5aef80e`](https://github.com/thisnick/agent-wechat/commit/5aef80ef4c3b43ac655ff7c4900690b87dafeff6) Thanks [@thisnick](https://github.com/thisnick)! - Publish the Rust protocol and official-profile libraries, with their media and
  platform dependencies, as part of the native release. Add Rust library reference
  documentation, standalone package validation and checks for aligned dependency
  versions and safe publication recovery.

### Patch Changes

- [#334](https://github.com/thisnick/agent-wechat/pull/334) [`a940706`](https://github.com/thisnick/agent-wechat/commit/a940706d1f290936d2cfa343e0b6a7872e1c08b7) Thanks [@thisnick](https://github.com/thisnick)! - Allow history and cached media reads to run alongside account updates using request-owned WAL snapshots. Separate incoming download limits from the send queue, release the account writer during download and sync network waits, and preserve login, cancellation and local repair checks before committing results. Keep serialized reads for other journal modes and expose read timings in HTTP response headers.

- [#332](https://github.com/thisnick/agent-wechat/pull/332) [`a064296`](https://github.com/thisnick/agent-wechat/commit/a064296263ddf11f0c26c30ef40d70f280bccdac) Thanks [@thisnick](https://github.com/thisnick)! - Restrict group-wide mentions to the group owner and administrators. Refresh the administrator list from WeChat into the official profile and expose administrator IDs and mention eligibility through group info. Check permission before queuing and submitting a new message, while retaining existing send receipts and idempotency.

  Show Everyone in the composer when the server permits it, preserve drafts after permission changes, and retain the existing behavior with older servers that omit the permission field.

- [#338](https://github.com/thisnick/agent-wechat/pull/338) [`bb2c31b`](https://github.com/thisnick/agent-wechat/commit/bb2c31bbe003647bbacbd9da03161c950281bc88) Thanks [@thisnick](https://github.com/thisnick)! - Prepare large JPEG photos with reduced-resolution decoding, including 50-megapixel camera images, while retaining source, dimension and output limits. Show an actionable error when an image exceeds processing limits or cannot be decoded, without retrying its send automatically.

- [`7527cfc`](https://github.com/thisnick/agent-wechat/commit/7527cfc455be74b258cba34f75f38523b59ba1c7) Thanks [@thisnick](https://github.com/thisnick)! - Declare the project MIT license in package metadata and include its text with npm packages, native release notices, desktop resources, and the native container. Preserve all existing third-party license notices.

- [#328](https://github.com/thisnick/agent-wechat/pull/328) [`28f8ea8`](https://github.com/thisnick/agent-wechat/commit/28f8ea85f08d2811b162dc84b228a3ab6c25f690) Thanks [@thisnick](https://github.com/thisnick)! - Show plain system notices, including location-sharing end notices, with their supplied text and without attributing the transport peer as their author. Desktop and web clients display them as centered notices without an avatar or sender name. Recall messages retain their separate author-evidence handling, and raw system XML is not exposed as message text.

- [#328](https://github.com/thisnick/agent-wechat/pull/328) [`28f8ea8`](https://github.com/thisnick/agent-wechat/commit/28f8ea85f08d2811b162dc84b228a3ab6c25f690) Thanks [@thisnick](https://github.com/thisnick)! - Correct the cancellation and codec-format fields in outgoing voice uploads so SILK notes declare format 4 in the transmitted request, including continuation and final ranges.

## 1.3.0-beta.1

### Patch Changes

- [#338](https://github.com/thisnick/agent-wechat/pull/338) [`bb2c31b`](https://github.com/thisnick/agent-wechat/commit/bb2c31bbe003647bbacbd9da03161c950281bc88) Thanks [@thisnick](https://github.com/thisnick)! - Prepare large JPEG photos with reduced-resolution decoding, including 50-megapixel camera images, while retaining source, dimension and output limits. Show an actionable error when an image exceeds processing limits or cannot be decoded, without retrying its send automatically.

## 1.3.0-beta.0

### Minor Changes

- [#328](https://github.com/thisnick/agent-wechat/pull/328) [`28f8ea8`](https://github.com/thisnick/agent-wechat/commit/28f8ea85f08d2811b162dc84b228a3ab6c25f690) Thanks [@thisnick](https://github.com/thisnick)! - Receive and read static location pins from profile history as structured coordinates, place names and addresses, with a readable text body. Location cards provide a place search near the shared coordinates, a direct Google Maps pin and coordinate copying, without converting coordinates. Preserve the supplied map type and leave the coordinate system unknown. Show location-sharing notices (application subtype 17) as supplied text without joining live tracking. OpenClaw applies its existing sender, mention and recall rules. Retained static pins can recover into ordinary profile history; live-tracking controls remain separate and unsupported. Location thumbnails and official preview-cache compatibility are not implemented.

### Patch Changes

- [#334](https://github.com/thisnick/agent-wechat/pull/334) [`a940706`](https://github.com/thisnick/agent-wechat/commit/a940706d1f290936d2cfa343e0b6a7872e1c08b7) Thanks [@thisnick](https://github.com/thisnick)! - Allow history and cached media reads to run alongside account updates using request-owned WAL snapshots. Separate incoming download limits from the send queue, release the account writer during download and sync network waits, and preserve login, cancellation and local repair checks before committing results. Keep serialized reads for other journal modes and expose read timings in HTTP response headers.

- [#332](https://github.com/thisnick/agent-wechat/pull/332) [`a064296`](https://github.com/thisnick/agent-wechat/commit/a064296263ddf11f0c26c30ef40d70f280bccdac) Thanks [@thisnick](https://github.com/thisnick)! - Restrict group-wide mentions to the group owner and administrators. Refresh the administrator list from WeChat into the official profile and expose administrator IDs and mention eligibility through group info. Check permission before queuing and submitting a new message, while retaining existing send receipts and idempotency.

  Show Everyone in the composer when the server permits it, preserve drafts after permission changes, and retain the existing behavior with older servers that omit the permission field.

- [`7527cfc`](https://github.com/thisnick/agent-wechat/commit/7527cfc455be74b258cba34f75f38523b59ba1c7) Thanks [@thisnick](https://github.com/thisnick)! - Declare the project MIT license in package metadata and include its text with npm packages, native release notices, desktop resources, and the native container. Preserve all existing third-party license notices.

- [#328](https://github.com/thisnick/agent-wechat/pull/328) [`28f8ea8`](https://github.com/thisnick/agent-wechat/commit/28f8ea85f08d2811b162dc84b228a3ab6c25f690) Thanks [@thisnick](https://github.com/thisnick)! - Show plain system notices, including location-sharing end notices, with their supplied text and without attributing the transport peer as their author. Desktop and web clients display them as centered notices without an avatar or sender name. Recall messages retain their separate author-evidence handling, and raw system XML is not exposed as message text.

- [#328](https://github.com/thisnick/agent-wechat/pull/328) [`28f8ea8`](https://github.com/thisnick/agent-wechat/commit/28f8ea85f08d2811b162dc84b228a3ab6c25f690) Thanks [@thisnick](https://github.com/thisnick)! - Correct the cancellation and codec-format fields in outgoing voice uploads so SILK notes declare format 4 in the transmitted request, including continuation and final ranges.

## 1.2.0

## 1.1.0

### Minor Changes

- [#316](https://github.com/thisnick/agent-wechat/pull/316) [`8e007d7`](https://github.com/thisnick/agent-wechat/commit/8e007d70f04db207f9be34c913bceb759ca633fc) Thanks [@thisnick](https://github.com/thisnick)! - Add inline group mentions to the message composer, with member search, removable mentions and saved recipient identities. Keep attachment and mention actions in the bottom toolbar. Extend the native API to preserve inline positions using shared member names, and expose group mentions and quoted text replies through OpenClaw's existing message tool, including queued-send recovery.

- [#314](https://github.com/thisnick/agent-wechat/pull/314) [`34b0204`](https://github.com/thisnick/agent-wechat/commit/34b02044bd53357559a5d1fd125e9b3ef602399f) Thanks [@thisnick](https://github.com/thisnick)! - Send ordinary group-text mentions through repeated CLI --mention flags, --mention-all, and structured API/SDK options. Resolve visible names from the group profile and retain generated text/source metadata across send replay and official-format writeback. Recognize received all-members mentions and apply them to OpenClaw's group mention gate. Reject unsupported quote/media combinations and ambiguous member lists.

- [#301](https://github.com/thisnick/agent-wechat/pull/301) [`bafeb28`](https://github.com/thisnick/agent-wechat/commit/bafeb28e06ff91dce78fa030a3a08cbed6a83a3c) Thanks [@thisnick](https://github.com/thisnick)! - Add profile-derived peer classification to contact, thread, group and member reads, including official/business account kinds and cached multilingual OpenIM labels. Keep conversation kind and relationship separate, with unknown values preserved. Incoming ordinary business metadata updates both the official business row and contact extra data in one transaction. Existing schema, frontend and routing policies are unchanged; separate OpenIM synchronization remains unsupported.

### Patch Changes

- [#313](https://github.com/thisnick/agent-wechat/pull/313) [`16934c3`](https://github.com/thisnick/agent-wechat/commit/16934c3bfb25118b819476d5c93ed715570547df) Thanks [@thisnick](https://github.com/thisnick)! - Display shared text and URLs, WeChat Channels card metadata, plain group announcements, and file-upload notices instead of unsupported messages. Support quoted text/card/announcement replies and received notice quotes, while preserving recall suppression and stored source bytes. Upload notices do not start media transfers or OpenClaw model work.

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

- [#232](https://github.com/thisnick/agent-wechat/pull/232) [`b281c4c`](https://github.com/thisnick/agent-wechat/commit/b281c4cbc9e0d874bfb852bddf9668b8159249b6) Thanks [@thisnick](https://github.com/thisnick)! - Add optional account-wide archive tools for thread discovery, cross-thread search, selected-thread history, exact message lookup and attachment retrieval. OpenClaw tool policies control access without a second plugin permission list; default tools remain restricted to the current thread. Archive tools preserve verified media paths, image content and bounded download status handling.

  Add the account-scoped local message search endpoint with retained, query-bound pagination across threads, preserving peer identities, edits and deletion tombstones during continuation.

- [#257](https://github.com/thisnick/agent-wechat/pull/257) [`2d0b57c`](https://github.com/thisnick/agent-wechat/commit/2d0b57c3f2f5141aa85515a29384e50668c8928d) Thanks [@thisnick](https://github.com/thisnick)! - Add admin-scoped native group creation, rename, membership, own display name, announcement clearing, leave and group notification operations with stable idempotency keys and retained uncertain outcomes. Split member list and exact lookup, refresh server group details, and expose matching API/SDK methods.

  Add the owner-only `wechat_group_info` OpenClaw tool. Recognized incoming group metadata updates are saved before events; unknown sync controls remain pending. Automatic propagation of every edit made on another device is not established.

- [#255](https://github.com/thisnick/agent-wechat/pull/255) [`673c2c3`](https://github.com/thisnick/agent-wechat/commit/673c2c3c41e96d5d76b42682ab88b79348963a70) Thanks [@thisnick](https://github.com/thisnick)! - Add native ordinary-file transfers up to 512 MiB, including large-file routing, upload completion receipts, verified download readback, and persisted file-message reservations. Apply the file limit consistently in the daemon, CLI, SDK, and OpenClaw while retaining the existing image, video, and voice limits. Stream large file retrievals in the CLI and OpenClaw without base64 conversion. Keep ordinary-file transfers from blocking account heartbeats and incoming sync. An operator can request full verification of a completed upload on the original job only when message submission has never started. Interrupted or uncertain message reservations require review before another send.

  Keep the submitted OpenClaw job ID and idempotency key available when status polling times out or fails, without repeating the send.

- [#241](https://github.com/thisnick/agent-wechat/pull/241) [`6c16321`](https://github.com/thisnick/agent-wechat/commit/6c16321abd7a8554a291bac0b2f65e95a39e89db) Thanks [@thisnick](https://github.com/thisnick)! - Add durable own-message recalls through the native daemon and `wx messages recall`, using exact message/server identities and private submission receipts. Preserve uncertain outcomes without automatic resubmission, handle incoming recall controls with durable account-scoped markers and events, suppress recalled message/quote/media content, and report pending recall work in profile-copy completeness checks.

  Preserve existing native registry and control database families when admission or migration fails, including their WAL, shared-memory and rollback-journal companions.

- [#237](https://github.com/thisnick/agent-wechat/pull/237) [`4f82fd9`](https://github.com/thisnick/agent-wechat/commit/4f82fd96ffa30e87258df178feffb127e7a05393) Thanks [@thisnick](https://github.com/thisnick)! - Add macOS ARM64 and native Windows x64/ARM64 release targets, portable private-file and daemon ownership handling, and ownership-bound graceful shutdown. Extend verified npm provisioning and OpenClaw managed hosting to these targets. Build candidate artifacts on native CI workers; live account and official-app profile compatibility require separate platform acceptance and are not established by the offline smoke tests.

  Apply the same private directory/file protections to WXGF decoder and media encoder scratch data, including owner-only Windows ACLs.

  Create scratch files and directories with an explicit current-user owner and private permissions from the start, including when Windows runs with an elevated administrator token.

- [#261](https://github.com/thisnick/agent-wechat/pull/261) [`e12e189`](https://github.com/thisnick/agent-wechat/commit/e12e1899910641730927fb8f5d603d2f3f2c61f5) Thanks [@thisnick](https://github.com/thisnick)! - Add native quoted text replies through the send API, TypeScript SDK and `wx messages send` quote flags. Resolve the original from saved history using its local message ID and exact server ID, retain encrypted reference material for idempotent sends, and write accepted replies into supported profiles.

  Resolve saved quote targets for voice, video, files, link cards and quoted replies in addition to text and images. Initial quote sending has static and synthetic coverage; live server acceptance and recipient rendering remain unverified.

- [#243](https://github.com/thisnick/agent-wechat/pull/243) [`d123c6e`](https://github.com/thisnick/agent-wechat/commit/d123c6e12829ed64ad74ceca971b38952d8ba012) Thanks [@thisnick](https://github.com/thisnick)! - Restore received link/music/video share titles, descriptions and URLs with optional verified thumbnail previews. Add a durable `share` send type, CLI `--share` payload and current-conversation `wechat_send_share` tool. Share submission and thumbnail interoperability still require verification with live official installs.

- [#255](https://github.com/thisnick/agent-wechat/pull/255) [`673c2c3`](https://github.com/thisnick/agent-wechat/commit/673c2c3c41e96d5d76b42682ab88b79348963a70) Thanks [@thisnick](https://github.com/thisnick)! - Add normal/original video sends for MP4 sources through 50 MiB. Prepare and verify a compressed playback copy before uploading; original mode also uploads and verifies the unchanged source. Save prepared bytes and separate upload identities for recovery, preserve uncertain send handling, and expose videoQuality through the HTTP API, SDK, CLI --video-quality and OpenClaw message channelData. Honor OpenClaw forceDocument/asDocument to send media as ordinary files.

- [#298](https://github.com/thisnick/agent-wechat/pull/298) [`acbc39d`](https://github.com/thisnick/agent-wechat/commit/acbc39d8039943de2f61054a249a0a0cbefb685c) Thanks [@thisnick](https://github.com/thisnick)! - Add backend thread pinning for ordinary direct chats and active groups. Chat responses include nullable saved pin state; new lists place pinned chats first. Add admin-only pin/unpin API, SDK and CLI operations using the existing idempotency and recovery journal. Recognized incoming pin changes update the official profile and emit thread.updated. Built-in peers and unknown updates remain unsupported; the frontend is unchanged.

### Patch Changes

- [#271](https://github.com/thisnick/agent-wechat/pull/271) [`083d90d`](https://github.com/thisnick/agent-wechat/commit/083d90d40d47b4589e2e65b13770b95e6fc3b626) Thanks [@thisnick](https://github.com/thisnick)! - Batch local recall checks for quoted originals when reading history pages. Reuse
  one page-scoped journal lookup and grouped profile queries instead of repeating
  database reads for every quote. Preserve embedded excerpts, recall suppression,
  conversation boundaries and fresh checks on subsequent requests.

- [#286](https://github.com/thisnick/agent-wechat/pull/286) [`2c2a02c`](https://github.com/thisnick/agent-wechat/commit/2c2a02c704a563dafcdb9c616ce22ec70e620d4b) Thanks [@thisnick](https://github.com/thisnick)! - Render compact link cards, images and stickers inside quotes using the received reply content. Include structured quoted article, music and video cards in the API, and support eligible shared-sticker originals and thumbnails through the validated media pipeline. Preserve reply-owned media, account isolation and recall restrictions without fetching stored originals to fill quotes. Keep older OpenClaw queued excerpts compatible with the new display fields while retaining checks on their original content. Show the reply text in desktop notifications for quoted replies instead of labeling them as attachments.

- [#268](https://github.com/thisnick/agent-wechat/pull/268) [`f31be38`](https://github.com/thisnick/agent-wechat/commit/f31be388fc17807657555a0130df72da85cc79e5) Thanks [@thisnick](https://github.com/thisnick)! - Reuse a history request's captured profile snapshot when checking quoted-message recalls, avoiding repeated full-profile copies and hashing. Capture unfiltered history membership without reading message bodies, then load and normalize only the delivered page. Preserve fresh reads between requests, content search and recall suppression.

- [#236](https://github.com/thisnick/agent-wechat/pull/236) [`16824e7`](https://github.com/thisnick/agent-wechat/commit/16824e7bad780b18519c7f017a9ae05511ee3857) Thanks [@thisnick](https://github.com/thisnick)! - Accept complete images with trailing source data while preserving downloaded bytes and integrity hashes. Use format-specific JPEG, PNG, GIF and WebP boundaries, decode static WebP images correctly, retain animated frames, and report fixed image-validation reasons instead of a generic media-processing failure.

  Read supported incoming WXGF containers through a bounded FFmpeg decoder, retaining original bytes in the server and official DAT cache. Provide separately encrypted, source-bound JPEG still previews for OpenClaw vision and quote retrieval. Source animation timing/transparency and sticker sending remain outside this change.

  Download incoming files advertising attachment encryption version 0 through the verified native CDN path, preserving strict advertised size/checksum validation. Report unsupported or malformed attachment metadata as specific media errors instead of `unsupported_profile`; PDFs remain byte-preserving file-path references in OpenClaw.

- [#275](https://github.com/thisnick/agent-wechat/pull/275) [`fd5b127`](https://github.com/thisnick/agent-wechat/commit/fd5b12739e6591f81223f2b25aa6bd4e54aa3c2e) Thanks [@thisnick](https://github.com/thisnick)! - Sign out locally when WeChat rejects the current push, heartbeat or sync session
  with an authentication-required error. Stop automatic reconnect and session-renewal
  attempts, retain profiles and history, and publish the failure source and service
  code in account events. Late failures cannot sign out a newer login.

- [#222](https://github.com/thisnick/agent-wechat/pull/222) [`dad905d`](https://github.com/thisnick/agent-wechat/commit/dad905dad01bc6b1c7237604244592be54e2c6a2) Thanks [@thisnick](https://github.com/thisnick)! - Validate supported official table columns by name instead of physical order. Previously, an unread table with `create_time` before `local_id` could let a new message reach history but fail the thread update, preventing OpenClaw from receiving its committed event. Preserve strict column attributes, keys and indexes, and recover retained messages without another network send or duplicate event.

- [#244](https://github.com/thisnick/agent-wechat/pull/244) [`c49f335`](https://github.com/thisnick/agent-wechat/commit/c49f335362a145b18fb10e876b5c240868af4c7f) Thanks [@thisnick](https://github.com/thisnick)! - Add experimental handling for the server-directed LAN challenge during desktop phone/QR login. Advertise local IPv4 addresses through the native login service and answer the phone's temporary TCP token exchange, with cancellation, expiry and one upload per attempt. Live challenge acceptance remains unverified.

- [#220](https://github.com/thisnick/agent-wechat/pull/220) [`afbeddc`](https://github.com/thisnick/agent-wechat/commit/afbeddcfe83f5812f28581c66a08821bbc5f28a1) Thanks [@thisnick](https://github.com/thisnick)! - Resolve continued native message pages from their retained message IDs instead of decoding the entire thread again for every page. Preserve stable membership, current edits, deletion tombstones and account/query checks. Allow a bounded thirty-minute history view so large downloads can finish without the former five-minute cursor expiry.

- [#270](https://github.com/thisnick/agent-wechat/pull/270) [`621298c`](https://github.com/thisnick/agent-wechat/commit/621298c4143d87d554153587f14452acbb785589) Thanks [@thisnick](https://github.com/thisnick)! - Use only the quoted content embedded in replies delivered by WeChat's server protocol. Include parsed quote text, link-card fields, image availability and sender metadata in normal message responses without substituting a stored original. Remove `GET /messages/{id}/quote`, the SDK's `quotedMessage` method and the separate quote-resolution response types; read quotes through the normal message endpoint and message lists. Keep local recall checks and quoted-author admission. Retrieve images using quote-owned metadata; preserve comments and unavailable status for other quoted media. Sending quoted replies continues through the normal send endpoint with the stored target's message ID and server ID.

- [#234](https://github.com/thisnick/agent-wechat/pull/234) [`a59b59d`](https://github.com/thisnick/agent-wechat/commit/a59b59d0a0dd465d5991daa72f47a5f9ed9431fc) Thanks [@thisnick](https://github.com/thisnick)! - Support text and image quotes with parent-bound same-chat original lookup, bounded embedded-content fallback when the original is absent, and verified quoted-image delivery to OpenClaw. Preserve comments and explicit pending/expired status, keep image source identity, enforce quoted-author admission for default tools, and restore bounded forwarded chat bundle rendering from the stable release.

- [#217](https://github.com/thisnick/agent-wechat/pull/217) [`cc5a217`](https://github.com/thisnick/agent-wechat/commit/cc5a2175ad7fd5ae972f2126aaa1e2498575faf9) Thanks [@thisnick](https://github.com/thisnick)! - Keep generated release notes outside the build checkout so native release manifests correctly identify clean source. Reject dirty architecture fragments before publishing release assets, rather than waiting for the npm and image publication gates.

- [#251](https://github.com/thisnick/agent-wechat/pull/251) [`7f85e93`](https://github.com/thisnick/agent-wechat/commit/7f85e93689fb94feb09adcc97ddad94cb018a523) Thanks [@thisnick](https://github.com/thisnick)! - Complete verified self-to-self `HandOffMaster` notifications with an empty argument or an empty handoff list using inner opcode 4 and the supported attributes, plus peer-directed `packagesUpdated`/`newPackage` notifications. These forms have no local profile effect in the Linux x64 4.1.13.26 client. Retain their original bytes and projection receipts so supported batches can finish, while handoff items, other inner opcodes, extra handoff attributes and unsupported controls continue to block the official profile checkpoint.

- [#259](https://github.com/thisnick/agent-wechat/pull/259) [`940719e`](https://github.com/thisnick/agent-wechat/commit/940719e22847a953d5d45427a066df723821ce46) Thanks [@thisnick](https://github.com/thisnick)! - Accept 64-bit last-message timestamps in incoming read controls while retaining the notification timestamp as the unread cutoff. Preserve the once-only partial unread effect and the remaining session-exit checkpoint barrier.

  Apply the supported unread-clear portion of incoming opcode-2 chat-entry controls once for existing visible ordinary chats. Preserve newer unread messages, uncertain-attempt markers and the complete-control checkpoint barrier. Report successful entry read changes through `thread.read-state` with `origin: remote_entry_read` and `completeControl: false`.

  Recognize narrowly verified Linux control forms without local profile effects: status opcodes 3, 15 and 16, system ClientCheckGetExtInfo and mmchatroombarannouncememt entries, and self-to-self type-10002 appmsg subtype 35. Preserve encrypted original bytes and deduplicated classification receipts. Normalize validated incoming group sender prefixes before parsing supported recalls; unsupported recall fields and other controls remain pending.

- [#223](https://github.com/thisnick/agent-wechat/pull/223) [`700f2c1`](https://github.com/thisnick/agent-wechat/commit/700f2c132eecd0fe16a80b5fee10efd1d2c3fdb9) Thanks [@thisnick](https://github.com/thisnick)! - Make whole-thread marking the only public read operation. Remove message-selection flags and request fields, keep expected-version checks, and mark a thread after confirmed OpenClaw model handoff unless reads are disabled. Add durable native cross-device read notifications that retain uncertain outcomes without automatic resubmission. Apply recognized incoming unread-clear controls while retaining unsupported session-exit behavior.

- [#228](https://github.com/thisnick/agent-wechat/pull/228) [`b4c9e8a`](https://github.com/thisnick/agent-wechat/commit/b4c9e8a1886abdf773d9cefff45474646fcef9d7) Thanks [@thisnick](https://github.com/thisnick)! - Receive incoming work over an authenticated persistent WeChat connection and sync immediately on native push notifications. Preserve server-directed heartbeats and transport keepalives, reconnect with bounded backoff, and fall back to heartbeat polling when the persistent connection is unavailable. Expose the active incoming transport in account status and retain durable sync, account isolation and logout fences.

  Bound stalled HTTP event streams so OpenClaw can reconnect and replay its durable cursor after a network interruption, including connections that remain open without receiving keepalives.

- [#248](https://github.com/thisnick/agent-wechat/pull/248) [`112ad51`](https://github.com/thisnick/agent-wechat/commit/112ad51a96491a060495bac661a77783ec16597c) Thanks [@thisnick](https://github.com/thisnick)! - Send outgoing voice as notes of up to 60 seconds, WeChat's single-message limit, instead of 10-second notes. Longer audio splits into the fewest equal-length notes and keeps per-note IDs, partial results and `needs_review` on uncertainty. Notes above 32 KiB of SILK (about 15 seconds) are uploaded as consecutive offset ranges of one voice message; that upload path has offline fixtures only and still requires live verification.

- [#262](https://github.com/thisnick/agent-wechat/pull/262) [`c1147ed`](https://github.com/thisnick/agent-wechat/commit/c1147edca08fc2cdb126ac591a54b67b75077f37) Thanks [@thisnick](https://github.com/thisnick)! - Match official recall rows and notices, derive API sender and direction from existing message and receipt evidence without new author columns, and remove recalled entries from supported official message search indexes. Keep unknown authors unset and leave unsupported index layouts pending for repair.

- [#282](https://github.com/thisnick/agent-wechat/pull/282) [`3f55bd1`](https://github.com/thisnick/agent-wechat/commit/3f55bd14ff6522467a05c87535635ded52a95e21) Thanks [@thisnick](https://github.com/thisnick)! - Expose saved direct-chat and group notification preferences as nullable `muted` values on thread lists and detail, using batched local reads per page. Receive phone contact changes through the independent contact sync stream, retain unsupported controls, and preserve official cursor publication and restart fences. Profile exports also wait for the contact checkpoint receipt. Ignore unmapped contact notices without selectors so they cannot interrupt message catch-up.

  Add native desktop notifications for new incoming messages in known unmuted chats, including when the window is hidden. Suppress history, outgoing messages, duplicates, stale mute state and the currently focused conversation. Add a settings toggle and click-to-open navigation.

  Support direct-chat mute/unmute through the existing thread notification API and CLI alongside group controls. Add signed desktop update discovery, channel settings, verified downloads, graceful install/restart, and final-artifact update manifests in the release workflow.

- [#253](https://github.com/thisnick/agent-wechat/pull/253) [`e259b46`](https://github.com/thisnick/agent-wechat/commit/e259b462a7dc7e6511a2680cb76c84b066229bb1) Thanks [@thisnick](https://github.com/thisnick)! - Correct metadata for voice notes uploaded in multiple requests by including the client-ID buffer only in the first request. Notes continue to support up to 60 seconds.

## 1.0.0-beta.20

### Minor Changes

- [#298](https://github.com/thisnick/agent-wechat/pull/298) [`acbc39d`](https://github.com/thisnick/agent-wechat/commit/acbc39d8039943de2f61054a249a0a0cbefb685c) Thanks [@thisnick](https://github.com/thisnick)! - Add backend thread pinning for ordinary direct chats and active groups. Chat responses include nullable saved pin state; new lists place pinned chats first. Add admin-only pin/unpin API, SDK and CLI operations using the existing idempotency and recovery journal. Recognized incoming pin changes update the official profile and emit thread.updated. Built-in peers and unknown updates remain unsupported; the frontend is unchanged.

## 1.0.0-beta.19

## 1.0.0-beta.18

## 1.0.0-beta.17

### Patch Changes

- [#286](https://github.com/thisnick/agent-wechat/pull/286) [`2c2a02c`](https://github.com/thisnick/agent-wechat/commit/2c2a02c704a563dafcdb9c616ce22ec70e620d4b) Thanks [@thisnick](https://github.com/thisnick)! - Render compact link cards, images and stickers inside quotes using the received reply content. Include structured quoted article, music and video cards in the API, and support eligible shared-sticker originals and thumbnails through the validated media pipeline. Preserve reply-owned media, account isolation and recall restrictions without fetching stored originals to fill quotes. Keep older OpenClaw queued excerpts compatible with the new display fields while retaining checks on their original content. Show the reply text in desktop notifications for quoted replies instead of labeling them as attachments.

## 1.0.0-beta.16

### Patch Changes

- [#282](https://github.com/thisnick/agent-wechat/pull/282) [`3f55bd1`](https://github.com/thisnick/agent-wechat/commit/3f55bd14ff6522467a05c87535635ded52a95e21) Thanks [@thisnick](https://github.com/thisnick)! - Expose saved direct-chat and group notification preferences as nullable `muted` values on thread lists and detail, using batched local reads per page. Receive phone contact changes through the independent contact sync stream, retain unsupported controls, and preserve official cursor publication and restart fences. Profile exports also wait for the contact checkpoint receipt. Ignore unmapped contact notices without selectors so they cannot interrupt message catch-up.

  Add native desktop notifications for new incoming messages in known unmuted chats, including when the window is hidden. Suppress history, outgoing messages, duplicates, stale mute state and the currently focused conversation. Add a settings toggle and click-to-open navigation.

  Support direct-chat mute/unmute through the existing thread notification API and CLI alongside group controls. Add signed desktop update discovery, channel settings, verified downloads, graceful install/restart, and final-artifact update manifests in the release workflow.

## 1.0.0-beta.15

## 1.0.0-beta.14

### Minor Changes

- [#279](https://github.com/thisnick/agent-wechat/pull/279) [`e31e6c4`](https://github.com/thisnick/agent-wechat/commit/e31e6c47a1c49bd1884403bc7acc1854c07bb43f) Thanks [@thisnick](https://github.com/thisnick)! - Add the AgentWechat desktop app for macOS, Windows and Ubuntu x64/ARM64, with a bundled local hub and CLI, system-keyring credentials, optional HTTPS network access and native file saving. Integrate signed Windows installers and notarized macOS packages into the prerelease release flow. Keep the standalone CLI independent, with protected credential files and a confirmed profile-removal command that retains local files.

  Add a browser chat client with account and group management, quoted replies, confirmed recalls, shared-link cards, searchable history, message previews and group avatars. Support photo/video viewing, zoom and swipe navigation, voice playback, original downloads, visible-avatar refresh, version-checked unread clearing and event-stream updates. Remember recent chats, drafts and verified media on the device without resending uncertain operations.

  Download received thumbnails and voice notes on the hub, and apply a per-account 50 MB default limit to automatic image, video, file and sticker downloads. Expose the policy through Settings, the API and CLI. Batch thread summaries from existing profile data without upstream requests or a separate stored preview model. Improve native profile initialization, group-operation locking and Windows credential/profile handling, with isolated simulator coverage for client workflows.

### Patch Changes

- [#275](https://github.com/thisnick/agent-wechat/pull/275) [`fd5b127`](https://github.com/thisnick/agent-wechat/commit/fd5b12739e6591f81223f2b25aa6bd4e54aa3c2e) Thanks [@thisnick](https://github.com/thisnick)! - Sign out locally when WeChat rejects the current push, heartbeat or sync session
  with an authentication-required error. Stop automatic reconnect and session-renewal
  attempts, retain profiles and history, and publish the failure source and service
  code in account events. Late failures cannot sign out a newer login.

## 1.0.0-beta.13

### Patch Changes

- [#271](https://github.com/thisnick/agent-wechat/pull/271) [`083d90d`](https://github.com/thisnick/agent-wechat/commit/083d90d40d47b4589e2e65b13770b95e6fc3b626) Thanks [@thisnick](https://github.com/thisnick)! - Batch local recall checks for quoted originals when reading history pages. Reuse
  one page-scoped journal lookup and grouped profile queries instead of repeating
  database reads for every quote. Preserve embedded excerpts, recall suppression,
  conversation boundaries and fresh checks on subsequent requests.

- [#268](https://github.com/thisnick/agent-wechat/pull/268) [`f31be38`](https://github.com/thisnick/agent-wechat/commit/f31be388fc17807657555a0130df72da85cc79e5) Thanks [@thisnick](https://github.com/thisnick)! - Reuse a history request's captured profile snapshot when checking quoted-message recalls, avoiding repeated full-profile copies and hashing. Capture unfiltered history membership without reading message bodies, then load and normalize only the delivered page. Preserve fresh reads between requests, content search and recall suppression.

- [#270](https://github.com/thisnick/agent-wechat/pull/270) [`621298c`](https://github.com/thisnick/agent-wechat/commit/621298c4143d87d554153587f14452acbb785589) Thanks [@thisnick](https://github.com/thisnick)! - Use only the quoted content embedded in replies delivered by WeChat's server protocol. Include parsed quote text, link-card fields, image availability and sender metadata in normal message responses without substituting a stored original. Remove `GET /messages/{id}/quote`, the SDK's `quotedMessage` method and the separate quote-resolution response types; read quotes through the normal message endpoint and message lists. Keep local recall checks and quoted-author admission. Retrieve images using quote-owned metadata; preserve comments and unavailable status for other quoted media. Sending quoted replies continues through the normal send endpoint with the stored target's message ID and server ID.

## 1.0.0-beta.12

### Minor Changes

- [#257](https://github.com/thisnick/agent-wechat/pull/257) [`2d0b57c`](https://github.com/thisnick/agent-wechat/commit/2d0b57c3f2f5141aa85515a29384e50668c8928d) Thanks [@thisnick](https://github.com/thisnick)! - Add admin-scoped native group creation, rename, membership, own display name, announcement clearing, leave and group notification operations with stable idempotency keys and retained uncertain outcomes. Split member list and exact lookup, refresh server group details, and expose matching API/SDK methods.

  Add the owner-only `wechat_group_info` OpenClaw tool. Recognized incoming group metadata updates are saved before events; unknown sync controls remain pending. Automatic propagation of every edit made on another device is not established.

- [#255](https://github.com/thisnick/agent-wechat/pull/255) [`673c2c3`](https://github.com/thisnick/agent-wechat/commit/673c2c3c41e96d5d76b42682ab88b79348963a70) Thanks [@thisnick](https://github.com/thisnick)! - Add native ordinary-file transfers up to 512 MiB, including large-file routing, upload completion receipts, verified download readback, and persisted file-message reservations. Apply the file limit consistently in the daemon, CLI, SDK, and OpenClaw while retaining the existing image, video, and voice limits. Stream large file retrievals in the CLI and OpenClaw without base64 conversion. Keep ordinary-file transfers from blocking account heartbeats and incoming sync. An operator can request full verification of a completed upload on the original job only when message submission has never started. Interrupted or uncertain message reservations require review before another send.

  Keep the submitted OpenClaw job ID and idempotency key available when status polling times out or fails, without repeating the send.

- [#261](https://github.com/thisnick/agent-wechat/pull/261) [`e12e189`](https://github.com/thisnick/agent-wechat/commit/e12e1899910641730927fb8f5d603d2f3f2c61f5) Thanks [@thisnick](https://github.com/thisnick)! - Add native quoted text replies through the send API, TypeScript SDK and `wx messages send` quote flags. Resolve the original from saved history using its local message ID and exact server ID, retain encrypted reference material for idempotent sends, and write accepted replies into supported profiles.

  Resolve saved quote targets for voice, video, files, link cards and quoted replies in addition to text and images. Initial quote sending has static and synthetic coverage; live server acceptance and recipient rendering remain unverified.

- [#255](https://github.com/thisnick/agent-wechat/pull/255) [`673c2c3`](https://github.com/thisnick/agent-wechat/commit/673c2c3c41e96d5d76b42682ab88b79348963a70) Thanks [@thisnick](https://github.com/thisnick)! - Add normal/original video sends for MP4 sources through 50 MiB. Prepare and verify a compressed playback copy before uploading; original mode also uploads and verifies the unchanged source. Save prepared bytes and separate upload identities for recovery, preserve uncertain send handling, and expose videoQuality through the HTTP API, SDK, CLI --video-quality and OpenClaw message channelData. Honor OpenClaw forceDocument/asDocument to send media as ordinary files.

### Patch Changes

- [#259](https://github.com/thisnick/agent-wechat/pull/259) [`940719e`](https://github.com/thisnick/agent-wechat/commit/940719e22847a953d5d45427a066df723821ce46) Thanks [@thisnick](https://github.com/thisnick)! - Accept 64-bit last-message timestamps in incoming read controls while retaining the notification timestamp as the unread cutoff. Preserve the once-only partial unread effect and the remaining session-exit checkpoint barrier.

  Apply the supported unread-clear portion of incoming opcode-2 chat-entry controls once for existing visible ordinary chats. Preserve newer unread messages, uncertain-attempt markers and the complete-control checkpoint barrier. Report successful entry read changes through `thread.read-state` with `origin: remote_entry_read` and `completeControl: false`.

  Recognize narrowly verified Linux control forms without local profile effects: status opcodes 3, 15 and 16, system ClientCheckGetExtInfo and mmchatroombarannouncememt entries, and self-to-self type-10002 appmsg subtype 35. Preserve encrypted original bytes and deduplicated classification receipts. Normalize validated incoming group sender prefixes before parsing supported recalls; unsupported recall fields and other controls remain pending.

- [#262](https://github.com/thisnick/agent-wechat/pull/262) [`c1147ed`](https://github.com/thisnick/agent-wechat/commit/c1147edca08fc2cdb126ac591a54b67b75077f37) Thanks [@thisnick](https://github.com/thisnick)! - Match official recall rows and notices, derive API sender and direction from existing message and receipt evidence without new author columns, and remove recalled entries from supported official message search indexes. Keep unknown authors unset and leave unsupported index layouts pending for repair.

## 1.0.0-beta.11

### Patch Changes

- [#253](https://github.com/thisnick/agent-wechat/pull/253) [`e259b46`](https://github.com/thisnick/agent-wechat/commit/e259b462a7dc7e6511a2680cb76c84b066229bb1) Thanks [@thisnick](https://github.com/thisnick)! - Correct metadata for voice notes uploaded in multiple requests by including the client-ID buffer only in the first request. Notes continue to support up to 60 seconds.

## 1.0.0-beta.10

### Patch Changes

- [#251](https://github.com/thisnick/agent-wechat/pull/251) [`7f85e93`](https://github.com/thisnick/agent-wechat/commit/7f85e93689fb94feb09adcc97ddad94cb018a523) Thanks [@thisnick](https://github.com/thisnick)! - Complete verified self-to-self `HandOffMaster` notifications with an empty argument or an empty handoff list using inner opcode 4 and the supported attributes, plus peer-directed `packagesUpdated`/`newPackage` notifications. These forms have no local profile effect in the Linux x64 4.1.13.26 client. Retain their original bytes and projection receipts so supported batches can finish, while handoff items, other inner opcodes, extra handoff attributes and unsupported controls continue to block the official profile checkpoint.

- [#248](https://github.com/thisnick/agent-wechat/pull/248) [`112ad51`](https://github.com/thisnick/agent-wechat/commit/112ad51a96491a060495bac661a77783ec16597c) Thanks [@thisnick](https://github.com/thisnick)! - Send outgoing voice as notes of up to 60 seconds, WeChat's single-message limit, instead of 10-second notes. Longer audio splits into the fewest equal-length notes and keeps per-note IDs, partial results and `needs_review` on uncertainty. Notes above 32 KiB of SILK (about 15 seconds) are uploaded as consecutive offset ranges of one voice message; that upload path has offline fixtures only and still requires live verification.

## 1.0.0-beta.9

### Minor Changes

- [#241](https://github.com/thisnick/agent-wechat/pull/241) [`6c16321`](https://github.com/thisnick/agent-wechat/commit/6c16321abd7a8554a291bac0b2f65e95a39e89db) Thanks [@thisnick](https://github.com/thisnick)! - Add durable own-message recalls through the native daemon and `wx messages recall`, using exact message/server identities and private submission receipts. Preserve uncertain outcomes without automatic resubmission, handle incoming recall controls with durable account-scoped markers and events, suppress recalled message/quote/media content, and report pending recall work in profile-copy completeness checks.

  Preserve existing native registry and control database families when admission or migration fails, including their WAL, shared-memory and rollback-journal companions.

- [#237](https://github.com/thisnick/agent-wechat/pull/237) [`4f82fd9`](https://github.com/thisnick/agent-wechat/commit/4f82fd96ffa30e87258df178feffb127e7a05393) Thanks [@thisnick](https://github.com/thisnick)! - Add macOS ARM64 and native Windows x64/ARM64 release targets, portable private-file and daemon ownership handling, and ownership-bound graceful shutdown. Extend verified npm provisioning and OpenClaw managed hosting to these targets. Build candidate artifacts on native CI workers; live account and official-app profile compatibility require separate platform acceptance and are not established by the offline smoke tests.

  Apply the same private directory/file protections to WXGF decoder and media encoder scratch data, including owner-only Windows ACLs.

  Create scratch files and directories with an explicit current-user owner and private permissions from the start, including when Windows runs with an elevated administrator token.

- [#243](https://github.com/thisnick/agent-wechat/pull/243) [`d123c6e`](https://github.com/thisnick/agent-wechat/commit/d123c6e12829ed64ad74ceca971b38952d8ba012) Thanks [@thisnick](https://github.com/thisnick)! - Restore received link/music/video share titles, descriptions and URLs with optional verified thumbnail previews. Add a durable `share` send type, CLI `--share` payload and current-conversation `wechat_send_share` tool. Share submission and thumbnail interoperability still require verification with live official installs.

### Patch Changes

- [#244](https://github.com/thisnick/agent-wechat/pull/244) [`c49f335`](https://github.com/thisnick/agent-wechat/commit/c49f335362a145b18fb10e876b5c240868af4c7f) Thanks [@thisnick](https://github.com/thisnick)! - Add experimental handling for the server-directed LAN challenge during desktop phone/QR login. Advertise local IPv4 addresses through the native login service and answer the phone's temporary TCP token exchange, with cancellation, expiry and one upload per attempt. Live challenge acceptance remains unverified.

## 1.0.0-beta.8

### Patch Changes

- [#236](https://github.com/thisnick/agent-wechat/pull/236) [`16824e7`](https://github.com/thisnick/agent-wechat/commit/16824e7bad780b18519c7f017a9ae05511ee3857) Thanks [@thisnick](https://github.com/thisnick)! - Accept complete images with trailing source data while preserving downloaded bytes and integrity hashes. Use format-specific JPEG, PNG, GIF and WebP boundaries, decode static WebP images correctly, retain animated frames, and report fixed image-validation reasons instead of a generic media-processing failure.

  Read supported incoming WXGF containers through a bounded FFmpeg decoder, retaining original bytes in the server and official DAT cache. Provide separately encrypted, source-bound JPEG still previews for OpenClaw vision and quote retrieval. Source animation timing/transparency and sticker sending remain outside this change.

  Download incoming files advertising attachment encryption version 0 through the verified native CDN path, preserving strict advertised size/checksum validation. Report unsupported or malformed attachment metadata as specific media errors instead of `unsupported_profile`; PDFs remain byte-preserving file-path references in OpenClaw.

## 1.0.0-beta.7

### Patch Changes

- [#234](https://github.com/thisnick/agent-wechat/pull/234) [`a59b59d`](https://github.com/thisnick/agent-wechat/commit/a59b59d0a0dd465d5991daa72f47a5f9ed9431fc) Thanks [@thisnick](https://github.com/thisnick)! - Support text and image quotes with parent-bound same-chat original lookup, bounded embedded-content fallback when the original is absent, and verified quoted-image delivery to OpenClaw. Preserve comments and explicit pending/expired status, keep image source identity, enforce quoted-author admission for default tools, and restore bounded forwarded chat bundle rendering from the stable release.

## 1.0.0-beta.6

### Minor Changes

- [#232](https://github.com/thisnick/agent-wechat/pull/232) [`b281c4c`](https://github.com/thisnick/agent-wechat/commit/b281c4cbc9e0d874bfb852bddf9668b8159249b6) Thanks [@thisnick](https://github.com/thisnick)! - Add optional account-wide archive tools for thread discovery, cross-thread search, selected-thread history, exact message lookup and attachment retrieval. OpenClaw tool policies control access without a second plugin permission list; default tools remain restricted to the current thread. Archive tools preserve verified media paths, image content and bounded download status handling.

  Add the account-scoped local message search endpoint with retained, query-bound pagination across threads, preserving peer identities, edits and deletion tombstones during continuation.

## 1.0.0-beta.5

## 1.0.0-beta.4

### Patch Changes

- [#223](https://github.com/thisnick/agent-wechat/pull/223) [`700f2c1`](https://github.com/thisnick/agent-wechat/commit/700f2c132eecd0fe16a80b5fee10efd1d2c3fdb9) Thanks [@thisnick](https://github.com/thisnick)! - Make whole-thread marking the only public read operation. Remove message-selection flags and request fields, keep expected-version checks, and mark a thread after confirmed OpenClaw model handoff unless reads are disabled. Add durable native cross-device read notifications that retain uncertain outcomes without automatic resubmission. Apply recognized incoming unread-clear controls while retaining unsupported session-exit behavior.

- [#228](https://github.com/thisnick/agent-wechat/pull/228) [`b4c9e8a`](https://github.com/thisnick/agent-wechat/commit/b4c9e8a1886abdf773d9cefff45474646fcef9d7) Thanks [@thisnick](https://github.com/thisnick)! - Receive incoming work over an authenticated persistent WeChat connection and sync immediately on native push notifications. Preserve server-directed heartbeats and transport keepalives, reconnect with bounded backoff, and fall back to heartbeat polling when the persistent connection is unavailable. Expose the active incoming transport in account status and retain durable sync, account isolation and logout fences.

  Bound stalled HTTP event streams so OpenClaw can reconnect and replay its durable cursor after a network interruption, including connections that remain open without receiving keepalives.

## 1.0.0-beta.3

### Patch Changes

- [#222](https://github.com/thisnick/agent-wechat/pull/222) [`dad905d`](https://github.com/thisnick/agent-wechat/commit/dad905dad01bc6b1c7237604244592be54e2c6a2) Thanks [@thisnick](https://github.com/thisnick)! - Validate supported official table columns by name instead of physical order. Previously, an unread table with `create_time` before `local_id` could let a new message reach history but fail the thread update, preventing OpenClaw from receiving its committed event. Preserve strict column attributes, keys and indexes, and recover retained messages without another network send or duplicate event.

## 1.0.0-beta.2

### Patch Changes

- [#220](https://github.com/thisnick/agent-wechat/pull/220) [`afbeddc`](https://github.com/thisnick/agent-wechat/commit/afbeddcfe83f5812f28581c66a08821bbc5f28a1) Thanks [@thisnick](https://github.com/thisnick)! - Resolve continued native message pages from their retained message IDs instead of decoding the entire thread again for every page. Preserve stable membership, current edits, deletion tombstones and account/query checks. Allow a bounded thirty-minute history view so large downloads can finish without the former five-minute cursor expiry.

## 1.0.0-beta.1

### Patch Changes

- [#217](https://github.com/thisnick/agent-wechat/pull/217) [`cc5a217`](https://github.com/thisnick/agent-wechat/commit/cc5a2175ad7fd5ae972f2126aaa1e2498575faf9) Thanks [@thisnick](https://github.com/thisnick)! - Keep generated release notes outside the build checkout so native release manifests correctly identify clean source. Reject dirty architecture fragments before publishing release assets, rather than waiting for the npm and image publication gates.

## 1.0.0-beta.0

### Major Changes

- [#215](https://github.com/thisnick/agent-wechat/pull/215) [`1e33596`](https://github.com/thisnick/agent-wechat/commit/1e335969911474870764926cf30f8c105c91107c) Thanks [@thisnick](https://github.com/thisnick)! - Replace the official-client container backend with the standalone native WeChat daemon and Rust `wx` CLI. This is a breaking release: remove `wx-legacy`, the UI server/image and Wechaty integrations; use native v1 HTTP/SSE and managed or external OpenClaw hosting. Existing container API configurations must be migrated explicitly.

  Take over a stopped, supported official Linux profile in place with `auth login --official[=/path]`, preserving account/device/database identity and saved-login material. Continue supported encrypted database, local read-state and media writes with durable sync, idempotent text/media jobs, independently encoded voice and explicit uncertainty handling. Add offline inspection, metadata catalogs and generated API contracts. Fresh-profile creation and copy import/export remain experimental extras.

  Distribute verified Linux x64 and ARM64 GNU executables (glibc 2.36+), an npm launcher and a native-only multi-architecture container. Add CI package/runtime tests, exact-source publication gates, codec notices and optional service/Compose examples. Deployment and publication remain separate operator actions. The shared TypeScript SDK remains private and is bundled into the OpenClaw package.

  Use OpenClaw environment/SecretRef credentials instead of `native.tokenFile`; owned daemon startup passes the token through a private stdin pipe without writing it or inheriting Gateway secrets. Clarify daemon-host profile paths and the unverified status of macOS/Windows profile compatibility in the published migration guide.

  Include the versioned Changesets package changelog entries in GitHub release notes, preserving Markdown and operator notes during release retries. Fail release preparation when exact-version changelogs are missing or entirely empty.

  Prepare the native rewrite for `1.0.0-beta.0` through Changesets prerelease mode and a CI-generated version PR. Keep beta npm/GitHub channels separate from stable, retain exact-version image/artifact identities and reject mismatched prerelease publication.

## 0.16.0

## 0.15.6

## 0.15.5

### Patch Changes

- [#206](https://github.com/thisnick/agent-wechat/pull/206) [`666deea`](https://github.com/thisnick/agent-wechat/commit/666deea513e22551b0fbf04b8a360c430892db9d) Thanks [@thisnick](https://github.com/thisnick)! - Allow releases to proceed after successful npm publication without waiting for registry propagation, and resume binary and Docker publication when npm packages already exist but the GitHub release is missing.

## 0.15.4

### Patch Changes

- [#204](https://github.com/thisnick/agent-wechat/pull/204) [`40d6dde`](https://github.com/thisnick/agent-wechat/commit/40d6dde0c8ac90e6e5fca4b6db8a2f73020215af) Thanks [@thisnick](https://github.com/thisnick)! - Fix GitHub OIDC release publishing by ensuring pnpm uses the pinned, OIDC-capable npm instead of Node's bundled npm. Add a publishing-subprocess dry-run check so an incorrect npm version fails before publication.

## 0.15.3

### Patch Changes

- [#202](https://github.com/thisnick/agent-wechat/pull/202) [`e321b5b`](https://github.com/thisnick/agent-wechat/commit/e321b5b9b3557e41e5b6b84a5a41f8dead0ee68b) Thanks [@thisnick](https://github.com/thisnick)! - Retrieve supported WeChat type-47 stickers through the existing media endpoint, preserving GIF animation. Download and validate original CDN bytes into a bounded, account-scoped server cache without opening chats or writing to WeChat's cache. Existing CLI media commands can save the returned sticker files; automatic OpenClaw sticker ingestion is unchanged.

## 0.15.2

### Patch Changes

- [#199](https://github.com/thisnick/agent-wechat/pull/199) [`b5ee9ac`](https://github.com/thisnick/agent-wechat/commit/b5ee9ac123d6fb2a3de6e3e54a2a7a5b233ba81d) Thanks [@thisnick](https://github.com/thisnick)! - Report explicitly expired, uncached media without retrying native downloads. Preserve cached attachments and show expiry in matching CLI and OpenClaw attachment feedback.

## 0.15.1

### Patch Changes

- [#195](https://github.com/thisnick/agent-wechat/pull/195) [`a71cf8b`](https://github.com/thisnick/agent-wechat/commit/a71cf8b66f99978b6c53bb43a7398f42692a9284) Thanks [@thisnick](https://github.com/thisnick)! - Accept valid phone images with recoverable metadata warnings and use best-available image retrieval by default in the HTTP API, CLI, and OpenClaw. The reported quality distinguishes original, standard, and thumbnail copies; callers can request strict full resolution with `quality=full` or `wx messages media --full`.

## 0.15.0

### Minor Changes

- [#193](https://github.com/thisnick/agent-wechat/pull/193) [`b288698`](https://github.com/thisnick/agent-wechat/commit/b2886984f0576e84d014a094620416165b91d852) Thanks [@thisnick](https://github.com/thisnick)! - Add queued voice-note sending with 50-second audio splitting, job status and cancellation, CLI support, and OpenClaw voice reply delivery.

## 0.14.0

## 0.13.0

### Minor Changes

- [#187](https://github.com/thisnick/agent-wechat/pull/187) [`93cdb04`](https://github.com/thisnick/agent-wechat/commit/93cdb0482629b90f48ade6aa7dc111586f8117c8) Thanks [@thisnick](https://github.com/thisnick)! - Return the requested image quality without silently substituting a thumbnail. The CLI requests full resolution by default; use --thumbnail for the cached preview. HTTP clients that omit quality retain the legacy thumbnail-first behavior.

  Validate cached file attachments against their message's size and content hash before returning them, and reject titles containing filesystem paths.

## 0.12.2

## 0.12.1

## 0.12.0

## 0.11.15

## 0.11.14

## 0.11.13

## 0.11.12

## 0.11.11

## 0.11.10

## 0.11.9

## 0.11.8

## 0.11.7

## 0.11.6

## 0.11.5

### Patch Changes

- [#118](https://github.com/thisnick/agent-wechat/pull/118) [`fe27f34`](https://github.com/thisnick/agent-wechat/commit/fe27f344a8dc7746ebcf2ea5bf2bd5e886e2dd4e) Thanks [@thisnick](https://github.com/thisnick)! - Replace x86_64 NativeFunction lookup with pure memory hashmap walk in chat-select to prevent crashes

## 0.11.4

### Patch Changes

- [#116](https://github.com/thisnick/agent-wechat/pull/116) [`42c80f6`](https://github.com/thisnick/agent-wechat/commit/42c80f6d050d0210402f0a9fa00bf107cadd6db1) Thanks [@thisnick](https://github.com/thisnick)! - Move WeChat restart logic from entrypoint bash loop into agent-server health monitor

## 0.11.3

### Patch Changes

- [#113](https://github.com/thisnick/agent-wechat/pull/113) [`55544aa`](https://github.com/thisnick/agent-wechat/commit/55544aa6320b9bed170fd6a614bde7f32ffe3c99) Thanks [@thisnick](https://github.com/thisnick)! - Fix verify_key to use immutable=1 to avoid acquiring locks on WeChat databases

- [`8f7c6c2`](https://github.com/thisnick/agent-wechat/commit/8f7c6c2abbc14895b584a04ea7f4edc9cf7a39eb) Thanks [@thisnick](https://github.com/thisnick)! - Log WeChat crash/recovery in health monitor instead of silently ignoring process disappearance

- [#111](https://github.com/thisnick/agent-wechat/pull/111) [`587994b`](https://github.com/thisnick/agent-wechat/commit/587994b98dc7bb7c272e133ad621989ca9513602) Thanks [@thisnick](https://github.com/thisnick)! - Add lazy key extraction to chat and contact query handlers so keys are extracted on demand when missing

## 0.11.2

### Patch Changes

- [#108](https://github.com/thisnick/agent-wechat/pull/108) [`97bc89d`](https://github.com/thisnick/agent-wechat/commit/97bc89db4ac279926be285651ad8452f0e95b1e8) Thanks [@thisnick](https://github.com/thisnick)! - Secure noVNC with full-token auth on the WebSocket proxy (no 8-char VNC limit). Opening /vnc/ shows a login prompt for your token. Direct access via ?token=xxx&autoconnect=true also works. VNC and websockify listen on localhost only.

## 0.11.1

### Patch Changes

- [#106](https://github.com/thisnick/agent-wechat/pull/106) [`66ee117`](https://github.com/thisnick/agent-wechat/commit/66ee117ad9f52c9adefd2cac21ed007828737c79) Thanks [@thisnick](https://github.com/thisnick)! - Fix SQLite migration error: use CREATE UNIQUE INDEX instead of UNIQUE column constraint in ALTER TABLE for novnc_port, since SQLite does not support adding UNIQUE columns via ALTER TABLE.

## 0.11.0

### Minor Changes

- [#101](https://github.com/thisnick/agent-wechat/pull/101) [`470a907`](https://github.com/thisnick/agent-wechat/commit/470a9076a32ea1a83a8901ff636be9531754415f) Thanks [@thisnick](https://github.com/thisnick)! - Encrypt agent.db at rest using SQLCipher with the auth token as the encryption key. Existing unencrypted databases are automatically migrated on startup. If decryption fails (e.g. token changed), the database is discarded and recreated fresh.

- [#104](https://github.com/thisnick/agent-wechat/pull/104) [`50aacf0`](https://github.com/thisnick/agent-wechat/commit/50aacf0c2d09983e75a8847fb394252d4a8548bc) Thanks [@thisnick](https://github.com/thisnick)! - Replace raw VNC port (5900) with noVNC browser-based viewer on port 6080. x11vnc now listens on 127.0.0.1 only (internal to the container), and websockify serves the noVNC web client. Access the desktop at `http://localhost:6080/vnc.html?autoconnect=true`. No VNC client installation needed.

## 0.10.2

## 0.10.1

### Patch Changes

- [#94](https://github.com/thisnick/agent-wechat/pull/94) [`83f3991`](https://github.com/thisnick/agent-wechat/commit/83f399199b4c01a4575b12cfc7900737b2694f0a) Thanks [@thisnick](https://github.com/thisnick)! - feat: add video media support (type 43)

## 0.10.0

### Minor Changes

- [#90](https://github.com/thisnick/agent-wechat/pull/90) [`20d16a1`](https://github.com/thisnick/agent-wechat/commit/20d16a18b0ec24e6d517224c9b644bab4a9bfa6e) Thanks [@thisnick](https://github.com/thisnick)! - Add WeChat health monitor to detect and kill unresponsive processes

## 0.9.5

### Patch Changes

- [#87](https://github.com/thisnick/agent-wechat/pull/87) [`191a7d4`](https://github.com/thisnick/agent-wechat/commit/191a7d43068530e9562f269f61193e6ad04ba2f9) Thanks [@thisnick](https://github.com/thisnick)! - Add mutex to ensure only one plan execution runs at a time

## 0.9.4

## 0.9.3

## 0.9.2

## 0.9.1

## 0.9.0

## 0.8.5

## 0.8.4

### Patch Changes

- [#70](https://github.com/thisnick/agent-wechat/pull/70) [`6c27002`](https://github.com/thisnick/agent-wechat/commit/6c27002c3356cd34e84da77b0a44aaf6556146ed) Thanks [@thisnick](https://github.com/thisnick)! - Harden Wechaty puppet login websocket handling and clarify CLI status behavior.

  - Treat websocket `error`/`close` callbacks as non-fatal once a terminal login event has been seen.
  - Normalize empty websocket error messages to a stable fallback.
  - Close the login subscription handle immediately after `login_success` to reduce late transport noise.
  - Make `wx status` report explicit container up/down state, and only show server/login details when the container is running.

## 0.8.3

## 0.8.2

## 0.8.1

## 0.8.0

### Minor Changes

- [#59](https://github.com/thisnick/agent-wechat/pull/59) [`eb95ac6`](https://github.com/thisnick/agent-wechat/commit/eb95ac6f6ac0bc072450a12f636ee19544201ae2) Thanks [@thisnick](https://github.com/thisnick)! - Add Wechaty puppet package and contacts API

  - New `@agent-wechat/wechaty-puppet` package: bridges Wechaty bots to WeChat via the agent-wechat server
  - New `GET /api/contacts` endpoint: queries contact.db for full address book
  - New CLI commands: `contacts list` and `contacts find`

## 0.7.10

## 0.7.9

## 0.7.8

## 0.7.7

## 0.7.6

## 0.7.5

## 0.7.4

### Patch Changes

- [`dc1e1c8`](https://github.com/thisnick/agent-wechat/commit/dc1e1c8342030c88b665a7b526eac96b75634b42) Thanks [@thisnick](https://github.com/thisnick)! - Fix `wx update`: use native fetch instead of gh CLI, chmod +x after docker cp, reliable arch detection via container uname

## 0.7.3

### Patch Changes

- [`6617da2`](https://github.com/thisnick/agent-wechat/commit/6617da2970b314e8f829587840b7b0764770bd54) Thanks [@thisnick](https://github.com/thisnick)! - Fix container architecture detection in `wx update` command

## 0.7.2

### Patch Changes

- [#39](https://github.com/thisnick/agent-wechat/pull/39) [`65289a7`](https://github.com/thisnick/agent-wechat/commit/65289a7ecd8f0107166fbe28dcd71352d7863d9f) Thanks [@thisnick](https://github.com/thisnick)! - Fix binary publish job in release workflow

  - Remove read-only flag from Docker source mount that prevented container startup (exit code 125)
  - Create GitHub Release before uploading binary assets (release not found error)

## 0.7.1

### Patch Changes

- [#37](https://github.com/thisnick/agent-wechat/pull/37) [`d043f9c`](https://github.com/thisnick/agent-wechat/commit/d043f9c7f1fd0ed8f9aa1081643540c0d9487f22) Thanks [@thisnick](https://github.com/thisnick)! - Fix binary publish job in release workflow

  - Remove read-only flag from Docker source mount that prevented container startup (exit code 125)

## 0.7.0

### Minor Changes

- [#35](https://github.com/thisnick/agent-wechat/pull/35) [`fa0d64a`](https://github.com/thisnick/agent-wechat/commit/fa0d64aa74af8b0e973984977d09dee27a0c96a7) Thanks [@thisnick](https://github.com/thisnick)! - Add binary artifact publishing and CLI update command

  - Release workflow now publishes standalone `agent-server` binaries (amd64/arm64) as GitHub Release assets alongside Docker images
  - New `wx update` command downloads the binary matching the CLI version and hot-swaps it into the running container via `docker cp` + process restart

## 0.6.0

### Minor Changes

- [#33](https://github.com/thisnick/agent-wechat/pull/33) [`0cdae88`](https://github.com/thisnick/agent-wechat/commit/0cdae8861159464ed4a64005ebda70616e3ba2a7) Thanks [@thisnick](https://github.com/thisnick)! - Add container-level transparent proxy via redsocks. Use `wx up --proxy user:pass@host:port` or set the `PROXY` env var to route all container traffic through an upstream HTTP CONNECT or SOCKS5 proxy. Removes app-level proxy UI automation from the login flow.

## 0.5.0

## 0.4.1

## 0.4.0

## 0.3.1

## 0.3.0

### Minor Changes

- [`3dba4d7`](https://github.com/thisnick/agent-wechat/commit/3dba4d7c3381fc73bd5e0732bdaf6f89341b480b) Thanks [@thisnick](https://github.com/thisnick)! - Add WeChat crash recovery and auth status enum

  - Auto-restart WeChat in entrypoint with crash-loop backoff (3s delay, 30s backoff after 5 rapid restarts)
  - Replace `isLoggedIn: boolean` with `status: "logged_in" | "logged_out" | "app_not_running" | "unknown"` in auth endpoint
  - Detect WeChat process not running via `find_wechat_pid()` check before a11y observation
  - Notify agent on auth state transitions (session lost, server unreachable, first-poll not authenticated)
  - Add `app_not_running` diagnostic in openclaw extension status checks

## 0.2.4

### Patch Changes

- [`09aa334`](https://github.com/thisnick/agent-wechat/commit/09aa334d9fef0a67ab092f5f68e10540bd8af9bf) Thanks [@thisnick](https://github.com/thisnick)! - Fix image media retrieval for newly received images by using message_resource.db as the primary file lookup instead of hardlink.db, which has an indexing delay.

## 0.2.3

### Patch Changes

- [`91d6750`](https://github.com/thisnick/agent-wechat/commit/91d67504ffc3965c046ea28e13e2d9d3d5fedaf3) Thanks [@thisnick](https://github.com/thisnick)! - - Use versioned Docker image tags matching CLI version, with fallback to latest
  - Inject version from package.json at build time
  - Fix release workflow Docker tag parsing for scoped packages
  - Increase media poll retries from 5 to 15
  - Add setup docs to both package READMEs

## 0.2.2

### Patch Changes

- [`32e6d04`](https://github.com/thisnick/agent-wechat/commit/32e6d04eb4aca78f6143feb3b0b4c86d08a39f44) Thanks [@thisnick](https://github.com/thisnick)! - Use versioned Docker image tags matching CLI version, fix release workflow version parsing

## 0.2.1

### Patch Changes

- [`ff4e228`](https://github.com/thisnick/agent-wechat/commit/ff4e2288b0f89d3f4ea8e78778a6f31f8d86352d) Thanks [@thisnick](https://github.com/thisnick)! - Auto-pull Docker image in `wx up` when not found locally, add README docs for both packages

## 0.2.0

### Minor Changes

- [`9f1911d`](https://github.com/thisnick/agent-wechat/commit/9f1911dfc80194330dc9e6c352b2c181515ce300) Thanks [@thisnick](https://github.com/thisnick)! - Initial public release

  - CLI (`wx`) for managing agent-wechat containers
  - OpenClaw WeChat channel extension with login, directory, and heartbeat adapters
  - Multi-arch Docker image (amd64/arm64)
