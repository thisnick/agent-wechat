# @agent-wechat/desktop

## 4.19.0

### Patch Changes

- [#1580](https://github.com/thisnick/agent-wechat/pull/1580) [`6e7fd24`](https://github.com/thisnick/agent-wechat/commit/6e7fd24322fea91ab03299c21a905964f509e1f1) Thanks [@thisnick](https://github.com/thisnick)! - Accept all XML 1.0 characters (including `U+007F` through `U+009F`) in incoming recall notices, friend request greetings, template notices, plain system notices, and transfer notices so sender or group display names containing those characters no longer block sync batches or drop notices (thanks @kurobaryo for the diagnosis in #1572). Already blocked recall batches are picked up automatically on daemon restart or projection recovery.

- [#1570](https://github.com/thisnick/agent-wechat/pull/1570) [`e5f75a1`](https://github.com/thisnick/agent-wechat/commit/e5f75a1cf3a90e5c72452d8898fc6c2fae86640f) Thanks [@thisnick](https://github.com/thisnick)! - Interrupted large-file uploads now continue automatically after a daemon restart or crash using the same reservation, so recipients see one completed file instead of an unfinished notice. Automatic continuation stops after 3 hours, after 3 attempts, or if the prepared file is missing or changed (`needs_review`), while refused reservations stay `failed` without reserving again. Cancelling or signing out marks a queued upload `cancelled` and a running one `needs_review`, and manual retries are unaffected by the 3-hour window.

- [#1577](https://github.com/thisnick/agent-wechat/pull/1577) [`78223ba`](https://github.com/thisnick/agent-wechat/commit/78223ba5f12c8c2a60637b371f70f9dc16062249) Thanks [@thisnick](https://github.com/thisnick)! - Make `http://`, `https://`, and `www.` web addresses clickable inline inside plain-text chat messages, replies, pending sends, forwarded chat-history viewer items, Group Notes, translations, and voice transcripts while keeping visible text exact and leaving previews and notifications plain.

  Chat bubbles, previews and notifications also draw an emoji code that directly follows an address, such as `https://example.com/docs[OK]`.

- [#1584](https://github.com/thisnick/agent-wechat/pull/1584) [`83ed522`](https://github.com/thisnick/agent-wechat/commit/83ed522d7987530a9780d50ea261ddb9cfcc1afd) Thanks [@thisnick](https://github.com/thisnick)! - The daemon now raises its own limit on open files when it starts. On macOS, the desktop app's hub started with a limit of 256, which one signed-in account could use up while the app loaded chats and contacts. The hub then failed requests with `profile_unavailable` or `operation_failed` and stopped answering, including `GET /health`, until the app was restarted.

- [#1581](https://github.com/thisnick/agent-wechat/pull/1581) [`079dc80`](https://github.com/thisnick/agent-wechat/commit/079dc80a12fd8c3d0888ecb91f15480b1491008c) Thanks [@thisnick](https://github.com/thisnick)! - Keep the "Marked unread here, but could not notify other devices." warning when an update for the same chat arrives while it is being marked unread, and keep Retry available when retrying fails. Both could disappear while other devices still showed the chat as read.

- [#1571](https://github.com/thisnick/agent-wechat/pull/1571) [`54d75c4`](https://github.com/thisnick/agent-wechat/commit/54d75c40eaaefcf81607e01447194c2933740bdd) Thanks [@zzojin](https://github.com/zzojin)! - Reloading the app, reconnecting or returning to the window no longer marks the last open chat as read while it isn't on screen, such as when Favorites, Moments or Official Accounts is showing, or when another window has focus. It is marked read once the chat is on screen again.

- [#1586](https://github.com/thisnick/agent-wechat/pull/1586) [`5451146`](https://github.com/thisnick/agent-wechat/commit/54511463db30e93b4afc5294e02e0256c6d64216) Thanks [@thisnick](https://github.com/thisnick)! - Accounts with tens of thousands of saved people respond quickly again. Listing or searching contacts, opening one contact, and loading chats, groups and group messages no longer reread the whole contact list for every request, and contact lists now work beyond 100,000 people (up to 500,000).

  For Rust callers, `wechat-profile` adds `ProfileReader::contact_catalog_entries`, which reads the names that order and search a contact list, and `ProfileReader::contacts_by_usernames`, which reads up to 200 contacts by username.

- [#1575](https://github.com/thisnick/agent-wechat/pull/1575) [`59b8943`](https://github.com/thisnick/agent-wechat/commit/59b8943c28ee3213143dd8fb4d1a30c8992ae500) Thanks [@thisnick](https://github.com/thisnick)! - Show a single neutral update notice instead of repeated error cards and dead-end retry buttons when a feature's collection route is missing on an older agent-wechat hub (plain HTTP 404). Official Accounts, personal Status on the Me screen, Message Reminders, and OmniSearch now explain which hub version is needed and recover cleanly when refreshed after an upgrade, while keeping existing error banners and Retry for network failures, 5xx errors, coded 404s, and missing individual items.

- [#1576](https://github.com/thisnick/agent-wechat/pull/1576) [`e1e16e0`](https://github.com/thisnick/agent-wechat/commit/e1e16e09abf84a56f714854911c94470c3cbfa83) Thanks [@thisnick](https://github.com/thisnick)! - Use the shared OmniSearch trigger across Messages, Contacts, Favorites, and Official Accounts so every sidebar search bar has the same appearance and behavior and opens OmniSearch with that tab's filter active (`All`, `Friends`, `Favorites`, and `Official accounts`). Remove the separate sidebar-only text inputs from Favorites and Official Accounts while keeping their filter chips and tags, and show the real note title or location name for untitled Favorites matches in OmniSearch.

- Updated dependencies [[`78223ba`](https://github.com/thisnick/agent-wechat/commit/78223ba5f12c8c2a60637b371f70f9dc16062249), [`079dc80`](https://github.com/thisnick/agent-wechat/commit/079dc80a12fd8c3d0888ecb91f15480b1491008c), [`59b8943`](https://github.com/thisnick/agent-wechat/commit/59b8943c28ee3213143dd8fb4d1a30c8992ae500), [`e1e16e0`](https://github.com/thisnick/agent-wechat/commit/e1e16e09abf84a56f714854911c94470c3cbfa83)]:
  - @agent-wechat/client-ui@0.22.1

## 4.18.0

### Minor Changes

- [#1558](https://github.com/thisnick/agent-wechat/pull/1558) [`714a209`](https://github.com/thisnick/agent-wechat/commit/714a209080b98a31c356ae414fdbfe1e90d975b5) Thanks [@thisnick](https://github.com/thisnick)! - Show WeChat ClawBot chats (`*@weclaw`) and send them text, images, videos (normal quality), files up to 25 MB and voice notes (contributed by @zzojin). Texts, images, videos and files can be forwarded to them one by one, and the chats can be read, marked unread, pinned and muted. Desktop notifications cover them too and show the text of the message. Other kinds of message (including quotes, combined forwards, media sets, files over 25 MB and original-quality video) are refused with `clawbot_send_unsupported`, and OpenClaw agents never answer a ClawBot. In every chat, sending a text over 64 KiB now says that it is too long.

  `wechat-protocol` adds the `clawbot` module, the ClawBot methods of `NativeClient` and `AsyncAccountRequest`, `Service::ClawBot`, `push::CLAWBOT_NOTICE`, `push::CLAWBOT_CONTACT_NOTICE`, and the `MediaQuality::Voice` variant, and marks `MediaQuality` as `#[non_exhaustive]`. Code that matches `MediaQuality` exhaustively needs an arm for `MediaQuality::Voice` and a wildcard arm.

### Patch Changes

- [#1556](https://github.com/thisnick/agent-wechat/pull/1556) [`42485b4`](https://github.com/thisnick/agent-wechat/commit/42485b4a024da39f6db232c6ab34703d57231910) Thanks [@zzojin](https://github.com/zzojin)! - Desktop notifications for transfers, Red Packets, split bills, Mini Programs, notes, Channels accounts and live streams, location sharing, group announcements, Group Notes, files being uploaded, forwarded chats, shared stickers, Channels videos, music and video links now say what arrived, such as "[Transfer] ￥ 1.00 · Pending confirmation", instead of "Attachment".

- [#1564](https://github.com/thisnick/agent-wechat/pull/1564) [`78ecaa6`](https://github.com/thisnick/agent-wechat/commit/78ecaa6d00480806838d3cf30955498b987b8b8b) Thanks [@thisnick](https://github.com/thisnick)! - Keep marking chats read or unread fast on accounts with large contact lists while the contact catalog is reloading: refresh only the affected chat after marking unread, avoid dropping single-thread readback updates on mid-flight contact events, decouple thread-list refreshes from multi-page contact catalog reloads, let callers awaiting a refresh settle after their own pass, and coalesce repeated contact reloads without aborting or starving active passes.

- [#1554](https://github.com/thisnick/agent-wechat/pull/1554) [`f1bdaa7`](https://github.com/thisnick/agent-wechat/commit/f1bdaa789edee87a081f2e7b6168aa5fa2624971) Thanks [@zzojin](https://github.com/zzojin)! - Articles published by Official Accounts no longer raise desktop notifications; they still appear in the chat list with their unread count. Notices from Official Accounts, such as payment receipts, still alert and now show the notice's title and details instead of "Shared link".

- Updated dependencies [[`714a209`](https://github.com/thisnick/agent-wechat/commit/714a209080b98a31c356ae414fdbfe1e90d975b5), [`78ecaa6`](https://github.com/thisnick/agent-wechat/commit/78ecaa6d00480806838d3cf30955498b987b8b8b)]:
  - @agent-wechat/client-ui@0.22.0

## 4.17.0

### Minor Changes

- [#1510](https://github.com/thisnick/agent-wechat/pull/1510) [`929f5a8`](https://github.com/thisnick/agent-wechat/commit/929f5a8f0c71e25747c559afbc0c9cc5ba890720) Thanks [@thisnick](https://github.com/thisnick)! - Add contact card Private notes (description autosave and remark image upload, viewer, replace, and remove for ordinary contacts) and Mark as unread / Mark as read actions in the chat list row menu.

- [#1520](https://github.com/thisnick/agent-wechat/pull/1520) [`536388c`](https://github.com/thisnick/agent-wechat/commit/536388c998bf84eb47e8c182f439a2e8a32047dc) Thanks [@thisnick](https://github.com/thisnick)! - Parse WeChat due message reminder cards as `template_notification` summaries instead of URL-less article cards, and expose their reminded target chat and message through an optional additive `reminder` field on messages delivered on the built-in reminders and service-notifications chats (resolving local `messageId` when a single matching message is saved).

- [#1525](https://github.com/thisnick/agent-wechat/pull/1525) [`1c596f7`](https://github.com/thisnick/agent-wechat/commit/1c596f71268041f152e480804ce95626dc456aee) Thanks [@thisnick](https://github.com/thisnick)! - Read group template notices and group-named system controls, and report WeChat's refusal code on refused text and media sends (thanks @lazyalex616).

  - Group template notices such as a renamed group, an invitation or a QR code join appear in the chat as system messages, matching the official Linux client's supported template types and desktop plain-text fallback, and reading official-written rows that keep their group prefix. System notices (type 10000, both plain and template) never increment unread counts.
  - Group system controls whose envelope names the group itself are handled instead of skipped as unreadable, and stored group pin notices with that prefix are read cleanly.
  - Refused text sends expose WeChat's result code in `serviceCode` alongside `errorCode`, and refused media sends also expose it at `result.serviceCode`.
  - `wechat-profile` allows an empty sender on projected system notices, matching the official client.

- [#1511](https://github.com/thisnick/agent-wechat/pull/1511) [`c1676fb`](https://github.com/thisnick/agent-wechat/commit/c1676fb5a3ce03c35c8570f3d10b0a5d6ed2e555) Thanks [@thisnick](https://github.com/thisnick)! - Add desktop UI support for group pinned messages (dismissible top strip, Conversation details Pinned messages list, Pin/Unpin in the message menu with confirmation and 5-pin replace-earliest prompt) and group administration (Owner/Admin member badges, Join approval toggle/status, and the owner-only Administrators dialog). Also promote the message overflow menu to the browser top layer with viewport-aware upward flipping so it is never covered by the composer on the last message or in a short window.

- [#1545](https://github.com/thisnick/agent-wechat/pull/1545) [`7a14b2c`](https://github.com/thisnick/agent-wechat/commit/7a14b2c3ef78cf048df5a09f98f415d08983b50d) Thanks [@thisnick](https://github.com/thisnick)! - Save and expose WeChat message safety checks (`secmsg`) on messages (thanks @lazyalex616).

  - Save WeChat's `<sysmsg type="secmsg">` safety check results on the target message in `packed_info_data` field 8 using the official Linux client's signed `int32`/string proto2 layout, mirror them into `message_resource.db` `MessageResourceInfo.packed_info` field 1 (matching the official client's file/media manager reads), and drop the saved check when a message is recalled.
  - Hold checks that arrive before their message in a bounded in-memory queue (matching the official Linux and Android clients, with no extra sidecar retention or per-message store reads) and apply them when the message row is saved.
  - Expose the saved check on `NativeMessage.security` (`MessageSecurityCheck`), announce visible updates with `message.updated` (`change: "security_checked"`), export `NATIVE_MESSAGE_CHANGE.SECURITY_CHECKED` from `@agent-wechat/shared`, and show active safety check badges and details in `wx messages list` and `wx messages get`.
  - Export `MessageSecurity`, `Message::saved_security`, and `apply_message_security` from `wechat-profile`.

- [#1516](https://github.com/thisnick/agent-wechat/pull/1516) [`3ae5f83`](https://github.com/thisnick/agent-wechat/commit/3ae5f834f043be82cfa783463374a8e453f9c482) Thanks [@thisnick](https://github.com/thisnick)! - Add desktop UI support for pinning your own Moments posts to the top of your album (overflow menu action, `Pinned` pill, pinned-first ordering in Feed view, dedicated Pinned section in Grid view, and read-only pinned display on friend albums) and starring Favorites (detail topbar `Star`/`Starred` toggle with honest unknown state, sidebar star indicator, and a **Starred** filter pill backed by a new `GET /v1/accounts/{account}/favorites?starred=true|false` query parameter, `wx favorites list --starred` CLI flag, and `favorites(..., { starred })` SDK option).

- [#1494](https://github.com/thisnick/agent-wechat/pull/1494) [`ecc939c`](https://github.com/thisnick/agent-wechat/commit/ecc939c49251b6e9df8755a31e74c4459165e328) Thanks [@thisnick](https://github.com/thisnick)! - Add Official Account management: exact-ID search (`wx official-accounts search`), following by search match or direct `gh_…` ID (`wx official-accounts follow`), unfollowing (`wx official-accounts unfollow`), starring (`wx official-accounts star` / `unstar`), and fixing `wx chats pin` / `mute` (and `/threads` pin/mute state) for followed Official Accounts, along with Follow, Star, and Unfollow controls in the desktop and web app.

- [#1493](https://github.com/thisnick/agent-wechat/pull/1493) [`0a5d73e`](https://github.com/thisnick/agent-wechat/commit/0a5d73ecdf79ad8da667f9c87a65f0c4b2e75fa1) Thanks [@thisnick](https://github.com/thisnick)! - Add Official Accounts reading support: list, inspect, refresh and read the combined article feed (`wx official-accounts list|get|refresh|feed`), select secondary articles from multi-article pushes (`wx messages article <ID> --item <N>` and `GET /messages/{id}/article?item=<N>`), parse full multi-article pushes and template notification cards, and browse Official Accounts and their articles in the app's new Official tab.

- [#1531](https://github.com/thisnick/agent-wechat/pull/1531) [`3b355b8`](https://github.com/thisnick/agent-wechat/commit/3b355b82a4b3586d65b0da4ecacefa106709bd06) Thanks [@thisnick](https://github.com/thisnick)! - Extend OmniSearch to search locally across Friends, Groups, Messages, Favorites, Moments, Followed Official Accounts, Saved Articles, and Other people with a single-row scrollable scope bar, IME composition safety, 3-item `All` section caps with `See all`, in-place Saved Article reading, and quiet partial-coverage notes for Moments and syncing Favorites. Remove the 600 ms automatic WeChat contact lookup and move WeChat server lookups into a separated **On WeChat** section with explicit, distinctly tagged **Person** and **Official account** choices, session caching, cooldowns, cancellation, and an Official Account preview/follow dialog.

- [#1490](https://github.com/thisnick/agent-wechat/pull/1490) [`c0f8c70`](https://github.com/thisnick/agent-wechat/commit/c0f8c7097f61dda255105064a946cf1d40686db3) Thanks [@thisnick](https://github.com/thisnick)! - Add support for viewing, setting, clearing, and listing active icons for your own 24-hour WeChat personal status across `wechat-protocol`, the daemon HTTP API (`/v1/accounts/{account}/profile/status` and `/icons`), `wx me status`, the TypeScript SDK, and the Me Hub UI with explicit visibility selection and audience preview (building on `#1457` by `@teest114514`).

- [#1526](https://github.com/thisnick/agent-wechat/pull/1526) [`c1dbe5f`](https://github.com/thisnick/agent-wechat/commit/c1dbe5fb6402ea15e38d3f18df1f82fbea8dc742) Thanks [@thisnick](https://github.com/thisnick)! - Replace the full-catalog in-memory snapshot load for message search (`GET /v1/accounts/{a}/messages?search=...` and `GET /v1/accounts/{a}/threads/{thread}/messages?search=...`) with a streaming newest-first `sort_seq` k-way scanner in `wechat-profile` (`ProfileReader::message_scanner`) and `wechat-core` bounded deterministically by rows (`MAX_MESSAGE_SEARCH_SCAN_ROWS`) and decoded bytes (`MAX_MESSAGE_SEARCH_SCAN_BYTES`), using sealed keyset cursors and an optional `scanComplete` flag on `NativePage`. Add full-width ASCII/space folding to search matching, add `--search`, `--kind`, and optional `<THREAD>` support to `wx messages list`, and update in-chat history search to continue through empty scan windows with a `Stop` action instead of showing a premature empty state.

- [#1513](https://github.com/thisnick/agent-wechat/pull/1513) [`7ab0921`](https://github.com/thisnick/agent-wechat/commit/7ab0921cf24d49efa883c82ae2ae9d7fb2e76e03) Thanks [@thisnick](https://github.com/thisnick)! - Add message reminders UI (Messages header clock button with upcoming-reminders popover, jump-to-message, refresh/remove, and `More → Remind me…` scheduling dialog), multi-select batch recall (Recall button in the message selection bar with confirmation and per-message status/check-status dialog), and desktop push notification formatting for service notification / due reminder cards in `notifymessage`.

### Patch Changes

- [#1543](https://github.com/thisnick/agent-wechat/pull/1543) [`c843490`](https://github.com/thisnick/agent-wechat/commit/c843490b9d895ee7ce9faf3dc1cc4b1ff9aa7528) Thanks [@thisnick](https://github.com/thisnick)! - Fixed video not arriving when an Android phone calls and you answer. Video trace lines now show the codec the peer actually sent.

- [#1496](https://github.com/thisnick/agent-wechat/pull/1496) [`45b4269`](https://github.com/thisnick/agent-wechat/commit/45b4269fab25bf62feb28ce8f7faaa501a3997e2) Thanks [@muzi-xiaoren](https://github.com/muzi-xiaoren)! - When several images and videos are sent together, an item whose connection drops before WeChat could have accepted the message (before upload or during post-upload readback) is now retried automatically in place up to two times with exponential backoff (2 s, then 8 s), preserving set order without consuming manual retry attempts. Once one item exhausts both automatic retries, later items skip automatic retries until an item succeeds again. Shutdown, disconnect, or network suspension during the wait pauses the batch so it resumes cleanly, and cancelling stops the wait. An item whose outcome is unknown still ends `needs_review` and is never retried automatically.

- [#1522](https://github.com/thisnick/agent-wechat/pull/1522) [`7a0fb59`](https://github.com/thisnick/agent-wechat/commit/7a0fb595b247c737e7cc4dd26f8663b2fc7f0c49) Thanks [@thisnick](https://github.com/thisnick)! - Mark Official Account menu clicks (`profileProjection: "not_applicable"`) at admission, clear `profileProjection` to `"not_applicable"` when unsubmitted contact mutations are cancelled, recovered, or failed before sending, allow interrupted `phase = "projecting"` menu clicks to recover without profile writes, and let legacy cancelled or non-partial failed contact mutations compact and retire normally instead of blocking rollback or staying pinned in retention.

- [#1540](https://github.com/thisnick/agent-wechat/pull/1540) [`7461112`](https://github.com/thisnick/agent-wechat/commit/74611122b736e24e3d0d84412c97107c03aac9d7) Thanks [@thisnick](https://github.com/thisnick)! - Clicking a desktop notification for a due message reminder now opens the original chat at the reminded message (using the structured `reminder` target exposed on due reminder cards), falling back with the reminder list's notice wording if the message cannot be found in history and suppressing notices if the jump is cancelled.

- [#1508](https://github.com/thisnick/agent-wechat/pull/1508) [`a4c135e`](https://github.com/thisnick/agent-wechat/commit/a4c135e80d4753ba52255ea00a9188bee5aa6d66) Thanks [@thisnick](https://github.com/thisnick)! - Fix direct video call orientation for desktop peers and improve virtual-frame orientation handling:

  - Send upright (`0°`) video with wire orientation code `2` on direct calls when the server's negotiated capability rotation parameter indicates a desktop peer (`1`), while keeping the existing 90° CCW pixels and wire orientation code `1` for mobile peers, unknown/default values, and conferences.
  - Add call protocol v5 (compatible with v3 and v4 clients and daemons) with an optional `rotationDegrees` hint on outgoing video track formats so `wx`, the desktop app, and the browser UI encode directly in the target wire orientation without double-transcoding, while the daemon still rotates frames from older clients when needed.
  - `wechat-protocol`: relax virtual-frame header detection to ignore `x_groups` and clear stale virtual-frame orientation across encoder restarts (including restarts moving the frame index back by 256 or more) only when the restarted media packet header carries an explicit display orientation (`1..=4`).
  - `wechat-calls`: when `WX_CALL_VIDEO_TRACE=1` is enabled, trace incoming virtual-frame orientation packets, mid-call frame orientation transitions, server capability rotation parameters, and incoming RUDP app-command version headers.

- [#1512](https://github.com/thisnick/agent-wechat/pull/1512) [`ce52cfb`](https://github.com/thisnick/agent-wechat/commit/ce52cfb1f336442cbecc5ce0b1ef82cb12715f86) Thanks [@thisnick](https://github.com/thisnick)! - Resolve original image bytes by advertised content MD5 in `wechat-profile` (`ProfileReader::cached_image`) even after the message receives its own `MessageResourceInfo` row (for example from caching its standard or thumbnail copy) and across multiple hardlink rows holding identical verified bytes. Previously, an image message whose original was adopted from an earlier duplicate copy in the official profile was reported `available`, yet reading its content returned `404 media_not_cached` once a standard/thumbnail resource row or a second hardlink row existed. Existing affected rows now read directly from the owned profile file with full MD5 and SHA-256 verification without migration, re-download, or duplicate storage.

- [#1506](https://github.com/thisnick/agent-wechat/pull/1506) [`dbff2c6`](https://github.com/thisnick/agent-wechat/commit/dbff2c6ec73ac0ccafa55f858949fe13f2e759b0) Thanks [@thisnick](https://github.com/thisnick)! - Preserve original image quality automatically when forwarding a photo one by one (`--mode separate`) whose resolved source is a verified original copy, while keeping standard-only forwards at standard quality. Strip metadata chunks from unresized upright 8-bit PNGs before comparing against JPEG so compact palette and optimized PNGs are no longer replaced by larger lossy JPEGs.

- [#1519](https://github.com/thisnick/agent-wechat/pull/1519) [`ef5e492`](https://github.com/thisnick/agent-wechat/commit/ef5e492e35866f7272d9d9efa4e31bc2c2b4dc65) Thanks [@thisnick](https://github.com/thisnick)! - Tighten an existing owned `agent/media` directory with overly broad permissions (such as `0755`) to `0700` on an opened handle instead of failing media uploads with HTTP 500, and tighten existing owned regular media payload files on read when their permissions are too open. Already-private cached files under a symlinked `agent/media` stay readable without modifying anything through the link; writes, permission repair, and cleanup refuse symlinks with HTTP 409 `media_storage_unsafe`, and non-directories and foreign-owned paths are refused for all operations (keeping the strict `dataDir` check unchanged). `wx daemon doctor` and `wx daemon doctor --fix` skip `agent/media` cleanup when the folder is unsafe, continue trimming `control.sqlite`, and warn with recovery instructions. Thanks to @snowzlmbot (#1505).

- [#1553](https://github.com/thisnick/agent-wechat/pull/1553) [`ec00750`](https://github.com/thisnick/agent-wechat/commit/ec0075043c2fae7c85075b8bdf2d193b559c6640) Thanks [@thisnick](https://github.com/thisnick)! - Keep the first OmniSearch result highlighted when parallel local sources resolve out of display order (for example `non_contact` before `unknown` in **Other people**, or **Groups** before **Friends** in **All**), unless the user has explicitly moved selection by keyboard or pointer.

- [#1542](https://github.com/thisnick/agent-wechat/pull/1542) [`a8d8b43`](https://github.com/thisnick/agent-wechat/commit/a8d8b43f786d08a6f1ee55c94f842baaa0e5b080) Thanks [@thisnick](https://github.com/thisnick)! - Damaged videos are now always repaired before sending instead of sometimes being sent as they are.

- [#1550](https://github.com/thisnick/agent-wechat/pull/1550) [`5db8b15`](https://github.com/thisnick/agent-wechat/commit/5db8b1527f1370683a83acb4d19ccf71556f9417) Thanks [@lazyalex616](https://github.com/lazyalex616)! - Show the text of a system notice that contains a web link, such as "Your account has been restricted from chatting in this group. Tap Learn More." It was shown empty.

- [#1549](https://github.com/thisnick/agent-wechat/pull/1549) [`0f94652`](https://github.com/thisnick/agent-wechat/commit/0f94652931659965d9b444b32f7795f9226c5d5a) Thanks [@thisnick](https://github.com/thisnick)! - Stopping or restarting the daemon while an outgoing photo, video, file, or voice send is queued or still preparing (or verifying an already-uploaded copy before submission), while an attachment or favorite is downloading, or while a sticker job is in a safe non-submitting step now pauses the job so it resumes automatically on restart instead of failing. Sends and sticker actions already in an uncertain upload, reservation, or submission phase still end `needs_review` and are never resent automatically.

- [#1518](https://github.com/thisnick/agent-wechat/pull/1518) [`0401804`](https://github.com/thisnick/agent-wechat/commit/0401804a3edc677b22c7d6426509fc9bf493bcd5) Thanks [@thisnick](https://github.com/thisnick)! - Distinguish `article_blocked` in the article reader dialog so blocked pages show a clear notice and promote **Open original** instead of a futile **Try again** button.

- [#1499](https://github.com/thisnick/agent-wechat/pull/1499) [`3128f35`](https://github.com/thisnick/agent-wechat/commit/3128f3501fa35b1ce27b1919f14ff21d8c7b7ee3) Thanks [@lazyalex616](https://github.com/lazyalex616)! - Prepare the playback copy of a sent video by the official Linux client's rules.

  - Its longest edge was limited to 720 pixels, so a 1080 x 1920 video played at 404 x 720 on the receiving phone. The limit is now 1,280 pixels for videos up to two minutes and 960 pixels for longer ones, and a reduced frame's shorter edge is a multiple of 16.
  - A video already within the size, frame rate and bitrate limits is no longer encoded again. Its container and per-stream metadata, chapters, extra tracks and H.264 SEI units are still removed, and an oversized copy falls back to encoding within the 25 MiB cap.
  - Frame rate and bitrate no longer rise above the source's, including for slower unevenly timed videos. A 24 fps, 450 kbit/s video was sent at 30 fps and nearly four times its size.
  - HDR video (HLG and PQ) is converted to standard-range BT.709 using `zscale` when available, with a built-in `lut3d` fallback when FFmpeg lacks `zscale`.
  - Up to 10% damaged frames no longer stop a send, while sources with more than 10% damaged video or audio frames are refused.
  - Preparation no longer decodes the whole source an extra time to count its frames.

- Updated dependencies [[`929f5a8`](https://github.com/thisnick/agent-wechat/commit/929f5a8f0c71e25747c559afbc0c9cc5ba890720), [`7461112`](https://github.com/thisnick/agent-wechat/commit/74611122b736e24e3d0d84412c97107c03aac9d7), [`a4c135e`](https://github.com/thisnick/agent-wechat/commit/a4c135e80d4753ba52255ea00a9188bee5aa6d66), [`ec00750`](https://github.com/thisnick/agent-wechat/commit/ec0075043c2fae7c85075b8bdf2d193b559c6640), [`16e5611`](https://github.com/thisnick/agent-wechat/commit/16e56116a1b2db59ba8ac526a0a7b8c18f3eeeec), [`c1676fb`](https://github.com/thisnick/agent-wechat/commit/c1676fb5a3ce03c35c8570f3d10b0a5d6ed2e555), [`3ae5f83`](https://github.com/thisnick/agent-wechat/commit/3ae5f834f043be82cfa783463374a8e453f9c482), [`3b355b8`](https://github.com/thisnick/agent-wechat/commit/3b355b82a4b3586d65b0da4ecacefa106709bd06), [`c0f8c70`](https://github.com/thisnick/agent-wechat/commit/c0f8c7097f61dda255105064a946cf1d40686db3), [`0401804`](https://github.com/thisnick/agent-wechat/commit/0401804a3edc677b22c7d6426509fc9bf493bcd5), [`114bbdd`](https://github.com/thisnick/agent-wechat/commit/114bbddc51f11a18d233c7341ee4141009a628e7), [`7ab0921`](https://github.com/thisnick/agent-wechat/commit/7ab0921cf24d49efa883c82ae2ae9d7fb2e76e03), [`2896a9e`](https://github.com/thisnick/agent-wechat/commit/2896a9e0d949d5242c74df77dec5fe0f4e58df10), [`ddda582`](https://github.com/thisnick/agent-wechat/commit/ddda582c6aa30b28e3150501138909c8eca1152b), [`4c09360`](https://github.com/thisnick/agent-wechat/commit/4c093606dd68521b86640f9cc21dd339bc7a9e33), [`b918f78`](https://github.com/thisnick/agent-wechat/commit/b918f784f5a31ac4325c92d056279b2e2f566234)]:
  - @agent-wechat/client-ui@0.21.0

## 4.16.0

### Patch Changes

- [#1488](https://github.com/thisnick/agent-wechat/pull/1488) [`f39f7f4`](https://github.com/thisnick/agent-wechat/commit/f39f7f416d83672be7230f82a5b6128d9ede161e) Thanks [@thisnick](https://github.com/thisnick)! - Write new official-account, service, notification and enterprise messages to `message/biz_message_0.db` instead of `message/message_0.db`, matching the official Linux client's message database routing. Existing profiles without `biz_message_0.db` initialize it on demand, and chats with earlier messages in `message_0.db` continue to read, search, page, recall and repair across both databases without duplicates. `wechat-profile` adds `BIZ_MESSAGE_DATABASE`, `is_business_message_peer`, `is_classified_account` and `apply_initialize_biz_messages`.

- [#1485](https://github.com/thisnick/agent-wechat/pull/1485) [`87c4b36`](https://github.com/thisnick/agent-wechat/commit/87c4b36a2f77b592724ec82b20fefc043afe64a8) Thanks [@thisnick](https://github.com/thisnick)! - A dismissed send no longer comes back when the page is reloaded right after dismissing it. Other changes to drafts and unfinished sends made just before a reload are kept too.

## 4.15.0

### Minor Changes

- [#1410](https://github.com/thisnick/agent-wechat/pull/1410) [`4667130`](https://github.com/thisnick/agent-wechat/commit/4667130183f4181818ef511debac2badc8d0c3e0) Thanks [@thisnick](https://github.com/thisnick)! - Mark a chat unread with `wx chats unread`, `PUT /threads/{thread}/unread-mark` or `markUnread()` in the TypeScript SDK. The mark is saved in the WeChat profile and sent to your other devices, and a mark made on another device arrives here. Chats now report `markedUnread` and `badgeCount`, and marking a chat read also removes the mark. Opening a chat on your phone now also marks it read here when the phone's notice doesn't name its last message; before, such a notice was skipped. `wechat-protocol` adds `NativeClient::notify_session_mark` and `parse_remote_thread_unread`; `wechat-profile` adds `apply_thread_unread_mark`. Thanks to @teest114514.

- [#1414](https://github.com/thisnick/agent-wechat/pull/1414) [`1a9388d`](https://github.com/thisnick/agent-wechat/commit/1a9388dd0a491a6662b984cba1139cf510b8790d) Thanks [@thisnick](https://github.com/thisnick)! - Raise the native call duration limit from 20 minutes to 24 hours across direct, group, and older-style incoming voice calls, align the client UI cap warning to 23:55 and format multi-hour call timers as `HH:MM:SS`, and allow OpenClaw `calls.voice.maxDurationSeconds` up to 86,400 seconds (keeping the 3,600-second default).

- [#1416](https://github.com/thisnick/agent-wechat/pull/1416) [`7251e52`](https://github.com/thisnick/agent-wechat/commit/7251e528494a6db6ab45faa6bc4a84c8834214d4) Thanks [@thisnick](https://github.com/thisnick)! - Send a location pin with `wx messages send CHAT_ID --location LAT,LON --title NAME` or `kind: "location"` on `POST /v1/accounts/{account}/sends`. The pin is saved to your own chat history like other messages. Coordinates are WGS-84, as GPS gives them, and are converted for mainland China, where WeChat uses GCJ-02; add `--coordinate-system gcj02` to send numbers copied from WeChat, Tencent Maps or Amap unchanged.

  Locations you read are now WGS-84 too: for a pin or favorite in mainland China, `latitude` and `longitude` change by up to about 700 meters, and `coordinateSystem` is `wgs84` instead of `unknown`. The place of a Moments post is converted in the same way. WeChat's own numbers are in the new `wechatLatitude` and `wechatLongitude`. Elsewhere the numbers stay the same.

  `wechat-protocol` gets `location::static_location_xml`, which builds the pin's message XML, and `wechat-profile` gets `ProfileReader::moment_place_ids`. Thanks @teest114514 for the original implementation.

### Patch Changes

- [#1407](https://github.com/thisnick/agent-wechat/pull/1407) [`cc04440`](https://github.com/thisnick/agent-wechat/commit/cc0444024c363526aab9e98aa2821309b7cdf783) Thanks [@thisnick](https://github.com/thisnick)! - `wx messages article`, `wx favorites article` and `wx moments article`, and the matching HTTP routes, answer `article_blocked` if WeChat sends the read to its blocked-page notice instead of the article. This hasn't been confirmed with a real article yet. The command prints "WeChat blocked this page" and doesn't suggest a retry, and the app says that WeChat didn't open the article. Thanks to @teest114514.

- [#1483](https://github.com/thisnick/agent-wechat/pull/1483) [`e41e040`](https://github.com/thisnick/agent-wechat/commit/e41e0400c1b1a2beb44cfbd76a48e6bb1ad2916d) Thanks [@thisnick](https://github.com/thisnick)! - Send paced silent audio frames during active direct and older-style voice calls when no local audio frames are arriving (for example, when no media client is attached, the microphone is unavailable or disconnected, or local audio output is paused). Previously, sending nothing for about 31 seconds caused an official peer to end the call as interrupted.

- [#1445](https://github.com/thisnick/agent-wechat/pull/1445) [`dab0390`](https://github.com/thisnick/agent-wechat/commit/dab03906c19220546f1eaa2a6611bd7c5a16b840) Thanks [@thisnick](https://github.com/thisnick)! - Write the uncompressed size into compressed message fields in the official profile, as the official client does. Without it, the official Linux client's database library can't read the row, and a chat opened there can be missing that message and everything older.

- [#1423](https://github.com/thisnick/agent-wechat/pull/1423) [`79750b7`](https://github.com/thisnick/agent-wechat/commit/79750b7c37ea221fcfc590303632b92401bd90fc) Thanks [@thisnick](https://github.com/thisnick)! - Report the local hub's own startup diagnostic instead of a raw pipe error when the bundled `wx` hub exits before the desktop app finishes writing the access key to stdin, and stop the child process and clear its starting PID if writing the key fails while the child is still running.

- [#1482](https://github.com/thisnick/agent-wechat/pull/1482) [`992a8c6`](https://github.com/thisnick/agent-wechat/commit/992a8c68485b7dbd46f8debcad4743cf1e28d93a) Thanks [@thisnick](https://github.com/thisnick)! - Video calls are less likely to fail with "ffmpeg has no available H265 encoder" when FFmpeg is slow to start on a busy computer. The checks for its encoders, decoders and options now share 10 seconds, instead of each having to finish within 3.

- [#1419](https://github.com/thisnick/agent-wechat/pull/1419) [`ceb747f`](https://github.com/thisnick/agent-wechat/commit/ceb747f0692af3129152fff45f45ecde1b797c73) Thanks [@thisnick](https://github.com/thisnick)! - Bind native hub TCP listeners and desktop/CLI port pre-checks with `SO_EXCLUSIVEADDRUSE` on Windows (plus a Windows TCP listener-table check for existing wildcard listeners) via `wechat_platform::bind_tcp_exclusive`, so the hub and pre-checks reject occupied ports instead of co-binding and loopback traffic stays routed to the hub's listener. Classify port-unavailable bind errors consistently across the hub, desktop app, and CLI via `wechat_platform::is_port_unavailable`, and bind an explicit network listener before an ephemeral (`port 0`) local listener in `wechat-hub` so both cannot land on the same port. Linux and macOS keep existing socket, shutdown, and quick-restart behavior unchanged. On Windows, treat Winsock access-denied bind errors (`WSAEACCES`) for occupied or system-reserved ports with the port-unavailable error path, and after in-progress requests finish during Windows hub shutdown, close any remaining idle or pre-shutdown lingering connections abortively after a brief graceful drain so immediate restarts on the same ports succeed even when a peer never closes its side.

- [#1475](https://github.com/thisnick/agent-wechat/pull/1475) [`7ec9a3e`](https://github.com/thisnick/agent-wechat/commit/7ec9a3ef9c0c6c318c107f36b1176a0d882e605b) Thanks [@thisnick](https://github.com/thisnick)! - Fix an ordering bug where incoming direct calls could stop ringing after a few seconds when a `LiveSync` AV update arrived before the caller's member ID was bound by a roster update.

- [#1430](https://github.com/thisnick/agent-wechat/pull/1430) [`ca5f539`](https://github.com/thisnick/agent-wechat/commit/ca5f5395b0f5b061b46690fa2d95923a9443a21a) Thanks [@thisnick](https://github.com/thisnick)! - The place of a Moments post whose saved latitude and longitude are exchanged is now read in the right order, when the saved latitude is beyond 90 degrees and so can't be one. Other exchanged pairs can't be recognized and stay as saved.

- [#1452](https://github.com/thisnick/agent-wechat/pull/1452) [`f5b32d2`](https://github.com/thisnick/agent-wechat/commit/f5b32d239dc2e62cc251cb76582fe1682830ef4c) Thanks [@thisnick](https://github.com/thisnick)! - Messages that earlier versions saved in a form the official Linux app can't read are repaired once per profile, in the background after the account connects. The official app then shows the older history of those chats again. Message content, IDs, times and order don't change.

- [#1426](https://github.com/thisnick/agent-wechat/pull/1426) [`3d25403`](https://github.com/thisnick/agent-wechat/commit/3d25403db058aff7ff24e9a11c2035a62b33a1c4) Thanks [@thisnick](https://github.com/thisnick)! - Keep `idempotency_key_expired` and other store errors intact on `GET /v1/accounts/{account}/sends/by-idempotency-key` instead of masking them as `not_found`, and allow retrying unreceived single-media, batch, and text sends with their original idempotency key and uploaded sources after Check status confirms `404 not_found`.

- [#1480](https://github.com/thisnick/agent-wechat/pull/1480) [`279a485`](https://github.com/thisnick/agent-wechat/commit/279a485cfb6e4a947685fca1fbabd2f53bd585ce) Thanks [@thisnick](https://github.com/thisnick)! - Allow direct voice and video calls to connect and stay active when a participant is muted (or has microphone and camera off) at join time or mid-call, including AV replacement snapshots that omit muted members.

- Updated dependencies [[`4667130`](https://github.com/thisnick/agent-wechat/commit/4667130183f4181818ef511debac2badc8d0c3e0), [`3d25403`](https://github.com/thisnick/agent-wechat/commit/3d25403db058aff7ff24e9a11c2035a62b33a1c4)]:
  - @agent-wechat/client-ui@0.20.0

## 4.14.0

### Minor Changes

- [#1368](https://github.com/thisnick/agent-wechat/pull/1368) [`104d75c`](https://github.com/thisnick/agent-wechat/commit/104d75caf19f274d1b9e15c6ed864d35fbe47019) Thanks [@thisnick](https://github.com/thisnick)! - Add end-to-end support for WeChat partial-text quoted replies (`<partialtext>`): verify and expose selected quoted excerpts on receive (`NativeQuoteReference.partial`) across text and photo/video/sticker replies, pass quoted excerpts accurately to OpenClaw agents, send verified partial quotes via API (`QuoteSendReference.partial`) and CLI (`wx messages send --quote-text/--quote-occurrence`, `wx stickers send`), and add a selection-hover Quote pill and partial-quote composer preview in the client UI.

### Patch Changes

- [#1369](https://github.com/thisnick/agent-wechat/pull/1369) [`c169832`](https://github.com/thisnick/agent-wechat/commit/c1698324ca3a3ed57cd3625f20a212748675dc88) Thanks [@thisnick](https://github.com/thisnick)! - Allow configuring the device name (`computerName`) that the daemon reports to WeChat via `server/config.toml` or `AGENT_WECHAT_COMPUTER_NAME` (default `agent-wechat`, 1–100 UTF-8 bytes, no control characters), and use it across all logins and session renewals without subsystem suffixes. Deprecate and ignore `computerName` on `POST /v1/accounts/{account}/auth/login`, stop sending a hardcoded `computerName` from the OpenClaw plugin, and isolate the Desktop app's bundled hub from `AGENT_WECHAT_COMPUTER_NAME`.

- Updated dependencies []:
  - @agent-wechat/client-ui@0.19.3

## 4.13.0

### Minor Changes

- [#1353](https://github.com/thisnick/agent-wechat/pull/1353) [`12501df`](https://github.com/thisnick/agent-wechat/commit/12501df858c4cf3f9e36c081587f9af4118f168b) Thanks [@thisnick](https://github.com/thisnick)! - Upgrade direct WeChat video calls to HD (1080p/720p) at up to 24 fps, prevent standard-codec peers from getting locked into Vcodec1 fallback, and decode compressed H.265/H.264 receive video locally via FFmpeg in the desktop app instead of capping desktop receive at 640x480 JPEG.

### Patch Changes

- Updated dependencies [[`12501df`](https://github.com/thisnick/agent-wechat/commit/12501df858c4cf3f9e36c081587f9af4118f168b)]:
  - @agent-wechat/client-ui@0.19.2

## 4.12.1

## 4.12.0

### Minor Changes

- [#1340](https://github.com/thisnick/agent-wechat/pull/1340) [`dff277f`](https://github.com/thisnick/agent-wechat/commit/dff277f16833ac2075202fabd128dfa01f331ce2) Thanks [@thisnick](https://github.com/thisnick)! - Desktop now requests up to 1080p automatically on direct video calls. The daemon accepts HD requests without a settings change.

## 4.11.1

### Patch Changes

- [#1333](https://github.com/thisnick/agent-wechat/pull/1333) [`03f0321`](https://github.com/thisnick/agent-wechat/commit/03f03211ab340bceedeeff549e50e203c48a99ec) Thanks [@thisnick](https://github.com/thisnick)! - Clear the Moments feed update dot whenever a fresh page-1 Moments feed load succeeds (including opening Moments from the sidebar even when the notified post is absent from page 1, SSE gap recovery, and post-publish refreshes), refresh and clear when clicking the sidebar Moment button or Feed tab while already on the Moments feed, and queue concurrent `markMomentsRead` calls instead of dropping newer cutoffs.

- Updated dependencies [[`03f0321`](https://github.com/thisnick/agent-wechat/commit/03f03211ab340bceedeeff549e50e203c48a99ec)]:
  - @agent-wechat/client-ui@0.19.1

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

- Updated dependencies [[`0ce3ba8`](https://github.com/thisnick/agent-wechat/commit/0ce3ba8cd9aa2bd81a704c93ef449172ec0b45bf)]:
  - @agent-wechat/client-ui@0.19.0

## 4.10.1

### Patch Changes

- [#1320](https://github.com/thisnick/agent-wechat/pull/1320) [`ead5cd1`](https://github.com/thisnick/agent-wechat/commit/ead5cd16d7f45f67d7961af51c33c2e77e7b86e8) Thanks [@thisnick](https://github.com/thisnick)! - Fix three personal-profile and settings polish issues:

  - Render personal QR codes locally from WeChat's `Style = 994` URL for both `classic` (monochrome black-on-white) and `colorful` (high-contrast diagonal foreground gradient, adapting to the cached avatar's dominant colors with a WeChat green-to-cyan fallback), instead of requesting legacy server-styled `Style = 0` for Classic and drawing plain B&W for Colorful.
  - Cache the account's Moments cover photo on both the daemon (`own-cover-cache` sealed runtime entry keyed by source URL, invalidated on cover upload/change/clear, with `If-None-Match` -> `304 Not Modified` on `GET /v1/accounts/{account}/profile/cover`) and the client UI (`OwnCoverCache` in memory and `BrowserCache` IndexedDB across views and reloads).
  - Reserve the "Restore to default" button height on `.font-size-head` / `.font-size-meta` so the Chat Font Size settings card no longer changes height when switching between Default and non-default levels.

## 4.10.0

### Minor Changes

- [#1305](https://github.com/thisnick/agent-wechat/pull/1305) [`a9ce706`](https://github.com/thisnick/agent-wechat/commit/a9ce70609779b747ed1b37d9c0690aa13f8e0c36) Thanks [@thisnick](https://github.com/thisnick)! - Add an adjustable six-level **Chat font size** slider (`Small` 12px through `Largest` 20px, preserving the `Default` 13px size) under **Settings → General → Display**. Changes apply immediately across direct and group conversations (messages, quotes, in-chat cards, notices, and composer) and persist per device across reloads and desktop restarts; when a conversation is open behind Settings, sliding yields the dialog chrome for a live peek-through preview (falling back to a compact sample bubble otherwise).

- [#1313](https://github.com/thisnick/agent-wechat/pull/1313) [`f59bae7`](https://github.com/thisnick/agent-wechat/commit/f59bae7c2f0066e9488704ee75eb4fb956f39c23) Thanks [@thisnick](https://github.com/thisnick)! - Project incoming NewSync own-profile commands (`1` `ModUserInfo`, `35` `ModUserImg`, and `44` `UserInfoExt`) directly into `contact.db`, `head_image.db`, and `own-profile-ext`, and refresh open profile views and avatars live over SSE when profile, avatar, or Moments cover changes arrive from another device.

- [#1309](https://github.com/thisnick/agent-wechat/pull/1309) [`cecfe4b`](https://github.com/thisnick/agent-wechat/commit/cecfe4b6da18466ddea66cc65394fa7d574af468) Thanks [@thisnick](https://github.com/thisnick)! - Add full personal profile management across `wechat-protocol`, `wechat-media`, `wechat-profile`, `wechat-core`, the HTTP API (`/v1/accounts/{account}/profile*`), the TypeScript SDK, the `wx me` CLI, and the client UI (unified **Me** hub and upgraded **My Moments** self album): view and edit nickname, gender, region, What's Up signature, Tickle suffix, own profile photo, Moments cover, and personal QR code (read and reset).

### Patch Changes

- [#1317](https://github.com/thisnick/agent-wechat/pull/1317) [`669acfc`](https://github.com/thisnick/agent-wechat/commit/669acfc67b1189cf935d81ab01f7e376d8f05de0) Thanks [@thisnick](https://github.com/thisnick)! - Switch between the pinned region-1 Hybrid ECDH business certificates (`10014` and `10001`) and retry once when WeChat returns service code `-305` during login QR, poll, saved-device push, manual authentication, or session renewal, and preserve `10001` across login steps.

- [#1315](https://github.com/thisnick/agent-wechat/pull/1315) [`2a5f2ce`](https://github.com/thisnick/agent-wechat/commit/2a5f2ce925de6fb05c31ded9e250dd086e73926f) Thanks [@muzi-xiaoren](https://github.com/muzi-xiaoren)! - Preserve PNG avatars within the 10 MiB upload limit (stripping source metadata and falling back to JPEG if PNG output exceeds 10 MiB) and raise the prepared avatar edge limit to 2560 pixels across `wechat-media` and the desktop crop dialog without enlarging smaller crops. Lower CGI 157 avatar upload chunks to 192 KiB with mid-stream transport fallback to 60 KiB / 8 KiB (excluding server rejections), automatically retry once as a 1440 px JPEG if WeChat rejects a PNG or >1440 px upload with `ret = -2`, project validated server-returned PNG or JPEG avatars (within 2 MiB, with bounded JPEG fallback) into `head_image.db`, preserve explicit binary `Content-Type` headers in `@agent-wechat/shared`, and keep Moments covers on the existing JPEG path. Thanks @muzi-xiaoren!

- Updated dependencies [[`a9ce706`](https://github.com/thisnick/agent-wechat/commit/a9ce70609779b747ed1b37d9c0690aa13f8e0c36)]:
  - @agent-wechat/client-ui@0.18.0

## 4.9.0

### Minor Changes

- [#1298](https://github.com/thisnick/agent-wechat/pull/1298) [`bdd36f0`](https://github.com/thisnick/agent-wechat/commit/bdd36f09f47f8de24b8be8c6431752fe58b48796) Thanks [@thisnick](https://github.com/thisnick)! - Distinguish factual `article_unavailable` reasons and extract structured visible media from Official Account articles (#1282).

  - HTTP 502 `article_unavailable` responses now include an optional factual `reason` (`authorization_invalid`, `destination_not_allowed`, `timeout`, `response_too_large`, `fetch_failed`, `redirect_not_allowed`, `too_many_redirects`, `http_status`, `body_missing`, or `body_empty`) and, for `http_status`, an integer `upstreamStatus` (`100..=599`). Raw transport errors, authorized URLs, request headers, and page HTML are discarded and never returned. `wx` (human and `--json` output) and `NativeApiError` in `@agent-wechat/shared` surface `reason` and `upstreamStatus`.
  - `MessageArticle` adds an optional `media` list of visible images, videos, audio items, embedded players, and ID-only references declared inside `#js_content` in document order (distinguishing `direct`, `player`, and `reference` without synthesizing playback URLs). Media-only articles now succeed with empty `markdown` and populated `media`, and `wx` and the client UI article reader render them cleanly. Thanks to @yingjvwairen for the proposal.

- [#1293](https://github.com/thisnick/agent-wechat/pull/1293) [`4b07f7c`](https://github.com/thisnick/agent-wechat/commit/4b07f7c9fee34e585454290149894d75a319a097) Thanks [@thisnick](https://github.com/thisnick)! - Show compact quote previews above photo, video, sticker, voice, and media-set replies in the client UI (resolving loaded originals locally, keeping sender attribution when unloaded, and displaying recalled wording when recalled, with click-to-jump). Allow replying from the composer with photos, videos, voice notes, media sets, or saved stickers without typing text (keeping text required for plain files and older hubs), showing the quote on pending media previews and clearing the reply after sending. Advertise `quotedMediaSend` and `quotedMediaSendScopes` in daemon account capabilities.

- [#1290](https://github.com/thisnick/agent-wechat/pull/1290) [`8448b7b`](https://github.com/thisnick/agent-wechat/commit/8448b7bdf94713cbe9355ea3bcd223426afeb76f) Thanks [@thisnick](https://github.com/thisnick)! - Renew each connected account's WeChat session every 24 hours with its saved login, instead of only after WeChat rejects the session. A renewal waits while a call (a ringing one included), a send, a media job, another change or another request to WeChat is under way. If WeChat doesn't accept one, the account stays signed in and the daemon tries again after 10 minutes, doubling the wait up to 6 hours. Set `sessionRenewalSeconds` in `config.toml` to change the interval (at least 300), or to `0` to turn scheduled renewal off. Thanks to @HypoxanthineOvO for the first version (#1280).

### Patch Changes

- [#1299](https://github.com/thisnick/agent-wechat/pull/1299) [`985b022`](https://github.com/thisnick/agent-wechat/commit/985b02214df5a04773f6e08ec9a03d73f8d360f1) Thanks [@thisnick](https://github.com/thisnick)! - Fix CDN multi-range downloads (including nested forwarded chat-history videos) failing after the first 64 KiB chunk when `substituteftype` or `rsppicformat` uses the zero sentinel (`0`) on subsequent ranges, classify exhausted empty/unparseable CDN replies and retryable transport errors as retryable `transport_unavailable`, and persist typed, privacy-safe `result.cdnDownloadFailure` diagnostics on failed media jobs. In `wechat-protocol`, add `media::CdnDownloadFailure`, `media::CdnDownloadFailureCause`, and `media::is_unreadable_cdn_reply`.

- [#1294](https://github.com/thisnick/agent-wechat/pull/1294) [`7a1c043`](https://github.com/thisnick/agent-wechat/commit/7a1c0436aaa45880c6f144ba689852c09eda93cb) Thanks [@thisnick](https://github.com/thisnick)! - Align Settings dropdowns and hub action buttons, unify 32px control geometry across all Settings tabs, trim redundant section scope and explainer text, clarify technical copy with documentation links (including fixing `wx config servers add`), and update the onboarding preview illustration heading from "Chats" to "Messages" to match the chat sidebar.

- Updated dependencies [[`bdd36f0`](https://github.com/thisnick/agent-wechat/commit/bdd36f09f47f8de24b8be8c6431752fe58b48796), [`4b07f7c`](https://github.com/thisnick/agent-wechat/commit/4b07f7c9fee34e585454290149894d75a319a097), [`7a1c043`](https://github.com/thisnick/agent-wechat/commit/7a1c0436aaa45880c6f144ba689852c09eda93cb)]:
  - @agent-wechat/client-ui@0.17.0

## 4.8.0

### Minor Changes

- [#1273](https://github.com/thisnick/agent-wechat/pull/1273) [`62f036d`](https://github.com/thisnick/agent-wechat/commit/62f036dfea0b61a8a2f5dbc2b60292807cd49086) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: display grouped photo and video sets (`mediaGroup`) as borderless adaptive collages in chat, and add a "Send as a set" option to the attachment tray when staging 3 or more photos and videos. Recalled set members keep their recall notice visible alongside remaining items, clicking any tile opens the existing flat conversation carousel at that item, Show message jumps back to and highlights the collage, partial batch sends show failed tile overlays with Retry unsent, and same-second message ordering now uses numeric `serverId`s so set tiles stay in order. Also wires `SendPlan.media_group` into outgoing profile projection in `wechat-core` so sent media sets store `<extcommoninfo><groupinfo>` and expose `mediaGroup` immediately. Thanks to @muzi-xiaoren for the original image grouping work (#1258).

- [#1267](https://github.com/thisnick/agent-wechat/pull/1267) [`2a6b083`](https://github.com/thisnick/agent-wechat/commit/2a6b08336223b65884bf69125858b825e3bbb595) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: redesign the Settings modal with a scope-aligned three-tab Information Architecture (`General`, `Accounts`, `Hubs`) built on the shared `<Dialog>` and `<ModalHeader>` primitives:

  - **General**: Display (`Appearance`, `Language`), Calls (`Camera preview before video calls` toggle + passive `Microphone`, `Speaker`, and `Camera` selectors synced with `CallController`), Desktop app controls (`Open at login`, master `Message notifications`, `Notification sound`, and `Command-line tool` / `Install wx`), and `About` / `DesktopUpdates` + support links.
  - **Accounts**: Hub-scoped multi-account manager absorbing the retired `ProfileDialog`, allowing inspection and management of any account on the current hub across clearly separated `Hub settings`, `This app (local only)` (per-account notifications with shortcut to General + local temporary cache), and `WeChat session and profile` cards; reachable from both chat and the pre-account `AccountChooser` screen.
  - **Hubs**: Saved/current hub switcher with inline `+ Connect hub` form, Web `Switch hub` control, active remote hub credentials card, and a separated `This computer’s local hub daemon` section with Troubleshoot controls.

- [#1272](https://github.com/thisnick/agent-wechat/pull/1272) [`cfbadc3`](https://github.com/thisnick/agent-wechat/commit/cfbadc316a9294a1fb19856a9e365b28e0e04026) Thanks [@thisnick](https://github.com/thisnick)! - Add outbound WeChat typing and voice-recording indicators across `wechat-protocol`, the daemon HTTP API (`PUT /v1/accounts/{a}/threads/{id}/typing`), the TypeScript SDK (`setThreadTyping`), `wx chats typing`, the desktop composer, and the OpenClaw channel plugin (matching OpenClaw's WhatsApp typing lifecycle).

### Patch Changes

- [#1266](https://github.com/thisnick/agent-wechat/pull/1266) [`3161799`](https://github.com/thisnick/agent-wechat/commit/3161799d0cef379a3b0eebc35f031ee9a47a1904) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: standardize native modal dialogs across chats, contacts, groups, calls, Moments, Favorites, stickers, articles, and red packets onto a shared `<Dialog>` primitive with unified framing and `::backdrop`, top-layer `showModal()` lifecycle, focus restoration, drag-release-safe backdrop dismissal, and synthetic portal event isolation.

- [#1260](https://github.com/thisnick/agent-wechat/pull/1260) [`b11bb0d`](https://github.com/thisnick/agent-wechat/commit/b11bb0d54a778610fd0557f2157398863c4e5ba8) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: extract a shared zero-dependency `<HorizontalScroller>` primitive for horizontal pill/filter strips and migrate the conversation category filter bar and Favorites type filter strip onto it.

- [#1261](https://github.com/thisnick/agent-wechat/pull/1261) [`3787111`](https://github.com/thisnick/agent-wechat/commit/37871115a9d943b9760b1ea77cbfe39940645c3a) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: standardize circular video play overlay badges across chat media, chat history, Channels cards, Moments, and Favorites onto a shared domain-agnostic `<PlayBadge>` primitive with unified sizing, optical triangle alignment, dark mode styling, and reduced-motion support.

- [#1262](https://github.com/thisnick/agent-wechat/pull/1262) [`83c555a`](https://github.com/thisnick/agent-wechat/commit/83c555add1cea2e299307148356b938d8be600d0) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: standardize toggle switch controls across conversation details, group settings, contact privacy/block cards, account notifications, and desktop preferences onto a shared zero-dependency `<Switch>` primitive with consistent design tokens, destructive tone, unknown/loading states, ref forwarding, reduced-motion support, and coarse-pointer touch targets.

- Updated dependencies [[`62f036d`](https://github.com/thisnick/agent-wechat/commit/62f036dfea0b61a8a2f5dbc2b60292807cd49086), [`2a6b083`](https://github.com/thisnick/agent-wechat/commit/2a6b08336223b65884bf69125858b825e3bbb595), [`3161799`](https://github.com/thisnick/agent-wechat/commit/3161799d0cef379a3b0eebc35f031ee9a47a1904), [`b11bb0d`](https://github.com/thisnick/agent-wechat/commit/b11bb0d54a778610fd0557f2157398863c4e5ba8), [`3787111`](https://github.com/thisnick/agent-wechat/commit/37871115a9d943b9760b1ea77cbfe39940645c3a), [`83c555a`](https://github.com/thisnick/agent-wechat/commit/83c555add1cea2e299307148356b938d8be600d0)]:
  - @agent-wechat/client-ui@0.16.0

## 4.7.2

### Patch Changes

- [#1248](https://github.com/thisnick/agent-wechat/pull/1248) [`a516043`](https://github.com/thisnick/agent-wechat/commit/a5160439edca5495540eee4447f02890d4186c48) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: center multi-item carousel images in the media lightbox by moving arrow-clearance padding from `react-zoom-pan-pinch`'s `.photo-stage` wrapper to `.photo-viewer-body.has-arrows`.

- [#1254](https://github.com/thisnick/agent-wechat/pull/1254) [`fe8b3e3`](https://github.com/thisnick/agent-wechat/commit/fe8b3e30efd341b67390e199f90ecfedfd9fd326) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: standardize icon/close button geometry (`IconButton`, `CloseButton`) and the outgoing message progress/cancel indicator (`ProgressRing`), fixing off-center and horizontally squished close buttons across pending sends, video views, composer attachments, chips, stickers, and dialogs.

- [#1252](https://github.com/thisnick/agent-wechat/pull/1252) [`18029b6`](https://github.com/thisnick/agent-wechat/commit/18029b697d0bba1773543634af48e91319f664c5) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: migrate the bespoke `<Icon>` SVG path map, onboarding external-link arrows, and sticker reorder arrows onto `lucide-react` while keeping `<Logo>` and the WeChat Moments aperture mark intact.

- [#1253](https://github.com/thisnick/agent-wechat/pull/1253) [`fdba18e`](https://github.com/thisnick/agent-wechat/commit/fdba18ec4cfec655c283a45deefc3ad7c6b0e0b9) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: standardize modal and dialog headers onto a shared `<ModalHeader>` primitive with centered 32x32 close buttons while preserving existing dialog lifecycle, focus management, and accessibility bindings.

- [#1251](https://github.com/thisnick/agent-wechat/pull/1251) [`636d84c`](https://github.com/thisnick/agent-wechat/commit/636d84c699ad66856eafea7e2a4d1f92af5763d7) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: standardize loading spinners onto a shared zero-dependency `<Spinner>` primitive with unified sizing, tones, ARIA status semantics, reduced-motion support, and a single `@keyframes ui-spinner-rotate` animation.

- Updated dependencies [[`a516043`](https://github.com/thisnick/agent-wechat/commit/a5160439edca5495540eee4447f02890d4186c48), [`fe8b3e3`](https://github.com/thisnick/agent-wechat/commit/fe8b3e30efd341b67390e199f90ecfedfd9fd326), [`18029b6`](https://github.com/thisnick/agent-wechat/commit/18029b697d0bba1773543634af48e91319f664c5), [`fdba18e`](https://github.com/thisnick/agent-wechat/commit/fdba18ec4cfec655c283a45deefc3ad7c6b0e0b9), [`636d84c`](https://github.com/thisnick/agent-wechat/commit/636d84c699ad66856eafea7e2a4d1f92af5763d7)]:
  - @agent-wechat/client-ui@0.15.2

## 4.7.1

### Patch Changes

- [#1244](https://github.com/thisnick/agent-wechat/pull/1244) [`70d6a76`](https://github.com/thisnick/agent-wechat/commit/70d6a76ba0f5055e11132869684c92d48427ecc5) Thanks [@thisnick](https://github.com/thisnick)! - Include Simplified Chinese (`zh-CN`) UI translations for Red Packet inspection and opening from #1243.

- Updated dependencies [[`70d6a76`](https://github.com/thisnick/agent-wechat/commit/70d6a76ba0f5055e11132869684c92d48427ecc5)]:
  - @agent-wechat/client-ui@0.15.1

## 4.7.0

### Minor Changes

- [#1241](https://github.com/thisnick/agent-wechat/pull/1241) [`3fc13c0`](https://github.com/thisnick/agent-wechat/commit/3fc13c03240f1b695b7160ae58b481bcd3b2d2b5) Thanks [@thisnick](https://github.com/thisnick)! - Add ordinary WeChat Red Packet inspection and opening across protocol, daemon HTTP API, CLI (`wx`), and desktop/web UI, following the official Linux 4.1.13.26 client (`receivewxhb`, `openwxhb`, and `qrydetailwxhb`, with status persisted to `redEnvelopeTable` in `general.db`):

  - **Protocol & profile**: Add `wechat_protocol::red_packets` (`receive_red_packet`, `open_red_packet`, `query_red_packet_detail`) and `wechat_profile::apply_red_packet_action_update`.
  - **HTTP API & SDK**: Add `GET /v1/accounts/{a}/messages/{id}/red-packet` (`read` scope) and `POST /v1/accounts/{a}/messages/{id}/red-packet/open` (`admin` scope), plus `redPacket()` and `openRedPacket()` on `NativeWeChatClient`.
  - **CLI**: Add `wx messages red-packet show` and `wx messages red-packet open`.
  - **Desktop & web UI**: Make ordinary Red Packet message bubbles interactive with a cover and receipt-details modal (including Open action, refusal/uncertain notices, claim records, and pagination), backed by stateful simulator fixtures.

  Verified live against WeChat Pay servers on Linux for direct one-to-one red packets (`receivewxhb`, `openwxhb`, `qrydetailwxhb`, repeat-open settlement, and `redEnvelopeTable` writeback); group lucky-draw and refusal paths are covered by unit and simulator tests.

### Patch Changes

- Updated dependencies [[`3fc13c0`](https://github.com/thisnick/agent-wechat/commit/3fc13c03240f1b695b7160ae58b481bcd3b2d2b5)]:
  - @agent-wechat/client-ui@0.15.0

## 4.6.2

### Patch Changes

- [#1236](https://github.com/thisnick/agent-wechat/pull/1236) [`055a311`](https://github.com/thisnick/agent-wechat/commit/055a311428ccab916a11a7f02026ca5e3cfec15f) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: right-align chat header action buttons again in 1:1 conversations after the clickable contact header identity button was introduced, and keep the 1:1 header avatar wrapper sized consistently on narrow screens and active call layouts.

- [#1234](https://github.com/thisnick/agent-wechat/pull/1234) [`18d66cb`](https://github.com/thisnick/agent-wechat/commit/18d66cb74cc39f0aeb01c35a430942b14e17ae41) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: keep conversations scrolled to the latest messages when images load and when sending new messages by preloading thumbnail previews before swapping out the loading skeleton, avoiding a brief error flash when cached assets start loading, and mounting each pending attachment as its own scroller item instead of an always-present empty placeholder.

- Updated dependencies [[`055a311`](https://github.com/thisnick/agent-wechat/commit/055a311428ccab916a11a7f02026ca5e3cfec15f), [`18d66cb`](https://github.com/thisnick/agent-wechat/commit/18d66cb74cc39f0aeb01c35a430942b14e17ae41)]:
  - @agent-wechat/client-ui@0.14.3

## 4.6.1

### Patch Changes

- [#1232](https://github.com/thisnick/agent-wechat/pull/1232) [`f42b509`](https://github.com/thisnick/agent-wechat/commit/f42b50935479230b86249eb442c43d653be89196) Thanks [@thisnick](https://github.com/thisnick)! - Improve macOS desktop video streaming playback smoothness, audio/video sync, and cold-start latency across chat, Moments, and Favorites:

  - Replace the desktop custom `wxmedia://` scheme handler with an authenticated loopback HTTP/1.1 streaming proxy (`http://127.0.0.1:<port>/<token>/...`), keeping macOS `WKWebView`/`AVFoundation` on its native streaming HTTP pipeline without 4 MiB slice buffering or custom-scheme atom-walk storms, and cancelling upstream transfers immediately on seek or close.
  - Deduplicate concurrent cold video probes (singleflight) and cache ephemeral `ChannelsTicket` values in memory across sequential Channels resolutions, clearing them on logout or account stop.
  - Pipeline AES-128-ECB CDN (`/download`, `/downloadbig`, `/downloadstorage`, `/downloadstoragev4`) and Mars `cmd = 10005` Moments range reads across up to 4 concurrent slices, and stream direct-HTTPS Moments video ranges via `send_streaming_async`.

- Updated dependencies [[`f42b509`](https://github.com/thisnick/agent-wechat/commit/f42b50935479230b86249eb442c43d653be89196)]:
  - @agent-wechat/client-ui@0.14.2

## 4.6.0

### Patch Changes

- [#1225](https://github.com/thisnick/agent-wechat/pull/1225) [`bc4e6bd`](https://github.com/thisnick/agent-wechat/commit/bc4e6bd994aeb6ff1c51147ef967a375d0091fc6) Thanks [@thisnick](https://github.com/thisnick)! - Stream both Channels and regular (non-Channels) videos on demand over HTTP Range across Chat messages, Moments, and Favorites, with consistent `HEAD`/`GET` metadata and `206 Partial Content` responses for macOS `WKWebView` and range-capable players.

  - `wechat-protocol` adds pure-Rust async byte-range readers: block-aligned AES-128-ECB + PKCS#7 range probing and streaming for chat (`/download`, `/downloadbig`), Favorites (`/downloadstorage`, `/downloadstoragev4`), and WeCom (`tp_media`) videos (`media::CdnRangeProbe`, `media::RangeUnsupported`, `media::CdnClient::{probe_media_range_async, stream_media_range_async, probe_favorite_range_async, stream_favorite_range_async}`, `media::{probe_tp_media_range_async, stream_tp_media_range_async}`), plus prefix-cached ISAAC-64 range probing and streaming for regular Moments videos (`moments::SnsVideoRangeProbe`, `moments::{probe_sns_video_range_cdn, stream_sns_video_range_cdn, probe_sns_video_range_https, stream_sns_video_range_https}`). Download endpoints (`/download*`) now also surface non-zero packed CDN `retcode` values carried inside HTTP 400 replies (such as `-5103017` expiry), leaving upload endpoints unchanged.
  - Unify Channels and regular video range planning across `/v1/accounts/{a}/media/{id}/content`, `/v1/accounts/{a}/moments/{id}/media/{index}/content`, and `/v1/accounts/{a}/favorites/{id}/channels/content` so `HEAD` and `GET` always report the same authoritative length, `Content-Type`, and `ETag`, every satisfiable `Range` request (including open-ended `bytes=0-` and non-faststart EOF `moov` seeks) returns `206 Partial Content`, and non-zero reads inside encrypted 128 KiB prefixes are served from the bounded in-memory decrypted prefix cache.
  - Keep verified cached files served directly from disk, never write unverified partial bytes to official profile paths or the sidecar store during streaming, clear ephemeral probe/prefix caches on logout/stop/disconnect/shutdown, and fall back to a complete verified download when a carrier rejects out-of-order ranges. **Storage behavior note:** unlike earlier releases that downloaded and persisted an uncached video before playback, streaming playback does not write watched videos to `cache/Sns/` or the official/sidecar media cache unless the user explicitly saves them (Download button / `wx` CLI) or a carrier falls back to a full download; unsaved videos re-stream from the CDN on replay and stop playing once the CDN link expires.
  - Update the client UI so Chat regular videos, Chat Channels cards, and Favorites videos stream immediately through `StreamingVideo` without waiting for a full transfer job, while explicit Download actions continue to save complete files cleanly.

- Updated dependencies [[`bc4e6bd`](https://github.com/thisnick/agent-wechat/commit/bc4e6bd994aeb6ff1c51147ef967a375d0091fc6)]:
  - @agent-wechat/client-ui@0.14.1

## 4.5.0

### Minor Changes

- [#1201](https://github.com/thisnick/agent-wechat/pull/1201) [`9bc0f43`](https://github.com/thisnick/agent-wechat/commit/9bc0f43791094afcbd75f7efb5e1d35f76f7953c) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: read Official Account articles inside the app. A shared link to `mp.weixin.qq.com` has a **Read** action under its card, which opens the article in a reader: its title, account, author and publish time, then the body with headings, lists, quotes, code, tables, links and pictures. The daemon fetches the page and returns Markdown, as `wx messages article` does; the app never loads the page itself and shows no HTML from it. **Open original** opens the page in the browser, as the card still does. A removed article, a refusal from WeChat and a signed-out account each say so, with **Try again** where reading again can help. In the desktop app, article pictures load directly over HTTPS from WeChat's image hosts (`mmbiz.qpic.cn`, `mmbiz.qlogo.cn`) without a referrer; pictures on other hosts or that don't load are shown as links. The simulator's `receive_media` control takes `article_link`, `article_link_removed`, `article_link_refused` and `web_link`.

- [#1201](https://github.com/thisnick/agent-wechat/pull/1201) [`ef73d81`](https://github.com/thisnick/agent-wechat/commit/ef73d812e4f3e14091e041e5f1c9d608cbf3409b) Thanks [@thisnick](https://github.com/thisnick)! - Add Favorites media preview/download and rich note editing, Moments Channels video playback with HTTP Range streaming, progressive image loading, unified media downloads, and matching `wx moments` CLI commands.

  - **Favorites media & rich notes (`client-ui`):** Show sidebar thumbnails, photo previews and lightbox, inline video/Sight playback, file downloads, sanitized `WeNoteHtmlFile` rendering, `#1202` rich note creation/editing (`note.blocks`), and clean handling of `image_size_limit` (>25 MB).
  - **Moments Channels & HTTP Range streaming (`wechat-protocol`, `wechat-core`, `wechat-api`, `shared`, `desktop`, `client-ui`):** Stream Moments Channels videos (including videos larger than 512 MiB) and cached Moments videos with HTTP `Range` (`206 Partial Content`), add `POST /v1/accounts/{account}/media-tickets` short-lived stream tickets, add Tauri desktop `wxmedia` Range streaming and streaming save-dialog support for media/Moments paths, and render Moments Channels posts with the shared chat `ChannelsVideoCard` and `ChannelsLiveCard`.
  - **Progressive loading & unified downloads (`client-ui`):** Show shared minimal shimmer/spinner loading indicators, thumbnail-to-full progressive image loading, retryable failed states, and a unified download action across Chat, Favorites, and Moments (including `MediaLightbox` and post overflow `"Download"` / `"Download all"`).
  - **CLI (`wx`):** Add `wx moments notices read`, add `wx moments download <ID>... [--output] [--format zip|dir] [--thumb] [--dry-run]` reusing the shared download bundler and exit codes, and stream `wx moments media` directly to disk (including Channels videos and covers).

- [#1201](https://github.com/thisnick/agent-wechat/pull/1201) [`578ad81`](https://github.com/thisnick/agent-wechat/commit/578ad818f0cde4a7877d526340794c7eb9867cbe) Thanks [@thisnick](https://github.com/thisnick)! - Redesign Contact Details into one shared Option C1 `ContactCard` across 1:1 chats, Contacts, Group Details, OmniSearch, and Friend Requests, with thread-only controls in the 1:1 side panel (compact clickable identity card, Voice/Video, Pin, and Mute) and a clickable 1:1 chat header. Add full `#1071` contact profile metadata (What's Up, Region, Gender, Source, Added), Star and Block controls with inline Block confirmation, an accessible `Chats only` info popover, WeCom contact details (`@Company` wording, custom profile fields with safe links, remark/star/block editing, and a quiet WeCom info popover), Contacts sidebar filter chips (`All`, `Starred`, `WeCom`, `Blocked`) with Starred grouping, contact label assignment, and the Contact Labels workspace at `/{server}/{account}/contacts/labels`.

- [#1201](https://github.com/thisnick/agent-wechat/pull/1201) [`da833be`](https://github.com/thisnick/agent-wechat/commit/da833bef2925171472f98504af65caa8bb4f0ea6) Thanks [@thisnick](https://github.com/thisnick)! - Add the Favorites two-pane workspace (`Chats · Contacts · Favorites`), item detail views, tags management, cloud quota bar, distraction-free new note and text snippet creation, and the chat message `Favorite` action, along with simulator Favorites support and the `isFavoritableMessage` helper in `@agent-wechat/shared`.

- [#1201](https://github.com/thisnick/agent-wechat/pull/1201) [`da833be`](https://github.com/thisnick/agent-wechat/commit/da833bef2925171472f98504af65caa8bb4f0ea6) Thanks [@thisnick](https://github.com/thisnick)! - Add plain-text Favorites note editing with live validation, unchanged and unsaved-changes guards, official conflicting-edit copy navigation, and simulator support.

- [#1201](https://github.com/thisnick/agent-wechat/pull/1201) [`e6dbbfe`](https://github.com/thisnick/agent-wechat/commit/e6dbbfed79b81146b1b391d296fa504fb3b3b8c0) Thanks [@thisnick](https://github.com/thisnick)! - Add Minimized Groups (folded chats) to the desktop and web client UI:

  - Collapsed chats (`folded: true`) are grouped under a single **Minimized Groups** row in the chat list, positioned at the newest folded chat's timestamp below pinned threads, with a quiet muted unread dot and latest preview, and excluded from loud main unread badges.
  - Add the `/{server}/{account}/minimized` drill-in route with a `← Minimized Groups` header, folded conversation list, empty state, and hover/context actions to move chats out of Minimized Groups, unmute, or pin.
  - Add a **Minimize** toggle in Conversation Details below **Mute notifications** (`Pin → Mute → Minimize`), disabling Minimize with an accessible info popover when a chat is unmuted (`fold_requires_mute`) and surfacing `wecom_unpin_rejected` partial outcomes clearly.
  - Accept `contact_mutation` receipts alongside `group_mutation` in thread preference controllers so WeCom pin, mute, and fold updates settle cleanly.

- [#1201](https://github.com/thisnick/agent-wechat/pull/1201) [`35ccc9d`](https://github.com/thisnick/agent-wechat/commit/35ccc9d46dd599240aa76f295c2664dd91683031) Thanks [@thisnick](https://github.com/thisnick)! - Add the Moments workspace: feed, My Album and friend albums, post detail view, likes, threaded comments with idempotency recovery, notifications with cross-device read sync and unread badge, post composer (text, photos, video, link, article, visibility, mentions, advanced payload), Share to Moments from chat and favorites, own-post deletion, and shared media lightbox.

### Patch Changes

- [#1192](https://github.com/thisnick/agent-wechat/pull/1192) [`4c3b866`](https://github.com/thisnick/agent-wechat/commit/4c3b866101eaadd87551a2383a998f80dcd860a8) Thanks [@thisnick](https://github.com/thisnick)! - Add an outgoing dialing / ringback tone (**Soft Ripple**, `AgentWechatSoftDial.wav`) for direct and group conference calls:

  - Generalize the in-app WebAudio call audio player (`CallSoundPlayer`) to play mutually exclusive `"incoming"` and `"dialing"` loops over a single `AudioBufferSourceNode`, preventing any overlap with the incoming ringtone.
  - Play the dialing tone immediately when placing an outgoing direct call or starting a group conference call, and stop it on connect, first remote participant joining a conference, all conference invitees reaching a terminal non-joined state, cancel/hangup, failure/timeout/rejection, disconnect, or ownership loss.
  - Keep `joinConference()` and mid-call `inviteMembers()` silent, respect the call speaker mute control independently of the incoming ringtone mute button, and commit the deterministic generator (`packages/desktop/scripts/generate-dial-tone.mjs`) and reference WAV rendering (`packages/desktop/src-tauri/sounds/AgentWechatSoftDial.wav`, not bundled in installers since playback runs in WebAudio).

- [#1188](https://github.com/thisnick/agent-wechat/pull/1188) [`60b606d`](https://github.com/thisnick/agent-wechat/commit/60b606d5396f7cd416ae0dd7c793991910ad583a) Thanks [@thisnick](https://github.com/thisnick)! - Fix incoming-call OS notification sound and foreground/background ringtone arbitration across macOS, Windows, and Linux:

  - **macOS:** Bundle a 24 s `AgentWechatSoftRingLong.wav` (8 cycles of `AgentWechatSoftRing`) via `tauri.macos.conf.json` so Notification Center plays a sustained ringtone as the sole background audio owner while respecting Focus/Do Not Disturb and System Notification Settings, dynamically check `UNNotificationSettings.soundSetting`, and fix the unbundled dev fallback sound name.
  - **Windows:** Post native WinRT `scenario="incomingCall"` looping toasts (`ms-winsoundevent:Notification.Looping.Call`) with Answer/Decline actions for direct calls, single-play toasts with Open for group conference invitations, `ToastNotifier::Setting()` checks, and programmatic dismissal via `Hide` + `History().RemoveGroupedTagWithId()`.
  - **Linux:** Resolve installed/root sound paths cleanly, send `sound-file`, `sound-name` (`phone-incoming-call`), `category` (`call.incoming`), critical urgency, and Answer/Decline actions when supported, and fall back to in-app WebAudio when the notification daemon does not advertise `sound`.
  - **Cross-platform:** Upgrade group conference call alerts to use the call notification path (bypassing the 3 s message sound throttle and dismissing when invitations clear), eliminate the unfocused T=0 double-ring race with an explicit `pending` / `os` / `silent` / `app` host directive, stop `notifications_context` from clearing call alerts when unfocused, and make the **Notification sound** toggle silence unfocused background call audio as well.

- [#1213](https://github.com/thisnick/agent-wechat/pull/1213) [`2e6a40b`](https://github.com/thisnick/agent-wechat/commit/2e6a40b63057ba32110c2893b10ea695618f9ac3) Thanks [@thisnick](https://github.com/thisnick)! - Keep SQLite WAL locks intact during store admission checks and stop `-shm` read-mark updates from triggering repeated validation copies (`#1209`).

  - Pin admission read descriptors on `control.sqlite` and `control.sqlite-shm` for the lifetime of active SQLite connections on Unix, eliminate `try_clone()` descriptor churn, skip reopening descriptors in `Family::unchanged` and `open_prepared` while connections are open, and release unpinned handles before `connect()` so closing extra descriptors never strips POSIX `fcntl` WAL locks.
  - Compare `-shm` using file identity, length, and the first 100 bytes (`WalIndexHdr` copies and `nBackfill`) instead of hashing the entire `-shm` file past offset 100 or failing on delayed `-shm` timestamp flushes during copy-validation, eliminating false cached-connection evictions and `500 operation_failed` copy loops.

- [#1201](https://github.com/thisnick/agent-wechat/pull/1201) [`24ffb44`](https://github.com/thisnick/agent-wechat/commit/24ffb444550ab614e9725d5637539cbe3ef337e0) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: fix three WeCom (`@openim`) contact and chat bugs:

  - Allow editing remarks on WeCom contacts that have a `privacyVersion` without Moments `privacy` settings, keeping Moments privacy controls hidden and settling remark saves cleanly when contact sync delivers the updated remark.
  - Accept `contact_mutation` operation receipts for WeCom direct-chat pin and mute changes (across `awaiting_contact_sync`, already-applied no-ops, and superseded edits) while keeping strict account, target, action and state validation.
  - Pass `groupId` when searching a WeCom (`@openim`) member from an ordinary `@chatroom` group (including from Conversation details' member list), and show a clear message when a WeCom lookup fails with `wecom_context_required`.

- Updated dependencies [[`9bc0f43`](https://github.com/thisnick/agent-wechat/commit/9bc0f43791094afcbd75f7efb5e1d35f76f7953c), [`4c3b866`](https://github.com/thisnick/agent-wechat/commit/4c3b866101eaadd87551a2383a998f80dcd860a8), [`60b606d`](https://github.com/thisnick/agent-wechat/commit/60b606d5396f7cd416ae0dd7c793991910ad583a), [`ef73d81`](https://github.com/thisnick/agent-wechat/commit/ef73d812e4f3e14091e041e5f1c9d608cbf3409b), [`24ffb44`](https://github.com/thisnick/agent-wechat/commit/24ffb444550ab614e9725d5637539cbe3ef337e0), [`578ad81`](https://github.com/thisnick/agent-wechat/commit/578ad818f0cde4a7877d526340794c7eb9867cbe), [`da833be`](https://github.com/thisnick/agent-wechat/commit/da833bef2925171472f98504af65caa8bb4f0ea6), [`da833be`](https://github.com/thisnick/agent-wechat/commit/da833bef2925171472f98504af65caa8bb4f0ea6), [`58f98b5`](https://github.com/thisnick/agent-wechat/commit/58f98b5a62527482f505f29fc42628b91befdbe4), [`e6dbbfe`](https://github.com/thisnick/agent-wechat/commit/e6dbbfed79b81146b1b391d296fa504fb3b3b8c0), [`35ccc9d`](https://github.com/thisnick/agent-wechat/commit/35ccc9d46dd599240aa76f295c2664dd91683031)]:
  - @agent-wechat/client-ui@0.14.0

## 4.4.0

### Patch Changes

- Updated dependencies []:
  - @agent-wechat/client-ui@0.13.4

## 4.3.0

### Patch Changes

- Updated dependencies []:
  - @agent-wechat/client-ui@0.13.3

## 4.2.0

### Patch Changes

- Updated dependencies []:
  - @agent-wechat/client-ui@0.13.2

## 4.1.0

### Patch Changes

- [#1028](https://github.com/thisnick/agent-wechat/pull/1028) [`eb6d3bb`](https://github.com/thisnick/agent-wechat/commit/eb6d3bb84c38068caf7fae16e9ef2cb1dab84f95) Thanks [@thisnick](https://github.com/thisnick)! - Calls: when FFmpeg can't be started, or its encoder check fails or runs out of time, that result is no longer kept until restart, so the next video call checks again and finds FFmpeg's encoders. Starting FFmpeg also retries for a moment when Linux reports the file busy, which happens right after it is written.

- [#1057](https://github.com/thisnick/agent-wechat/pull/1057) [`ebab764`](https://github.com/thisnick/agent-wechat/commit/ebab764f3a50f1ddf71791909495940fa5889d59) Thanks [@thisnick](https://github.com/thisnick)! - Group settings changes no longer need an `Idempotency-Key`: a group remark, save to Contacts, your display name in a group, mute, pin and clearing the announcement set a value, so repeating one leaves the same result. Any key sent is accepted and ignored. A lost WeChat reply on one of these is reported as a retryable failure instead of `needs_review`. Changes others can see (create, rename, members, leave) still need a key; sending the same request with the same key returns the original operation. This is an intentional breaking change: `GET /v1/accounts/{a}/group-mutations/by-idempotency-key` is removed, along with `groupMutationByKey` in the TypeScript SDK. The app recovers a lost group change by sending it again with the same key. In `wx`, `chats pin`, `chats unpin`, `chats mute`, `chats unmute`, `groups remark`, `groups save-to-contacts`, `groups remove-from-contacts`, `groups my-name` and `groups clear-announcement` no longer take `--idempotency-key`; run the command again to retry.

- Updated dependencies []:
  - @agent-wechat/client-ui@0.13.1

## 4.0.0

### Minor Changes

- [#943](https://github.com/thisnick/agent-wechat/pull/943) [`a490d89`](https://github.com/thisnick/agent-wechat/commit/a490d89469fe3ca6c99021f787453bef4de58009) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: show a forwarded chat history (Combine and Forward) as a card with its title and first lines, and open it in a viewer that lists each forwarded message with its sender and time. Images and videos show their thumbnails and open full size, files offer the usual Download action, links open their address, a nested chat history opens on its own screen with a way back, and other items show a labeled row. Unavailable, expired and failed copies say so plainly. The simulator's `receive_media` control takes `kind: "chat_history"` to deliver one with downloadable item media.

- [#996](https://github.com/thisnick/agent-wechat/pull/996) [`576aa67`](https://github.com/thisnick/agent-wechat/commit/576aa67250c5cf83b3cb7c46eafd6d607350aba5) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: show a Group Note (接龙) as a text bubble with its entry count below, and a shared Channels account as a contact card with its verified mark and a "Channels contact card" footer, without an add-contact action. Chat-list and quote previews read "[Group Note] title" and "[Channels contact card] name".

- [#997](https://github.com/thisnick/agent-wechat/pull/997) [`5b998a2`](https://github.com/thisnick/agent-wechat/commit/5b998a20b587814445cb14eb04e0dbf1bd53a478) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: add your entry to a Group Note from the "Join" link under it, in a dialog that shows the newest copy of the note, and start one from the "Group Note" button in a group's composer.

- [#921](https://github.com/thisnick/agent-wechat/pull/921) [`a0095b4`](https://github.com/thisnick/agent-wechat/commit/a0095b45b84fbc5ffc1efbc921690a1876cb81b5) Thanks [@thisnick](https://github.com/thisnick)! - Add multi-select message download across the native daemon, HTTP API, `wx` CLI, shared SDK, Tauri desktop app, and client UI.

  - Daemon & HTTP API: add ephemeral `/v1/accounts/{account}/downloads/preview`, `/downloads`, `/downloads/{id}`, and `/downloads/{id}/content` routes (with `capabilities.messageDownload: true`) that keep zero state in `control.sqlite`, default to `original` quality with automatic fallback to the best available copy, stream single-item selections as raw files, and stream multi-item selections as ZIP archives (`messages.txt`, `manifest.json`, and numbered media files) in constant memory.
  - CLI: add `wx messages download` (`--dry-run`, `--standard`, `--cached-only`, `--format zip|dir`, `--output`, `--detach`, `--wait`) and `wx messages downloads <get|save|cancel>`.
  - Desktop & Client UI: generalize multi-select to allow selecting downloadable messages including voice notes and WeCom cards, add a Download button and Preview/Progress dialog (showing estimated or unknown sizes, original-file toggle ON by default, and automatic fallback notices), and stream ready downloads directly from the desktop hub to disk without buffering bytes in WebView memory.

- [#1000](https://github.com/thisnick/agent-wechat/pull/1000) [`68b0890`](https://github.com/thisnick/agent-wechat/commit/68b0890f32403141e423e37f7f9831cbe83eb515) Thanks [@thisnick](https://github.com/thisnick)! - Pats (拍一拍) are received, shown, sent and recalled. A received pat, in a direct chat or a group, is stored the way the official client stores it, as a type 49 subtype 62 line, and no longer skipped. Reads give its sentence filled in with current names and a `summary` of kind `pat` (`fromId`, `pattedId`, `targetsSelf`, `template`, `suffix`); a group pat has no `senderId`. A pat never counts as unread and raises no desktop notification. Send one with `POST /sends` `{"kind": "pat", "threadId", "userId", "referenceMessageId"?}` or `wx messages send CHAT --pat USER [--pat-message MESSAGE]`; your own pat is stored from WeChat's reply. Recall your own pat within 120 seconds with the usual recall route. A recalled pat's row is deleted, as in the official client, and its `message.recalled` event says `removed: true`. The desktop app shows pats as centred grey lines, with "Pat" on a member's avatar menu and "Recall" on your own pat for two minutes. OpenClaw keeps pats in history but never starts a turn for one.

- [#994](https://github.com/thisnick/agent-wechat/pull/994) [`c1ff5f0`](https://github.com/thisnick/agent-wechat/commit/c1ff5f0272e36335ebc16d405b81e5e86d9cc5db) Thanks [@thisnick](https://github.com/thisnick)! - A received file now replaces its upload notice in place, as the official client does, instead of showing as a second message. While the sender uploads, the notice reads `[File uploading] name` with `summary.size`, the chat list shows `[File] name`, and asking for its attachment returns `file_upload_pending` (409). When the file arrives, the same message ID becomes the file, the chat keeps its place and unread count, and the daemon emits `message.updated` with `change: "file_upload_completed"`. A notice whose file arrived first, or in the same sync, or that is delivered again after its file, is dropped; when the file was already saved or was recalled first, the notice is deleted and announced with `change: "file_upload_removed"`; a file that names a message that isn't a notice is skipped with its raw bytes kept; a recall aimed at the replaced notice within 300 seconds reaches the file. Only new messages are reconciled: notices already saved stay as they are.

  The client shows a file still uploading as a file card marked "Uploading…" with no actions, which turns into the normal file card. `wx messages list` prints the notice's size. OpenClaw never starts a turn for the notice and takes in the completed file as one incoming file.

  `wechat-profile` gains `apply_file_upload_completion` with `FileUploadCompletion`, which overwrites an upload-notice row with its file, and `apply_file_upload_notice_removal`.

### Patch Changes

- [#952](https://github.com/thisnick/agent-wechat/pull/952) [`a4f8890`](https://github.com/thisnick/agent-wechat/commit/a4f8890025885e4cd0bef8d7b2f80cd21bcc855c) Thanks [@thisnick](https://github.com/thisnick)! - Fix a call that ends as soon as it is placed, for example when the other side declines at once, sometimes reporting `uncertain` before `ended`. The client shows `uncertain` as a call whose outcome is unknown.

- [#980](https://github.com/thisnick/agent-wechat/pull/980) [`75b52d4`](https://github.com/thisnick/agent-wechat/commit/75b52d40a24bb4c2c5c1d529d00d2199c817d655) Thanks [@thisnick](https://github.com/thisnick)! - Ring for as long as the official WeChat clients do, and end an unanswered call the way they do (#969). An incoming direct call now stays answerable for 58 seconds from when it arrives (a conference invitation for 45), instead of 30 seconds from when it was sent, and an invitation sent more than 60 seconds ago is ignored. When nobody answers in time, the daemon now tells WeChat that it stopped ringing, as the official clients do, instead of dropping the call silently. An outgoing call that nobody answers within 60 seconds is now cancelled as unanswered rather than as hung up, and those 60 seconds now count from when the Invite is submitted, as in the official clients, instead of from WeChat's reply to it.

- [#901](https://github.com/thisnick/agent-wechat/pull/901) [`2d013c9`](https://github.com/thisnick/agent-wechat/commit/2d013c9714de9324d208178e29c2dd37ae180f3d) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: let clicking the other person's avatar on incoming direct-message bubbles open their contact card, matching group chat avatar behavior (excluding system threads such as `filehelper` and own outgoing messages).

- [#1004](https://github.com/thisnick/agent-wechat/pull/1004) [`aba33f7`](https://github.com/thisnick/agent-wechat/commit/aba33f7c4534813d78181cad9c2229db22c1bff3) Thanks [@thisnick](https://github.com/thisnick)! - Start-up recovery, hourly clean-up and media listings no longer take the local database's write lock when they have nothing to change (#988). Recovering interrupted sends, media jobs and calls, retrying held sync batches, removing a saved note and each step of sidecar retention now check for matching rows first, and listing media refreshes an attachment's idle clock only when it is a day old. The received-media worker no longer takes the account lock every second: it first checks, without the lock, that an automatic download is queued and that the account is connected and can start transfers, so an idle or disconnected account's worker takes no lock.

- [#981](https://github.com/thisnick/agent-wechat/pull/981) [`345db4a`](https://github.com/thisnick/agent-wechat/commit/345db4a230b7a11b079c6e316c2fa3b82a18ae6a) Thanks [@thisnick](https://github.com/thisnick)! - An idle signed-in account reads its local database less often (#979). Each pass of the account's worker no longer looks up the account in the registry once more before every sidecar read, the daemon keeps a copy of its registered accounts in memory and checks or looks up an account there instead of querying the registry, a sidecar connection already in use is not asked for its schema version again on every read, and one check of the saved login against the profile reads the login, the profile's location and the key file once each: an idle pass now runs 43 database statements instead of 217. Accounts added to or removed from `registry.sqlite` by hand while the daemon runs are not seen until it restarts; editing that file while the daemon runs is not supported.

- [#981](https://github.com/thisnick/agent-wechat/pull/981) [`a0c81b2`](https://github.com/thisnick/agent-wechat/commit/a0c81b2365dca5dfe4d67d781d6a6f776f5b939f) Thanks [@thisnick](https://github.com/thisnick)! - Receiving messages writes to the local database less often (#979). A received text's event and the record that it was applied are now saved together, a batch's live or catch-up label is saved with the batch, and the mark that catch-up has finished is not saved again once set: one received text now takes 7 write transactions instead of 10, and 10 texts 25 instead of 37. Saving the batch label with the batch also means a batch whose label could not be saved after it was staged (for example when the daemon stopped in between) is no longer treated as catch-up when it is applied after a restart.

- [#911](https://github.com/thisnick/agent-wechat/pull/911) [`e7c74cf`](https://github.com/thisnick/agent-wechat/commit/e7c74cff9868ab7d7f742c867e22a9aac4a11bb1) Thanks [@thisnick](https://github.com/thisnick)! - Fix combine-and-forward (`49/19`) record serialization when forwarding Channels posts or other CDATA-bearing messages, and migrate outgoing/profile XML builders to `quick-xml::Writer`.

  - Encode `<recorditem>` in `wechat-protocol::forward::combine_record_xml` as XML-escaped PCDATA instead of CDATA, and re-serialize preserved child fragments (`<finderFeed>`, `<finderLive>`, `<emojiitem>`, `<appbranditem>`, `<weappinfo>`, `<musicShareItem>`) and nested `<recordinfo>` subtrees without inner CDATA sections so WeChat's server no longer re-indents split CDATA joins and truncates Channels cards or subsequent messages.
  - Migrate hand-rolled XML builders across `wechat-protocol` (`forward`, `quote_send`, `media_send`, `contact_card`), `wechat-core` (`quote_send`, `mention_send`, `sticker_send`, `payments`, `forwards`, `big_xml`), and `wechat-profile` (`recalls`) to `quick-xml::Writer`.

- [#1018](https://github.com/thisnick/agent-wechat/pull/1018) [`d4087f7`](https://github.com/thisnick/agent-wechat/commit/d4087f739147c2667f76411acc8b6d57d4954cfa) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: the ⋯ menu on a message no longer has a Download item, which was easy to confuse with the Download button on an image and made little sense on a text message. To download messages, choose Select messages and then Download.

- [#1012](https://github.com/thisnick/agent-wechat/pull/1012) [`cdb9389`](https://github.com/thisnick/agent-wechat/commit/cdb938983ebb40269b870f20c27032ad5c044e71) Thanks [@thisnick](https://github.com/thisnick)! - Publish the applications that 4.0.0-beta.1 didn't ship. A desktop release check failed on Linux ARM64, so only the Rust libraries were published at 4.0.0-beta.1. This release includes all of 4.0.0-beta.1's changes; see that version's changelog entries.

- Updated dependencies [[`a490d89`](https://github.com/thisnick/agent-wechat/commit/a490d89469fe3ca6c99021f787453bef4de58009), [`2d013c9`](https://github.com/thisnick/agent-wechat/commit/2d013c9714de9324d208178e29c2dd37ae180f3d), [`576aa67`](https://github.com/thisnick/agent-wechat/commit/576aa67250c5cf83b3cb7c46eafd6d607350aba5), [`5b998a2`](https://github.com/thisnick/agent-wechat/commit/5b998a20b587814445cb14eb04e0dbf1bd53a478), [`d4087f7`](https://github.com/thisnick/agent-wechat/commit/d4087f739147c2667f76411acc8b6d57d4954cfa), [`a0095b4`](https://github.com/thisnick/agent-wechat/commit/a0095b45b84fbc5ffc1efbc921690a1876cb81b5), [`874ee2a`](https://github.com/thisnick/agent-wechat/commit/874ee2a5391b6ee59adea9280dfcf92c29cf6589), [`68b0890`](https://github.com/thisnick/agent-wechat/commit/68b0890f32403141e423e37f7f9831cbe83eb515), [`c1ff5f0`](https://github.com/thisnick/agent-wechat/commit/c1ff5f0272e36335ebc16d405b81e5e86d9cc5db)]:
  - @agent-wechat/client-ui@0.13.0

## 4.0.0-beta.2

### Patch Changes

- [#1012](https://github.com/thisnick/agent-wechat/pull/1012) [`cdb9389`](https://github.com/thisnick/agent-wechat/commit/cdb938983ebb40269b870f20c27032ad5c044e71) Thanks [@thisnick](https://github.com/thisnick)! - Publish the applications that 4.0.0-beta.1 didn't ship. A desktop release check failed on Linux ARM64, so only the Rust libraries were published at 4.0.0-beta.1. This release includes all of 4.0.0-beta.1's changes; see that version's changelog entries.

## 4.0.0-beta.1

### Minor Changes

- [#996](https://github.com/thisnick/agent-wechat/pull/996) [`576aa67`](https://github.com/thisnick/agent-wechat/commit/576aa67250c5cf83b3cb7c46eafd6d607350aba5) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: show a Group Note (接龙) as a text bubble with its entry count below, and a shared Channels account as a contact card with its verified mark and a "Channels contact card" footer, without an add-contact action. Chat-list and quote previews read "[Group Note] title" and "[Channels contact card] name".

- [#997](https://github.com/thisnick/agent-wechat/pull/997) [`5b998a2`](https://github.com/thisnick/agent-wechat/commit/5b998a20b587814445cb14eb04e0dbf1bd53a478) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: add your entry to a Group Note from the "Join" link under it, in a dialog that shows the newest copy of the note, and start one from the "Group Note" button in a group's composer.

- [#1000](https://github.com/thisnick/agent-wechat/pull/1000) [`68b0890`](https://github.com/thisnick/agent-wechat/commit/68b0890f32403141e423e37f7f9831cbe83eb515) Thanks [@thisnick](https://github.com/thisnick)! - Pats (拍一拍) are received, shown, sent and recalled. A received pat, in a direct chat or a group, is stored the way the official client stores it, as a type 49 subtype 62 line, and no longer skipped. Reads give its sentence filled in with current names and a `summary` of kind `pat` (`fromId`, `pattedId`, `targetsSelf`, `template`, `suffix`); a group pat has no `senderId`. A pat never counts as unread and raises no desktop notification. Send one with `POST /sends` `{"kind": "pat", "threadId", "userId", "referenceMessageId"?}` or `wx messages send CHAT --pat USER [--pat-message MESSAGE]`; your own pat is stored from WeChat's reply. Recall your own pat within 120 seconds with the usual recall route. A recalled pat's row is deleted, as in the official client, and its `message.recalled` event says `removed: true`. The desktop app shows pats as centred grey lines, with "Pat" on a member's avatar menu and "Recall" on your own pat for two minutes. OpenClaw keeps pats in history but never starts a turn for one.

- [#994](https://github.com/thisnick/agent-wechat/pull/994) [`c1ff5f0`](https://github.com/thisnick/agent-wechat/commit/c1ff5f0272e36335ebc16d405b81e5e86d9cc5db) Thanks [@thisnick](https://github.com/thisnick)! - A received file now replaces its upload notice in place, as the official client does, instead of showing as a second message. While the sender uploads, the notice reads `[File uploading] name` with `summary.size`, the chat list shows `[File] name`, and asking for its attachment returns `file_upload_pending` (409). When the file arrives, the same message ID becomes the file, the chat keeps its place and unread count, and the daemon emits `message.updated` with `change: "file_upload_completed"`. A notice whose file arrived first, or in the same sync, or that is delivered again after its file, is dropped; when the file was already saved or was recalled first, the notice is deleted and announced with `change: "file_upload_removed"`; a file that names a message that isn't a notice is skipped with its raw bytes kept; a recall aimed at the replaced notice within 300 seconds reaches the file. Only new messages are reconciled: notices already saved stay as they are.

  The client shows a file still uploading as a file card marked "Uploading…" with no actions, which turns into the normal file card. `wx messages list` prints the notice's size. OpenClaw never starts a turn for the notice and takes in the completed file as one incoming file.

  `wechat-profile` gains `apply_file_upload_completion` with `FileUploadCompletion`, which overwrites an upload-notice row with its file, and `apply_file_upload_notice_removal`.

### Patch Changes

- [#1004](https://github.com/thisnick/agent-wechat/pull/1004) [`aba33f7`](https://github.com/thisnick/agent-wechat/commit/aba33f7c4534813d78181cad9c2229db22c1bff3) Thanks [@thisnick](https://github.com/thisnick)! - Start-up recovery, hourly clean-up and media listings no longer take the local database's write lock when they have nothing to change (#988). Recovering interrupted sends, media jobs and calls, retrying held sync batches, removing a saved note and each step of sidecar retention now check for matching rows first, and listing media refreshes an attachment's idle clock only when it is a day old. The received-media worker no longer takes the account lock every second: it first checks, without the lock, that an automatic download is queued and that the account is connected and can start transfers, so an idle or disconnected account's worker takes no lock.

- Updated dependencies [[`576aa67`](https://github.com/thisnick/agent-wechat/commit/576aa67250c5cf83b3cb7c46eafd6d607350aba5), [`5b998a2`](https://github.com/thisnick/agent-wechat/commit/5b998a20b587814445cb14eb04e0dbf1bd53a478), [`68b0890`](https://github.com/thisnick/agent-wechat/commit/68b0890f32403141e423e37f7f9831cbe83eb515), [`c1ff5f0`](https://github.com/thisnick/agent-wechat/commit/c1ff5f0272e36335ebc16d405b81e5e86d9cc5db)]:
  - @agent-wechat/client-ui@0.13.0-beta.1

## 4.0.0-beta.0

### Minor Changes

- [#943](https://github.com/thisnick/agent-wechat/pull/943) [`a490d89`](https://github.com/thisnick/agent-wechat/commit/a490d89469fe3ca6c99021f787453bef4de58009) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: show a forwarded chat history (Combine and Forward) as a card with its title and first lines, and open it in a viewer that lists each forwarded message with its sender and time. Images and videos show their thumbnails and open full size, files offer the usual Download action, links open their address, a nested chat history opens on its own screen with a way back, and other items show a labeled row. Unavailable, expired and failed copies say so plainly. The simulator's `receive_media` control takes `kind: "chat_history"` to deliver one with downloadable item media.

- [#921](https://github.com/thisnick/agent-wechat/pull/921) [`a0095b4`](https://github.com/thisnick/agent-wechat/commit/a0095b45b84fbc5ffc1efbc921690a1876cb81b5) Thanks [@thisnick](https://github.com/thisnick)! - Add multi-select message download across the native daemon, HTTP API, `wx` CLI, shared SDK, Tauri desktop app, and client UI.

  - Daemon & HTTP API: add ephemeral `/v1/accounts/{account}/downloads/preview`, `/downloads`, `/downloads/{id}`, and `/downloads/{id}/content` routes (with `capabilities.messageDownload: true`) that keep zero state in `control.sqlite`, default to `original` quality with automatic fallback to the best available copy, stream single-item selections as raw files, and stream multi-item selections as ZIP archives (`messages.txt`, `manifest.json`, and numbered media files) in constant memory.
  - CLI: add `wx messages download` (`--dry-run`, `--standard`, `--cached-only`, `--format zip|dir`, `--output`, `--detach`, `--wait`) and `wx messages downloads <get|save|cancel>`.
  - Desktop & Client UI: generalize multi-select to allow selecting downloadable messages including voice notes and WeCom cards, add a Download button and Preview/Progress dialog (showing estimated or unknown sizes, original-file toggle ON by default, and automatic fallback notices), and stream ready downloads directly from the desktop hub to disk without buffering bytes in WebView memory.

### Patch Changes

- [#952](https://github.com/thisnick/agent-wechat/pull/952) [`a4f8890`](https://github.com/thisnick/agent-wechat/commit/a4f8890025885e4cd0bef8d7b2f80cd21bcc855c) Thanks [@thisnick](https://github.com/thisnick)! - Fix a call that ends as soon as it is placed, for example when the other side declines at once, sometimes reporting `uncertain` before `ended`. The client shows `uncertain` as a call whose outcome is unknown.

- [#980](https://github.com/thisnick/agent-wechat/pull/980) [`75b52d4`](https://github.com/thisnick/agent-wechat/commit/75b52d40a24bb4c2c5c1d529d00d2199c817d655) Thanks [@thisnick](https://github.com/thisnick)! - Ring for as long as the official WeChat clients do, and end an unanswered call the way they do (#969). An incoming direct call now stays answerable for 58 seconds from when it arrives (a conference invitation for 45), instead of 30 seconds from when it was sent, and an invitation sent more than 60 seconds ago is ignored. When nobody answers in time, the daemon now tells WeChat that it stopped ringing, as the official clients do, instead of dropping the call silently. An outgoing call that nobody answers within 60 seconds is now cancelled as unanswered rather than as hung up, and those 60 seconds now count from when the Invite is submitted, as in the official clients, instead of from WeChat's reply to it.

- [#901](https://github.com/thisnick/agent-wechat/pull/901) [`2d013c9`](https://github.com/thisnick/agent-wechat/commit/2d013c9714de9324d208178e29c2dd37ae180f3d) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: let clicking the other person's avatar on incoming direct-message bubbles open their contact card, matching group chat avatar behavior (excluding system threads such as `filehelper` and own outgoing messages).

- [#981](https://github.com/thisnick/agent-wechat/pull/981) [`345db4a`](https://github.com/thisnick/agent-wechat/commit/345db4a230b7a11b079c6e316c2fa3b82a18ae6a) Thanks [@thisnick](https://github.com/thisnick)! - An idle signed-in account reads its local database less often (#979). Each pass of the account's worker no longer looks up the account in the registry once more before every sidecar read, the daemon keeps a copy of its registered accounts in memory and checks or looks up an account there instead of querying the registry, a sidecar connection already in use is not asked for its schema version again on every read, and one check of the saved login against the profile reads the login, the profile's location and the key file once each: an idle pass now runs 43 database statements instead of 217. Accounts added to or removed from `registry.sqlite` by hand while the daemon runs are not seen until it restarts; editing that file while the daemon runs is not supported.

- [#981](https://github.com/thisnick/agent-wechat/pull/981) [`a0c81b2`](https://github.com/thisnick/agent-wechat/commit/a0c81b2365dca5dfe4d67d781d6a6f776f5b939f) Thanks [@thisnick](https://github.com/thisnick)! - Receiving messages writes to the local database less often (#979). A received text's event and the record that it was applied are now saved together, a batch's live or catch-up label is saved with the batch, and the mark that catch-up has finished is not saved again once set: one received text now takes 7 write transactions instead of 10, and 10 texts 25 instead of 37. Saving the batch label with the batch also means a batch whose label could not be saved after it was staged (for example when the daemon stopped in between) is no longer treated as catch-up when it is applied after a restart.

- [#911](https://github.com/thisnick/agent-wechat/pull/911) [`e7c74cf`](https://github.com/thisnick/agent-wechat/commit/e7c74cff9868ab7d7f742c867e22a9aac4a11bb1) Thanks [@thisnick](https://github.com/thisnick)! - Fix combine-and-forward (`49/19`) record serialization when forwarding Channels posts or other CDATA-bearing messages, and migrate outgoing/profile XML builders to `quick-xml::Writer`.

  - Encode `<recorditem>` in `wechat-protocol::forward::combine_record_xml` as XML-escaped PCDATA instead of CDATA, and re-serialize preserved child fragments (`<finderFeed>`, `<finderLive>`, `<emojiitem>`, `<appbranditem>`, `<weappinfo>`, `<musicShareItem>`) and nested `<recordinfo>` subtrees without inner CDATA sections so WeChat's server no longer re-indents split CDATA joins and truncates Channels cards or subsequent messages.
  - Migrate hand-rolled XML builders across `wechat-protocol` (`forward`, `quote_send`, `media_send`, `contact_card`), `wechat-core` (`quote_send`, `mention_send`, `sticker_send`, `payments`, `forwards`, `big_xml`), and `wechat-profile` (`recalls`) to `quick-xml::Writer`.

- Updated dependencies [[`a490d89`](https://github.com/thisnick/agent-wechat/commit/a490d89469fe3ca6c99021f787453bef4de58009), [`2d013c9`](https://github.com/thisnick/agent-wechat/commit/2d013c9714de9324d208178e29c2dd37ae180f3d), [`a0095b4`](https://github.com/thisnick/agent-wechat/commit/a0095b45b84fbc5ffc1efbc921690a1876cb81b5)]:
  - @agent-wechat/client-ui@0.13.0-beta.0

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

- [#887](https://github.com/thisnick/agent-wechat/pull/887) [`01eca58`](https://github.com/thisnick/agent-wechat/commit/01eca58a594628858055a336c68efdd2f4bff6fe) Thanks [@thisnick](https://github.com/thisnick)! - - OpenClaw: deliver incoming contact cards (types `42`, `66`, and `67`) to the agent and group chat history with their display-safe card details (WeChat ID, username, verification, organization, certification info, and region), keep custody rechecks stable across per-read `recipientRef` rotation, and align `49/40` forwarded chat-history stub read-receipt and history tool handling with `49/19`.

  - Client UI: let clicking another member's avatar in a group chat open their contact card directly (resolving uncached group member metadata when needed), and fix contact card message avatars being vertically clipped by the outer message avatar margin rule.

- [#889](https://github.com/thisnick/agent-wechat/pull/889) [`36a365d`](https://github.com/thisnick/agent-wechat/commit/36a365d72db9091a6bf53d3f16d26400fa9627ec) Thanks [@thisnick](https://github.com/thisnick)! - Fix Windows startup and runtime failures when running elevated (for example via "Run as administrator" or under the built-in local Administrator account), where SQLite created `-wal`/`-shm` companion files owned by `BUILTIN\Administrators` and failed strict privacy checks (`database family must be private and stable`).

  - Set the Windows process token default owner (`TokenOwner`) to the current user (`TokenUser`) in `wx`, the desktop app, and `wechat-store` so newly created SQLite companions and helper directories are owned by the current user from creation.
  - Restore ownership back to the current user on startup when existing SQLite `-wal`/`-shm`/`-journal` companions are owned by `BUILTIN\Administrators` with a strictly private user-only ACL (`SYSTEM` + current user, no other allowed principals), without modifying database bytes or relaxing ACL checks.
  - Update `wx daemon doctor` to report elevated Windows tokens, identify `BUILTIN\Administrators`-owned SQLite companions distinctly, classify Windows `os error 5` / access-denied errors, and show Windows ownership guidance instead of Unix `chmod` commands.

- Updated dependencies [[`01eca58`](https://github.com/thisnick/agent-wechat/commit/01eca58a594628858055a336c68efdd2f4bff6fe), [`6079662`](https://github.com/thisnick/agent-wechat/commit/60796628588e7c9a96d868caf94791d6faf843ac)]:
  - @agent-wechat/client-ui@0.12.0

## 3.9.0

### Patch Changes

- [#871](https://github.com/thisnick/agent-wechat/pull/871) [`abcabc7`](https://github.com/thisnick/agent-wechat/commit/abcabc7711790ea1e9d0ebd2f872050251e16e26) Thanks [@thisnick](https://github.com/thisnick)! - Add native WeChat contact card (`Type = 42`, plus incoming `42`/`66`/`67` projection) sending, receiving, and UI interactions (#806):

  - Support projecting incoming and outgoing contact cards in the official profile, resolving `contactId` (`"self"`, `wxid_*`, `gh_*`) via `POST /v1/accounts/{account}/sends` (`kind: "contact_card"`), and serving card avatars via `GET /v1/accounts/{account}/messages/{id}/card-avatar`.
  - Add `wx messages send --contact-card <CONTACT_ID>` CLI flag.
  - Add clickable contact cards, card detail inspection (including adding unsaved personal cards via `scene = 17`), a composer contact card picker, and a Share card destination dialog in the client UI.
  - Add the dedicated `wechat_send_contact_card` tool to the OpenClaw plugin (`"self"` in any permitted chat; other contacts restricted to owner invocations).

- [#874](https://github.com/thisnick/agent-wechat/pull/874) [`d7fef16`](https://github.com/thisnick/agent-wechat/commit/d7fef16e3ac5db084d0e00bac62f90e2ae20fc75) Thanks [@thisnick](https://github.com/thisnick)! - List only eligible saved contacts in the group add-member and new-chat pickers, and let clicking any other member in group details open their shared contact card.

- [#869](https://github.com/thisnick/agent-wechat/pull/869) [`cd3af77`](https://github.com/thisnick/agent-wechat/commit/cd3af77f74333b7a9ac7b2ab49f3df16a5d0b755) Thanks [@thisnick](https://github.com/thisnick)! - Speed up large CDN file transfers and harden CDN retries: pipeline up to four concurrent block requests during async multiphase uploads (`uploadblock`) and up to four concurrent range requests during async multi-range downloads (`/downloadbig`, `/download`, `/downloadstorage`), force a fresh TCP connection (`Connection: close`) on CDN retries and endpoint failovers, deprioritize failed CDN IPs for 120 seconds, and add a fifth transport retry attempt (#868).

- [#883](https://github.com/thisnick/agent-wechat/pull/883) [`c92a7b0`](https://github.com/thisnick/agent-wechat/commit/c92a7b05ac70bf23ce0145fd8acacfd0b1fb5312) Thanks [@thisnick](https://github.com/thisnick)! - Add unified single-message and batch message forwarding (`separate` one-by-one and `combine` 49/19 chat-history records, plus optional trailing note):

  - Add native protocol support for static location forwarding (`Type = 48` over CGI `522`), preserved app-message forwarding and combine-and-forward (`49/19`) record building over CGI `222`, and official-profile echo reconciliation.
  - Add sidecar `message_forwards` storage (`V016__message_forwards.sql`) integrated into retention and operation recovery, exposed via `POST /v1/accounts/{account}/forwards` and `GET /v1/accounts/{account}/forwards/by-idempotency-key` (`NativeOperation`, `kind: "message_forward"`), reusing `/operations/{id}` for polling and cancellation.
  - Add `wx messages forward <TO_CHAT> <MESSAGE_ID>...` CLI command and `NativeWeChatClient.forwardMessages` / `forwardByKey` SDK methods.
  - Add the `wechat_forward` OpenClaw tool (batch `combine` by default, owner-gated with destination policy checks for cross-chat forwarding).
  - Add single-message hover Forward, multi-select batch forwarding (one-by-one and combine-and-forward with combinability checks), and `ForwardMessagesDialog` (destination picker, mode toggle, title override, trailing note, durable idempotency custody).

- Updated dependencies [[`abcabc7`](https://github.com/thisnick/agent-wechat/commit/abcabc7711790ea1e9d0ebd2f872050251e16e26), [`d7fef16`](https://github.com/thisnick/agent-wechat/commit/d7fef16e3ac5db084d0e00bac62f90e2ae20fc75), [`c92a7b0`](https://github.com/thisnick/agent-wechat/commit/c92a7b05ac70bf23ce0145fd8acacfd0b1fb5312)]:
  - @agent-wechat/client-ui@0.11.0

## 3.8.0

### Minor Changes

- [#850](https://github.com/thisnick/agent-wechat/pull/850) [`fde0b29`](https://github.com/thisnick/agent-wechat/commit/fde0b29e0a28ddd92d99a5beaf2d79305a4fdbc7) Thanks [@HypoxanthineOvO](https://github.com/HypoxanthineOvO)! - Accept sticker downloads from Tencent CDN domain suffixes (`*.qpic.cn`, `*.tc.qq.com`, `*.tc.qq.com.cn`, `*.wechat.com`), send verified PNG, JPEG, GIF and WXGF stickers (including Saved WXGF alternates under their canonical Saved MD5) using their native format codes without requiring FFmpeg for inspection, and decode official store packs whose `.gif` entries carry PNG/JPEG bytes or whose `.wxgf` entries write back to the profile.

- [#863](https://github.com/thisnick/agent-wechat/pull/863) [`40c6e43`](https://github.com/thisnick/agent-wechat/commit/40c6e4340ff393b7cc8073f32fdea9a814a17955) Thanks [@thisnick](https://github.com/thisnick)! - Calls: support lip-synced synthetic audio/video and video interruption without toggling the camera off.

  - Negotiate call protocol version 4 alongside version 3 (`supportedProtocolVersions: [3, 4]`) so older clients and daemons stay compatible both ways.
  - Add opt-in `mediaSync: "shared_clock"` (with optional `maxSyncSkewMs`, default 400 ms, cap 1000 ms) on `media.attach` plus `timestampMicros` support on outgoing PCM so the daemon aligns bursted or skewed synthetic audio and video onto the wire together while keeping live calls unpaced with zero added delay.
  - Add `call.clear_video` and `wx calls session clear-video` to drop queued outgoing video immediately without turning the camera off for the other party, restarting cleanly on a keyframe with parameter sets.
  - Fix gradual outgoing audio drift (~1.9 ms/s) on multi-minute calls by pacing `CallService` audio output on a fixed cadence grid and keeping direct-call audio RTP timestamps advancing across underruns.

### Patch Changes

- [#859](https://github.com/thisnick/agent-wechat/pull/859) [`477e352`](https://github.com/thisnick/agent-wechat/commit/477e3522b5b3b913eb21db55ecccba75f0ad0734) Thanks [@thisnick](https://github.com/thisnick)! - Replace the fixed-size video call popup with a full-app call stage that resizes with the window. Add a resizable Split Chat mode that shows the real conversation beside the video stage (or stacked vertically on narrow screens), an upgraded Pop out mode with corner snapping, resizing, aspect-aware portrait/landscape framing, and a context-aware return chip when browsing other chats, plus ambient portrait framing and zero-flicker Fullscreen.

- [#855](https://github.com/thisnick/agent-wechat/pull/855) [`ddb008d`](https://github.com/thisnick/agent-wechat/commit/ddb008dc4c08146463ff9730634eb58d3a433830) Thanks [@thisnick](https://github.com/thisnick)! - Fix Saved sticker sync (`scope=saved` / `scope=all`) failing on multi-page lists when the service paginates using an opaque continuation token without a numeric index, and report specific Saved/pack/profile failure codes and safe diagnostics on media jobs instead of collapsing them to `media_processing_failed` (#813).

- [#852](https://github.com/thisnick/agent-wechat/pull/852) [`8e7e946`](https://github.com/thisnick/agent-wechat/commit/8e7e9465da9e36ab85269d12c7ba0697ef372e6b) Thanks [@thisnick](https://github.com/thisnick)! - Calls: send video with less delay. Frames used to wait for the frames after them in several places; now each one is sent as soon as it is encoded. Measured from camera to encoder output, this takes about 370 ms off the desktop app and 170 to 200 ms off `wx calls`. Video the daemon converts takes about 200 ms less, and received video it converts to JPEG about 65 ms less. On macOS, hardware encoding now calls VideoToolbox directly instead of through FFmpeg, which takes another 0.2 s off.

- Updated dependencies [[`477e352`](https://github.com/thisnick/agent-wechat/commit/477e3522b5b3b913eb21db55ecccba75f0ad0734)]:
  - @agent-wechat/client-ui@0.10.0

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

### Minor Changes

- [#823](https://github.com/thisnick/agent-wechat/pull/823) [`7e67599`](https://github.com/thisnick/agent-wechat/commit/7e6759949e4df6b51f59788a1577e2aec3bf39fd) Thanks [@thisnick](https://github.com/thisnick)! - Messages being sent look like the messages they become: photos and videos show at once with a progress ring and a cancel button, and words appear only when a send fails or can't be confirmed.

### Patch Changes

- [#809](https://github.com/thisnick/agent-wechat/pull/809) [`8da1985`](https://github.com/thisnick/agent-wechat/commit/8da1985bcac8c2d4f4ac4fede3ed74fb6a24a15d) Thanks [@teest114514](https://github.com/teest114514)! - Calls connect, answer and hang up faster: call requests on the async transport reuse the account's recent security handshake, for at most 15 minutes, instead of doing a new one for every request. If a request's exchange with the server fails, the next one starts with a new handshake; the failed request is never resent.

- [#814](https://github.com/thisnick/agent-wechat/pull/814) [`95bd0c5`](https://github.com/thisnick/agent-wechat/commit/95bd0c5f1aa9d87de1afcfdf115d15bd49a3b75b) Thanks [@thisnick](https://github.com/thisnick)! - The daemon now starts when another SQLite program opened one of its databases while it was stopped and left a 0-byte `-wal` beside a 32 KiB `-shm` ("database WAL index references a missing log"). It starts only when the `-shm` and the database's size both show that every commit in the log was already saved into the database. Otherwise it still refuses, with the files unchanged. `wx daemon doctor` reports the same result, and its bug report now includes the part of the `-shm` header that records this.

  When this device's hub stops with an error, the desktop app now shows that error instead of the hint to run `wx feedback`.

- [#831](https://github.com/thisnick/agent-wechat/pull/831) [`e30c69a`](https://github.com/thisnick/agent-wechat/commit/e30c69a3c2c7bc77cbb6b99ae5234710ec5d164b) Thanks [@thisnick](https://github.com/thisnick)! - In one-to-one video calls, report on the other person's video from the start. An Android phone can send no video until it gets a report, so its video stayed black for about 2 minutes 40 seconds.

- [#822](https://github.com/thisnick/agent-wechat/pull/822) [`74452a8`](https://github.com/thisnick/agent-wechat/commit/74452a86c76f623aecf0c83992a95e2311d8df84) Thanks [@thisnick](https://github.com/thisnick)! - When the Mac app runs without an app bundle, for example under `tauri dev`, alerts you don't click no longer pile up background threads and timers. Clicking one of those alerts no longer opens the chat or call. The downloaded app uses Apple's current notification system and is unchanged.

- [#811](https://github.com/thisnick/agent-wechat/pull/811) [`f86a229`](https://github.com/thisnick/agent-wechat/commit/f86a2299b8164f18db8784792c79b3ed0dd604fb) Thanks [@teest114514](https://github.com/teest114514)! - A sent attachment's "Accepted" bubble no longer comes back after its message has loaded.

- [#808](https://github.com/thisnick/agent-wechat/pull/808) [`3ead26d`](https://github.com/thisnick/agent-wechat/commit/3ead26dba30266c5797e5f9f1afca81e99ba41f0) Thanks [@teest114514](https://github.com/teest114514)! - After a lost video frame, calls keep showing the last good picture until a full picture arrives, for up to 5 s instead of 1.2 s, instead of switching to a damaged one. Video quality reports use the same limit.

- Updated dependencies [[`f86a229`](https://github.com/thisnick/agent-wechat/commit/f86a2299b8164f18db8784792c79b3ed0dd604fb), [`7e67599`](https://github.com/thisnick/agent-wechat/commit/7e6759949e4df6b51f59788a1577e2aec3bf39fd)]:
  - @agent-wechat/client-ui@0.9.0

## 3.4.1

### Patch Changes

- [#802](https://github.com/thisnick/agent-wechat/pull/802) [`141129c`](https://github.com/thisnick/agent-wechat/commit/141129c3c39dcdb70e32ac195776b268098481e7) Thanks [@thisnick](https://github.com/thisnick)! - Received stickers download from every sticker CDN host in the official client's approved list, plus the emoticon path on `mmbiz.qpic.cn`. These stickers previously failed with `sticker_source_not_allowed`.

  - Any path: `snsvideo.hk.wechat.com`, `snsvideo.c2c.qq.com.cn`, `wxapp.tc.qq.com.cn`, `wxappthumb.tc.qq.com` and `wxappthumb.tc.qq.com.cn`.
  - The numeric `/<region>/<id>/stodownload` path only, like `vweixinf.tc.qq.com`: `weixinf.tc.qq.com`, `vweixinthumb.tc.qq.com` and their `.com.cn` names.
  - `mmbiz.qpic.cn/mmemoticon/<id>/<digits>` only.

  A failed sticker download can be requested again, as images and voice notes already could: a new transfer request starts a fresh download instead of returning the failed job. Failed image, voice note and sticker assets now report `retryable: true`. The desktop and web client show **Retry** for them, and the OpenClaw media tools start the fresh download instead of reporting the old failure. Inbound message delivery still reports the earlier failure without fetching again. **Retry** also reruns a cancelled download. Automatic downloads no longer restart a download that already failed or was cancelled.

- Updated dependencies [[`141129c`](https://github.com/thisnick/agent-wechat/commit/141129c3c39dcdb70e32ac195776b268098481e7)]:
  - @agent-wechat/client-ui@0.8.1

## 3.4.0

### Minor Changes

- [#791](https://github.com/thisnick/agent-wechat/pull/791) [`2fd87b7`](https://github.com/thisnick/agent-wechat/commit/2fd87b7d4395e7e31446d6fdfa9c7bd03381b226) Thanks [@thisnick](https://github.com/thisnick)! - Add a typed `summary` (`MessageSummary`) field to messages, embedded quotes, and thread previews, with localized read-only UI cards and OpenClaw formatting while keeping plain-text `body` fallbacks.

### Patch Changes

- [#779](https://github.com/thisnick/agent-wechat/pull/779) [`6743768`](https://github.com/thisnick/agent-wechat/commit/67437687fd96e5072e21e47bfb6667e68d26f466) Thanks [@teest114514](https://github.com/teest114514)! - Share a single `IntersectionObserver` across avatar components with per-key subscriptions and `memo` to avoid full-list rerenders, evict idle offscreen avatar object URLs while pinning visible ones, and add short backoff on temporary cached-avatar fetch failures.

- [#787](https://github.com/thisnick/agent-wechat/pull/787) [`4a35374`](https://github.com/thisnick/agent-wechat/commit/4a35374f38d332d0b2861b321798c987f8890cf2) Thanks [@thisnick](https://github.com/thisnick)! - Speed up desktop call startup and keep controls responsive by moving audio and camera opening/switching off the main call actor, showing live full-stage self-view with a working camera toggle while ringing, and scoping media teardown to each call.

- [#787](https://github.com/thisnick/agent-wechat/pull/787) [`3b58428`](https://github.com/thisnick/agent-wechat/commit/3b58428674349d81474f7f269e741c6f2b64f4e8) Thanks [@thisnick](https://github.com/thisnick)! - Reduce desktop video call and camera preview CPU and memory usage by streaming frames over binary IPC and pausing video rendering while the window is hidden or minimized while audio continues playing.

- [#787](https://github.com/thisnick/agent-wechat/pull/787) [`3dc5796`](https://github.com/thisnick/agent-wechat/commit/3dc57960291499fd8d679f5e8d9837e01aada049) Thanks [@thisnick](https://github.com/thisnick)! - Split desktop local camera capture from wire video encoding (`LocalCameraCapture`) so self-view streams directly from Stage 1 unrotated MJPEG without a second H.26x decode subprocess on macOS, Linux, or Windows, and mid-call encoder swaps or VideoToolbox fallbacks do not reopen the camera.

- [#787](https://github.com/thisnick/agent-wechat/pull/787) [`f2bf146`](https://github.com/thisnick/agent-wechat/commit/f2bf14659bcd64394983a2461433610d7c107621) Thanks [@thisnick](https://github.com/thisnick)! - Use macOS VideoToolbox hardware encoding (`hevc_videotoolbox` / `h264_videotoolbox`) for outgoing call video when available with automatic runtime fallback to `libx265`/`libx264` (and `WX_CALL_SW_ENCODE=1` opt-out), and cache FFmpeg camera listings with fresh enumeration before opening macOS cameras.

- [#782](https://github.com/thisnick/agent-wechat/pull/782) [`81b1270`](https://github.com/thisnick/agent-wechat/commit/81b12704ad05770d3b43f3fc6fe341da3b8a1e24) Thanks [@teest114514](https://github.com/teest114514)! - Retry bodyless desktop hub `GET`/`HEAD` reads once after a brief transport disconnect without retrying mutations, uploads, or timeouts. Watch the bundled local hub process directly so unexpected exits, clean stops, port conflicts, and official WeChat conflicts surface a `Troubleshoot` link to a dedicated Troubleshoot section in Desktop settings (with manual Start, Restart, Stop, Cancel, and issue-reporting controls instead of silent auto-restarts), while keeping Settings, hub switching, and Quit responsive during slow startups.

- [#778](https://github.com/thisnick/agent-wechat/pull/778) [`13c63f3`](https://github.com/thisnick/agent-wechat/commit/13c63f3f371e4279bbbf4cd72247e8b0ea05f7ff) Thanks [@teest114514](https://github.com/teest114514)! - `OwnedAccount` caches the SHA-256 digest of the owner's stored credentials, excluding the cookie, so `begin`, `check`, `check_logout`, and `accept_*` do not re-hash the stored account state on every protocol exchange. `accept_cookie` still hashes and validates the worker-returned state.

- [#780](https://github.com/thisnick/agent-wechat/pull/780) [`dcf919d`](https://github.com/thisnick/agent-wechat/commit/dcf919da636b6c53fb855946c380aa206073f1da) Thanks [@teest114514](https://github.com/teest114514)! - When sticker pack thumbnails fail, share one pack download per account and pack to show the original stickers.

- Updated dependencies [[`6743768`](https://github.com/thisnick/agent-wechat/commit/67437687fd96e5072e21e47bfb6667e68d26f466), [`4a35374`](https://github.com/thisnick/agent-wechat/commit/4a35374f38d332d0b2861b321798c987f8890cf2), [`3b58428`](https://github.com/thisnick/agent-wechat/commit/3b58428674349d81474f7f269e741c6f2b64f4e8), [`81b1270`](https://github.com/thisnick/agent-wechat/commit/81b12704ad05770d3b43f3fc6fe341da3b8a1e24), [`2fd87b7`](https://github.com/thisnick/agent-wechat/commit/2fd87b7d4395e7e31446d6fdfa9c7bd03381b226), [`dcf919d`](https://github.com/thisnick/agent-wechat/commit/dcf919da636b6c53fb855946c380aa206073f1da)]:
  - @agent-wechat/client-ui@0.8.0

## 3.3.0

### Minor Changes

- [#738](https://github.com/thisnick/agent-wechat/pull/738) [`d68e787`](https://github.com/thisnick/agent-wechat/commit/d68e78773c14f84c82ecee060abadd05bb4c433a) Thanks [@thisnick](https://github.com/thisnick)! - Add headless, automation-friendly `wx calls session` commands with synthetic audio/video sources, live FFT and video metrics, frame snapshots, WAV/video recording, and event/media wait predicates. Emit direct-call `call.peer_status` signaling updates on Calls Protocol v3, propagate direct voice call mute/unmute state over `SwitchAV`, and ignore unknown future post-handshake call server event types in Rust and TypeScript clients.

  Because `call.peer_status` is emitted on protocol v3 and older released clients disconnect on unknown event types, upgrade call clients (`wx`, desktop app, OpenClaw plugin, and `@agent-wechat/shared` SDK consumers) together with the daemon.

### Patch Changes

- [#746](https://github.com/thisnick/agent-wechat/pull/746) [`e117dde`](https://github.com/thisnick/agent-wechat/commit/e117ddee0297d4191dcc0568db58e172f5da528a) Thanks [@teest114514](https://github.com/teest114514)! - Split `PlaybackHandle`'s producer resampler lock from the audio output queue lock so real-time audio drain never blocks on producer resampling, while preserving stale-token checks and resampling capacity preflight.

- [#745](https://github.com/thisnick/agent-wechat/pull/745) [`fad3078`](https://github.com/thisnick/agent-wechat/commit/fad3078288019c5c5b2e7206091387f937162fe0) Thanks [@teest114514](https://github.com/teest114514)! - Reduce direct-call setup and media-startup latency by caching lease-fenced `AppSession` identities per account and reusing ringing-phase UDP relay pre-connection for outgoing calls as well as incoming calls.

- [#748](https://github.com/thisnick/agent-wechat/pull/748) [`4f821a4`](https://github.com/thisnick/agent-wechat/commit/4f821a44c264e92bfcebf1ad5adf5981dfb48720) Thanks [@teest114514](https://github.com/teest114514)! - Stream desktop HTTP proxy uploads as raw binary Tauri IPC chunks instead of JSON byte arrays, and stream responses as binary frames instead of base64 strings.

- [#747](https://github.com/thisnick/agent-wechat/pull/747) [`18f18dc`](https://github.com/thisnick/agent-wechat/commit/18f18dcbd87f896106d7371ff0d65374a01dd84f) Thanks [@teest114514](https://github.com/teest114514)! - Keep cached media and avatar recency metadata separate from their file bytes so opening a cached image, video, or avatar does not write its contents back to disk or load full payloads for cache stats and eviction. Local cache storage is upgraded to a new schema version (waiting up to 3 seconds if another open tab holds the previous version); installing an earlier version afterwards turns off local cache persistence (including reading saved drafts and pending-send receipts) until app data is cleared or you upgrade again.

- [#760](https://github.com/thisnick/agent-wechat/pull/760) [`8f3602d`](https://github.com/thisnick/agent-wechat/commit/8f3602d16b5bd370573937bb3e470eb595880d34) Thanks [@thisnick](https://github.com/thisnick)! - The daemon now starts when an interrupted open (for example after a crash, power loss, or full disk) leaves SQLite's 3-byte `-shm` file beside `registry.sqlite` or `control.sqlite`. It keeps a pre-open copy in `.sqlite-recovery-…`, verifies any `-wal` log standalone, and lets SQLite rebuild the `-shm` index. Unexpected 3-byte contents and other non-block `-shm` lengths are still refused with existing files preserved.

- Updated dependencies [[`4f821a4`](https://github.com/thisnick/agent-wechat/commit/4f821a44c264e92bfcebf1ad5adf5981dfb48720), [`18f18dc`](https://github.com/thisnick/agent-wechat/commit/18f18dcbd87f896106d7371ff0d65374a01dd84f)]:
  - @agent-wechat/client-ui@0.7.3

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

- [#707](https://github.com/thisnick/agent-wechat/pull/707) [`7889f30`](https://github.com/thisnick/agent-wechat/commit/7889f30a981f0625a1858b0e7fc3566374349769) Thanks [@thisnick](https://github.com/thisnick)! - Fix the voice note player in Safari and the macOS app, where the overflow (»)
  button could be drawn on top of the play button. WebKit doesn't always lay out
  its native media controls again after the media loads or after the page returns
  from the background, so the voice player now makes WebKit redo that layout. Removes
  the font override from the previous attempt, which had no visible effect.
- Updated dependencies [[`7889f30`](https://github.com/thisnick/agent-wechat/commit/7889f30a981f0625a1858b0e7fc3566374349769)]:
  - @agent-wechat/client-ui@0.7.2

## 3.1.0

### Patch Changes

- [#692](https://github.com/thisnick/agent-wechat/pull/692) [`4718a4d`](https://github.com/thisnick/agent-wechat/commit/4718a4d972fd3893ff83834fac0872b12a100ab5) Thanks [@thisnick](https://github.com/thisnick)! - Add an opt-in `pure-rust-crypto` Cargo feature to `wechat-protocol` alongside the default-enabled `openssl-crypto` backend so consumers can build without vendored OpenSSL (`default-features = false, features = ["pure-rust-crypto"]`), and switch `wechat-calls` (`native-runtime`), the shipped `wx` CLI/daemon, and the desktop sidecar build to use `wechat-protocol`'s `pure-rust-crypto` backend (SQLCipher profile and store encryption continue to use OpenSSL). Add portable `crypto::Curve`, `crypto::Ecdh::generate_for`, `crypto::Ecdh::from_private_for`, `crypto::cbc_encrypt`, and `crypto::cbc_decrypt` APIs; OpenSSL-typed `Ecdh::generate`, `Ecdh::from_private`, and `crypto::cbc` remain available when `openssl-crypto` is enabled. Callers setting `default-features = false` must select at least one crypto backend (`openssl-crypto` or `pure-rust-crypto`).

- [#695](https://github.com/thisnick/agent-wechat/pull/695) [`92e543e`](https://github.com/thisnick/agent-wechat/commit/92e543e3bac1305213dccebd5ed02340f9ab7433) Thanks [@thisnick](https://github.com/thisnick)! - Make native CDN chunked uploads and downloads reuse a pooled HTTP/1.1 connection per transfer instead of creating a new client with `Connection: close` per chunk, retry transient transport drops and 5xx/408/429 responses with bounded backoff while honoring cancellation/logout fences, and fail over across authenticated CDN server IPs.

- [#696](https://github.com/thisnick/agent-wechat/pull/696) [`e30326b`](https://github.com/thisnick/agent-wechat/commit/e30326b94aa3cc4589fa1cbfa3d7c9b764a02ade) Thanks [@thisnick](https://github.com/thisnick)! - Fix the voice message player's layout in the macOS app and Safari, where the time labels overlapped the progress bar and the play button rendered incorrectly.

- Updated dependencies [[`e30326b`](https://github.com/thisnick/agent-wechat/commit/e30326b94aa3cc4589fa1cbfa3d7c9b764a02ade)]:
  - @agent-wechat/client-ui@0.7.1

## 3.0.0

### Minor Changes

- [#648](https://github.com/thisnick/agent-wechat/pull/648) [`3c7803d`](https://github.com/thisnick/agent-wechat/commit/3c7803d82c7f0c5156543c358b370c5f1aedbe7f) Thanks [@thisnick](https://github.com/thisnick)! - Add native Desktop voice and video calling backed by `wechat-call-client`, `wechat-audio`, and the bundled `ffmpeg` binary, including Tauri IPC media channels, live camera preview and self-view, bundled `AgentWechatSoftRing.wav` ringtone, macOS camera/microphone entitlements and usage descriptions, and passive OS incoming-call and group-call notification coordination. Also fail closed on macOS when no camera is reported by FFmpeg instead of falling back to AVFoundation index `0` (which can be a screen capture device), and suppress Windows console windows for FFmpeg subprocesses in both Desktop and `wx`.

- [#660](https://github.com/thisnick/agent-wechat/pull/660) [`7c2fa97`](https://github.com/thisnick/agent-wechat/commit/7c2fa97ac5569d66336e87a5280eafe536a69067) Thanks [@thisnick](https://github.com/thisnick)! - Support downloading Enterprise WeChat (WeCom) encrypted HTTP media (`tpurl`, `tphdurl`, `tpthumburl`, `tpvideourl`) for images, files, videos, stickers, quoted WeCom stickers, and `@im.chatroom` external groups (including live sync projection).

### Patch Changes

- [#654](https://github.com/thisnick/agent-wechat/pull/654) [`cb66b2f`](https://github.com/thisnick/agent-wechat/commit/cb66b2f41cc87b195d3b0a5266c8f30a7fa3668e) Thanks [@thisnick](https://github.com/thisnick)! - Match the gap between the voice and video call buttons in the chat header to the rest of the header toolbar across desktop, narrow, and compact layouts. Also drain all ready nonblocking PulseAudio mainloop events per audio poll on Linux so multiplexed capture and playback do not stall into playback queue overflows.

- [#656](https://github.com/thisnick/agent-wechat/pull/656) [`69b4718`](https://github.com/thisnick/agent-wechat/commit/69b47185d9980ef1a9fb40c722727a2d11048ef0) Thanks [@thisnick](https://github.com/thisnick)! - Chinese: use state wording (`麦克风已开`, `摄像头已开`, `摄像头已关`, `扬声器已关`) for call device toggles and status labels instead of action verbs (`开启…`/`关闭…`), and translate the contact/search `Message` action button as `发消息`.

- [#677](https://github.com/thisnick/agent-wechat/pull/677) [`a579b45`](https://github.com/thisnick/agent-wechat/commit/a579b45aaff49667423eba8d5a3ddd7ce9b41df3) Thanks [@thisnick](https://github.com/thisnick)! - Show the full uncropped local camera frame in pre-call video previews, in-call self-view overlays, and conference self tiles (`object-fit: contain`) and adapt preview and self-view container proportions for portrait cameras (such as macOS Center Stage cameras capturing 9:16 portrait video) so the preview matches what is transmitted.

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

- [#659](https://github.com/thisnick/agent-wechat/pull/659) [`7e7e3ba`](https://github.com/thisnick/agent-wechat/commit/7e7e3bab2f4b4921cd5e7c32bb4b4ee7c8fd84e4) Thanks [@thisnick](https://github.com/thisnick)! - Add a non-intrusive two-step feedback and GitHub star prompt in the client UI after 3 distinct active days and 15 sent messages once the window is idle, along with permanent Star on GitHub and Report an issue links in Settings. The issue link opens the bug report template pre-filled with the app version and platform only.

- [#650](https://github.com/thisnick/agent-wechat/pull/650) [`514baf5`](https://github.com/thisnick/agent-wechat/commit/514baf59fc2bc9c08c33ad90719e1a99a623f57c) Thanks [@thisnick](https://github.com/thisnick)! - Open received stickers served by the Tencent `vweixinf.tc.qq.com` sticker download endpoint.

- Updated dependencies [[`e70b27a`](https://github.com/thisnick/agent-wechat/commit/e70b27ae1286fcdae13a79cce1b54908e8acacf1), [`3c7803d`](https://github.com/thisnick/agent-wechat/commit/3c7803d82c7f0c5156543c358b370c5f1aedbe7f), [`2169084`](https://github.com/thisnick/agent-wechat/commit/2169084b5938fc04e7b667135ed0ac80aff3c10d), [`cb66b2f`](https://github.com/thisnick/agent-wechat/commit/cb66b2f41cc87b195d3b0a5266c8f30a7fa3668e), [`69b4718`](https://github.com/thisnick/agent-wechat/commit/69b47185d9980ef1a9fb40c722727a2d11048ef0), [`a579b45`](https://github.com/thisnick/agent-wechat/commit/a579b45aaff49667423eba8d5a3ddd7ce9b41df3), [`c38356d`](https://github.com/thisnick/agent-wechat/commit/c38356da36129e6dc5fc8323d1afc5c81575d00c), [`a36a58f`](https://github.com/thisnick/agent-wechat/commit/a36a58fbc79e51ca3c54320c0e557294a2b86aef), [`7e7e3ba`](https://github.com/thisnick/agent-wechat/commit/7e7e3bab2f4b4921cd5e7c32bb4b4ee7c8fd84e4)]:
  - @agent-wechat/client-ui@0.7.0

## 3.0.0-beta.6

### Patch Changes

- [#677](https://github.com/thisnick/agent-wechat/pull/677) [`a579b45`](https://github.com/thisnick/agent-wechat/commit/a579b45aaff49667423eba8d5a3ddd7ce9b41df3) Thanks [@thisnick](https://github.com/thisnick)! - Show the full uncropped local camera frame in pre-call video previews, in-call self-view overlays, and conference self tiles (`object-fit: contain`) and adapt preview and self-view container proportions for portrait cameras (such as macOS Center Stage cameras capturing 9:16 portrait video) so the preview matches what is transmitted.

- Updated dependencies [[`a579b45`](https://github.com/thisnick/agent-wechat/commit/a579b45aaff49667423eba8d5a3ddd7ce9b41df3)]:
  - @agent-wechat/client-ui@0.7.0-beta.3

## 3.0.0-beta.5

## 3.0.0-beta.4

## 3.0.0-beta.3

## 3.0.0-beta.2

### Patch Changes

- [#663](https://github.com/thisnick/agent-wechat/pull/663) [`a36a58f`](https://github.com/thisnick/agent-wechat/commit/a36a58fbc79e51ca3c54320c0e557294a2b86aef) Thanks [@thisnick](https://github.com/thisnick)! - Improve native video calling across desktop UI, `wx calls`, and daemon transcoding:

  - Render local self-capture directly inside the local participant's conference grid tile (with local speaking, mute, and camera indicators), hide the redundant corner self-view overlay when the self tile is visible, avoid duplicating the local participant in the conference roster drawer, and raise desktop self-view resolution to 640x480 without `-fflags nobuffer` IDR drops.
  - Fix incoming transcoded MJPEG video stalling on `Waiting for video...` under FFmpeg 7.1/8.0 (such as Homebrew FFmpeg on macOS) by explicitly converting MJPEG encoder frames to full-range YUV (`out_range=full`, `-strict unofficial -pix_fmt yuv420p -color_range pc`), forwarding control-socket track events into `wx calls` video reception, and using per-track latest-frame decoding. Also normalize WebSocket close teardown errors so `wx calls` does not print raw `Sending after closing is not allowed` errors.
  - Reduce desktop video lag, choppiness, and macroblocking by dropping unreferenced P-frames after packet/queue loss until the next IDR keyframe (including carrying eviction drop flags across multi-packet RSM reassembly), replacing the 16-frame FIFO JPEG transcoder buffer with a latest-frame slot and AUD frame flushing, keeping receive queues shallow for independent JPEG frames (2) while preserving deeper bursts for inter-frame H.264/H.265 tracks (16), skipping SQLite `spawn_blocking` grant lookups for owner bearer tokens on media frames, pacing desktop WebView JPEG IPC with `requestAnimationFrame` acknowledgements, and deduplicating steady-state audio level updates.

- Updated dependencies [[`a36a58f`](https://github.com/thisnick/agent-wechat/commit/a36a58fbc79e51ca3c54320c0e557294a2b86aef)]:
  - @agent-wechat/client-ui@0.7.0-beta.2

## 3.0.0-beta.1

### Minor Changes

- [#660](https://github.com/thisnick/agent-wechat/pull/660) [`7c2fa97`](https://github.com/thisnick/agent-wechat/commit/7c2fa97ac5569d66336e87a5280eafe536a69067) Thanks [@thisnick](https://github.com/thisnick)! - Support downloading Enterprise WeChat (WeCom) encrypted HTTP media (`tpurl`, `tphdurl`, `tpthumburl`, `tpvideourl`) for images, files, videos, stickers, quoted WeCom stickers, and `@im.chatroom` external groups (including live sync projection).

### Patch Changes

- [#654](https://github.com/thisnick/agent-wechat/pull/654) [`cb66b2f`](https://github.com/thisnick/agent-wechat/commit/cb66b2f41cc87b195d3b0a5266c8f30a7fa3668e) Thanks [@thisnick](https://github.com/thisnick)! - Match the gap between the voice and video call buttons in the chat header to the rest of the header toolbar across desktop, narrow, and compact layouts. Also drain all ready nonblocking PulseAudio mainloop events per audio poll on Linux so multiplexed capture and playback do not stall into playback queue overflows.

- [#656](https://github.com/thisnick/agent-wechat/pull/656) [`69b4718`](https://github.com/thisnick/agent-wechat/commit/69b47185d9980ef1a9fb40c722727a2d11048ef0) Thanks [@thisnick](https://github.com/thisnick)! - Chinese: use state wording (`麦克风已开`, `摄像头已开`, `摄像头已关`, `扬声器已关`) for call device toggles and status labels instead of action verbs (`开启…`/`关闭…`), and translate the contact/search `Message` action button as `发消息`.

- [#661](https://github.com/thisnick/agent-wechat/pull/661) [`c38356d`](https://github.com/thisnick/agent-wechat/commit/c38356da36129e6dc5fc8323d1afc5c81575d00c) Thanks [@thisnick](https://github.com/thisnick)! - Fix video calling orientation, conference join/create reliability, local preview smoothness, incoming CLI/transcoded video recovery, and OpenClaw call-end media teardown:

  - Pre-rotate outgoing call video 90° CCW across native capture (`LocalVideoCapture`), browser WebCodecs H.264, and daemon TX transcoding while signaling wire `orientation = 1` (+90° CW) in both `EncFecHeader` and `workMode = 3` virtual-frame metadata packets (`pkg_seq = 0`, `hdr[12] = 0x07`, `hdr[15] = 0x00`, `VideoPktExtHeader` fields `1..=9` and `16` with `f2 = 0`), with desktop `SelfViewDecoder` undoing the rotation for upright local self-view so outgoing video displays upright on Android, iOS/iPadOS, Official Linux, and native clients.
  - Fix conference media mutex starvation by releasing the conference roster lock before media encoding/decoding and UDP reads, allow `connected()` to race ahead of `Admitted` without regressing state, accept initial `sequence = 0` and proto3-omitted zero values in `AVMemberList`, preserve conference `video_flags = 100`, add periodic UDP relay check-in retransmits and bounded `SubscribeVideo` retries, and hide the desktop self-view corner tile until the call is connected.
  - Reduce desktop camera preview and in-call self-view lag with event-driven drop-oldest MJPEG capture (`480x360 @ 24 fps`, `-fflags nobuffer -flags low_delay`), low-latency single-threaded `SelfViewDecoder` without `fps=10` rate-conversion buffering, and single-in-flight `createImageBitmap` canvas coalescing.
  - Prevent incoming transcoded video (`wx calls monitor` / JPEG clients) from stalling on `Waiting for video...` by caching codec parameter sets (`VPS`/`SPS`/`PPS`), requiring parameter sets before latching the keyframe gate, resetting exited or stalled FFmpeg transcoders, upgrading `wechat-calls` JPEG extraction to segment-aware marker scanning, tracking the peer's observed `stream_id` for `IRequest`, and sending bounded initial keyframe requests.
  - Avoid spurious `needs_review` escalation in OpenClaw `CallsService` when `media_closed` races slightly ahead of a concurrent `call.state(ended)` control event.

- [#659](https://github.com/thisnick/agent-wechat/pull/659) [`7e7e3ba`](https://github.com/thisnick/agent-wechat/commit/7e7e3bab2f4b4921cd5e7c32bb4b4ee7c8fd84e4) Thanks [@thisnick](https://github.com/thisnick)! - Add a non-intrusive two-step feedback and GitHub star prompt in the client UI after 3 distinct active days and 15 sent messages once the window is idle, along with permanent Star on GitHub and Report an issue links in Settings. The issue link opens the bug report template pre-filled with the app version and platform only.

- Updated dependencies [[`e70b27a`](https://github.com/thisnick/agent-wechat/commit/e70b27ae1286fcdae13a79cce1b54908e8acacf1), [`cb66b2f`](https://github.com/thisnick/agent-wechat/commit/cb66b2f41cc87b195d3b0a5266c8f30a7fa3668e), [`69b4718`](https://github.com/thisnick/agent-wechat/commit/69b47185d9980ef1a9fb40c722727a2d11048ef0), [`c38356d`](https://github.com/thisnick/agent-wechat/commit/c38356da36129e6dc5fc8323d1afc5c81575d00c), [`7e7e3ba`](https://github.com/thisnick/agent-wechat/commit/7e7e3bab2f4b4921cd5e7c32bb4b4ee7c8fd84e4)]:
  - @agent-wechat/client-ui@0.7.0-beta.1

## 3.0.0-beta.0

### Minor Changes

- [#648](https://github.com/thisnick/agent-wechat/pull/648) [`3c7803d`](https://github.com/thisnick/agent-wechat/commit/3c7803d82c7f0c5156543c358b370c5f1aedbe7f) Thanks [@thisnick](https://github.com/thisnick)! - Add native Desktop voice and video calling backed by `wechat-call-client`, `wechat-audio`, and the bundled `ffmpeg` binary, including Tauri IPC media channels, live camera preview and self-view, bundled `AgentWechatSoftRing.wav` ringtone, macOS camera/microphone entitlements and usage descriptions, and passive OS incoming-call and group-call notification coordination. Also fail closed on macOS when no camera is reported by FFmpeg instead of falling back to AVFoundation index `0` (which can be a screen capture device), and suppress Windows console windows for FFmpeg subprocesses in both Desktop and `wx`.

### Patch Changes

- [#650](https://github.com/thisnick/agent-wechat/pull/650) [`514baf5`](https://github.com/thisnick/agent-wechat/commit/514baf59fc2bc9c08c33ad90719e1a99a623f57c) Thanks [@thisnick](https://github.com/thisnick)! - Open received stickers served by the Tencent `vweixinf.tc.qq.com` sticker download endpoint.

- Updated dependencies [[`3c7803d`](https://github.com/thisnick/agent-wechat/commit/3c7803d82c7f0c5156543c358b370c5f1aedbe7f), [`2169084`](https://github.com/thisnick/agent-wechat/commit/2169084b5938fc04e7b667135ed0ac80aff3c10d)]:
  - @agent-wechat/client-ui@0.7.0-beta.0

## 2.9.0

### Patch Changes

- [#621](https://github.com/thisnick/agent-wechat/pull/621) [`7adb228`](https://github.com/thisnick/agent-wechat/commit/7adb228e5fbafd7c55220f260a5b5a18fa586e08) Thanks [@thisnick](https://github.com/thisnick)! - The app no longer signs in again on its own after WeChat signs an account out. When that happens while the account's chats are open, the sign-in screen now waits with **Sign in** and **Sign in with a QR code instead**. Before, it started a sign-in at once, which on a trusted computer can finish without the phone, even if you had just signed in somewhere else on purpose. Opening the account from the account list still signs in right away.

  The sign-in screen also no longer stops on "This profile has an operation in progress" right after a sign-in succeeds. The hub refuses a new sign-in for a few seconds while the account's first sync runs. The screen now says the account is still finishing other work, tries again on its own, and opens the chats as soon as the account is signed in.

- [#612](https://github.com/thisnick/agent-wechat/pull/612) [`309f731`](https://github.com/thisnick/agent-wechat/commit/309f73192979ddf6f90eb870d34509b9cf617e59) Thanks [@thisnick](https://github.com/thisnick)! - When signing in to an existing account fails, or its phone prompt goes unanswered or is declined, without showing a QR code, the sign-in screen now offers **Sign in with a QR code instead** under **Try again**. It skips the saved sign-in and shows a QR code for the same account, so the account keeps its chats, like `wx auth login --force-qr`. Before, **Try again** only repeated the saved sign-in, and **Add WeChat account** created a new, empty account.

  A failed sign-in's result now names the step WeChat refused and the code it returned, in `service` and `serviceCode`, when WeChat returned one. The sign-in screen shows them on a **Details** line.

- Updated dependencies [[`7adb228`](https://github.com/thisnick/agent-wechat/commit/7adb228e5fbafd7c55220f260a5b5a18fa586e08), [`309f731`](https://github.com/thisnick/agent-wechat/commit/309f73192979ddf6f90eb870d34509b9cf617e59)]:
  - @agent-wechat/client-ui@0.6.1

## 2.8.0

### Patch Changes

- [#558](https://github.com/thisnick/agent-wechat/pull/558) [`75bd2a4`](https://github.com/thisnick/agent-wechat/commit/75bd2a485105f74af8e1386e4290e9aa05f23481) Thanks [@Schatt3n](https://github.com/Schatt3n)! - Let message and contact reads use the account lock between chunks of incoming message replay. Interrupted replay resumes from the saved batch, and the profile checkpoint still waits for pending work to finish.

  A received recall hides the original message during catch-up. The recall event is sent when its command is replayed.

- Updated dependencies [[`2b26e58`](https://github.com/thisnick/agent-wechat/commit/2b26e582f77af1f95fd3868bf449f5c4acaffd85), [`24ce64b`](https://github.com/thisnick/agent-wechat/commit/24ce64b39f00b681084fea8a949741480ec07054), [`eabe990`](https://github.com/thisnick/agent-wechat/commit/eabe990b84a677d7c2faab7aa6aac30a710b8ec9)]:
  - @agent-wechat/client-ui@0.6.0

## 2.7.1

## 2.7.0

### Patch Changes

- Updated dependencies [[`cc1f5f1`](https://github.com/thisnick/agent-wechat/commit/cc1f5f1b51e04547cb4e2652ee9189fd3432c998), [`6de620e`](https://github.com/thisnick/agent-wechat/commit/6de620ee73cc3fad4d2e974f8cb448e4facbe509), [`8208b47`](https://github.com/thisnick/agent-wechat/commit/8208b474e2794561f74dafd9d58088c120adedb0)]:
  - @agent-wechat/client-ui@0.5.0

## 2.6.0

### Minor Changes

- [#541](https://github.com/thisnick/agent-wechat/pull/541) [`49d3614`](https://github.com/thisnick/agent-wechat/commit/49d36143a1b7dd5e4f11330b6ef12e86eea40ca1) Thanks [@thisnick](https://github.com/thisnick)! - The desktop app's local hub now runs only while the app needs it. It runs while **This device** is selected and stops when you switch to another hub, unless the new **Settings → Keep this device’s hub running** option is on; turn that on if the `wx` command or another app used this device's hub while the window showed a remote hub. Quitting with ⌘Q, from the Dock or by logging out now stops the hub too; before, only **Quit AgentWechat** in the tray or menu bar did, and the other ways left the hub running and holding its port. If an earlier session left its hub running, the app says so instead of failing to open the selected hub, and offers **Stop leftover hub**, which checks that the hub uses this app's data and key before stopping it.

  `wx serve --exit-with-parent` stops the daemon gracefully once the process that started it exits, and `wx --json version` lists it as the `serve-exit-with-parent` capability. The desktop app starts its hub with it, so a crash or forced quit no longer leaves the hub behind. OpenClaw managed mode passes it too when the `wx` it finds reports that capability, so a Gateway that crashes or is killed no longer leaves its daemon holding the port; an older `wx` starts as before.

### Patch Changes

- [#553](https://github.com/thisnick/agent-wechat/pull/553) [`d0e0e7d`](https://github.com/thisnick/agent-wechat/commit/d0e0e7d483b1d7d78d1f0f152a17f05de2e3d963) Thanks [@thisnick](https://github.com/thisnick)! - The message box's **Original media quality** choice now also covers images. When it is checked, each staged image is sent with a full-resolution original as well as the compressed copy, as each staged video already includes its unchanged file. The choice appears whenever an image or video is staged, and its help explains what it adds for each. Standard image sends are unchanged.

- Updated dependencies [[`d0e0e7d`](https://github.com/thisnick/agent-wechat/commit/d0e0e7d483b1d7d78d1f0f152a17f05de2e3d963)]:
  - @agent-wechat/client-ui@0.4.3

## 2.5.0

### Minor Changes

- [#525](https://github.com/thisnick/agent-wechat/pull/525) [`4859bba`](https://github.com/thisnick/agent-wechat/commit/4859bba2f047391142ddde69bf59fe33d834f45c) Thanks [@thisnick](https://github.com/thisnick)! - **Add to Saved** now lets you choose each sticker's size before adding it. Every file shows its prepared dimensions, file size and length, and a **Size** slider shrinks it: images start at their original size (anything over WeChat's 1024-pixel limit starts at 1024), videos at 240 pixels. A mark on the slider shows about 384 pixels, the largest size phones display stickers at. Videos also get **Smoothness** (frames per second), **Start** and **Length**. The preview is prepared again shortly after you stop moving a control, earlier settings come back instantly, and a result too large or too long to send is explained in plain words. **Add** waits until every selected file matches its controls.

- [#525](https://github.com/thisnick/agent-wechat/pull/525) [`aca8954`](https://github.com/thisnick/agent-wechat/commit/aca8954edb2129f44142acea9b1e1990b5d7e4eb) Thanks [@thisnick](https://github.com/thisnick)! - Stickers are no longer limited to 240 pixels. Images and GIFs up to 1024 pixels, the largest sticker WeChat saves, keep their size and encoding, so larger stickers stay sharp on high-resolution screens. A larger file is refused unless you ask to shrink it: `fit` now shrinks to 1024 pixels, and the new `maxEdge` option (`--max-edge` in the CLI) shrinks the longest side to any size from 16 to 1024 pixels. Stickers made from video can set their size with `maxEdge` and their frame rate with the new `fps` option (`--fps`, 1–30); they default to 240 pixels at 10 fps as before. A trim now applies before the 200-frame and 10-second checks, so part of a longer GIF can be kept. Preparing a large animation no longer needs memory for every frame at once.

- [#525](https://github.com/thisnick/agent-wechat/pull/525) [`25442d7`](https://github.com/thisnick/agent-wechat/commit/25442d7bff89c8695abbbb2b346c76e14f0c16d3) Thanks [@thisnick](https://github.com/thisnick)! - Stickers can now be made from videos up to 512 MB; images and GIFs stay limited to 64 MB. Uploads are written to disk as they arrive, and sticker preparation reads the video from a temporary file, so a large source no longer needs its whole size in the daemon's memory. **Add to Saved** deletes each upload once its sticker is added, or when the dialog closes, and says separately whether a file is empty or too large. API clients can do the same with the new `DELETE /uploads/{id}`, which returns 409 `upload_in_use` while a send or preparation still needs the upload. The daemon now also deletes finished uploads every hour instead of only at startup. The OpenClaw sticker tool keeps its 64 MB limit, because OpenClaw's workspace bridge reads a whole file into memory.

## 2.4.2

### Patch Changes

- [#515](https://github.com/thisnick/agent-wechat/pull/515) [`f9ce53a`](https://github.com/thisnick/agent-wechat/commit/f9ce53a3cfee711d7cfe51008b385bf56b116e7f) Thanks [@thisnick](https://github.com/thisnick)! - Received WeChat Channels cards now show the post's cover, publisher, description and length instead of WeChat's "please upgrade" notice, and the message body no longer contains that notice or its link. The post's video is listed as a `video` asset that downloads only on request: open it in the desktop app, run `wx messages media CHAT MESSAGE_ID --quality normal`, or have an OpenClaw agent call `wechat_media`. Each request fetches a fresh copy from WeChat, and the downloaded video is kept in the daemon's media files. OpenClaw agents get the post text and cover by default. Media tools in a sandboxed OpenClaw agent now say a downloaded file isn't reachable from the agent's shell instead of returning a path it can't open.

- [#509](https://github.com/thisnick/agent-wechat/pull/509) [`1cb9d4a`](https://github.com/thisnick/agent-wechat/commit/1cb9d4a274ef1877071760ae4324f8ab7b7b3e14) Thanks [@thisnick](https://github.com/thisnick)! - Add `wx groups members list --search` to find members of one group by ID, WeChat ID, nickname, remark or name in the group. Member search now also matches a member's nickname, WeChat ID and name in the group when you have given them a remark, so mention suggestions find them too. Group member rows now include `nickname` and `alias`. Correct the help text for `wx contacts lookup` and `wx groups lookup`: both ask WeChat directly and don't save the result, and contact lookup accepts one or two IDs.

- [#518](https://github.com/thisnick/agent-wechat/pull/518) [`ae198c0`](https://github.com/thisnick/agent-wechat/commit/ae198c04c4a5642d8d69ab168aa3b6b699c51bca) Thanks [@thisnick](https://github.com/thisnick)! - Keep a conversation scrolled to the newest message when a photo near the bottom finishes loading. The photo used to replace its placeholder before its size was known, which could leave the conversation scrolled up with the photo out of view.

## 2.4.1

### Patch Changes

- [#495](https://github.com/thisnick/agent-wechat/pull/495) [`7bcef20`](https://github.com/thisnick/agent-wechat/commit/7bcef20d8c3c0e8fa7b57e438b32f7c929b9469a) Thanks [@thisnick](https://github.com/thisnick)! - Fix adding larger custom stickers by splitting encrypted upload requests across transport records. Preserve collection revision headers in the desktop app so moving and removing Saved stickers reaches the daemon with the required precondition.

  Make Add to Saved use one primary Add button, show saving progress, and return to Saved after successful imports. Keep partial failures open for retry without resubmitting completed items.

  Simplify import review to previews and file selection by removing fit, start and duration controls.

  Accept verified complete-upload acknowledgements when adding previously uploaded stickers again. Show sticker job failures separately from connection errors, and show the dragged sticker and its drop position while reordering Saved. Keep edit controls still instead of jiggling.

- Updated dependencies [[`7bcef20`](https://github.com/thisnick/agent-wechat/commit/7bcef20d8c3c0e8fa7b57e438b32f7c929b9469a)]:
  - @agent-wechat/client-ui@0.4.2

## 2.4.0

### Minor Changes

- [#481](https://github.com/thisnick/agent-wechat/pull/481) [`e9f2b12`](https://github.com/thisnick/agent-wechat/commit/e9f2b126cbf61869f8fe21214847742c4f276fa2) Thanks [@thisnick](https://github.com/thisnick)! - Add Saved sticker import, placement, removal, preparation and sends, plus official pack browsing, details, membership, media acquisition and one-pack GIF export. The composer gains a sticker tray, in-tray editing, import review and pack browsing. REST resources, generated contracts and account-bound Rust operations share durable jobs and official profile storage. OpenClaw manages Saved, sends existing references through the standard message action, delivers visual previews and transfers files through the host's execution-workspace bridge. Outbound media honors the host's remote file reader.

### Patch Changes

- [#481](https://github.com/thisnick/agent-wechat/pull/481) [`6098ebf`](https://github.com/thisnick/agent-wechat/commit/6098ebfa592b4695617f09b52f39297ed796e904) Thanks [@thisnick](https://github.com/thisnick)! - Share recent sticker catalog metadata across clients and release the account writer during sticker operations, contact and room lookups, group mutations and recalls. Preserve operation ordering, accepted receipts and session fences. Read added packs and already indexed message media on consistent snapshots. Show confirmed pack membership before refreshing previews.

- [#481](https://github.com/thisnick/agent-wechat/pull/481) [`27e73c4`](https://github.com/thisnick/agent-wechat/commit/27e73c48ab189d17e5d48bbd86b5c7af1e4c53d7) Thanks [@thisnick](https://github.com/thisnick)! - Speed up sticker pack browsing by loading only visible previews, pausing the obscured tray, and removing duplicate collection and post-membership detail reads. Reuse recent catalog and pack views for up to one minute, invalidating them on collection changes, reconnection, event gaps and mutations.

- [#481](https://github.com/thisnick/agent-wechat/pull/481) [`9e97480`](https://github.com/thisnick/agent-wechat/commit/9e9748097724c7530c42ab9a650858d13d3aef2f) Thanks [@thisnick](https://github.com/thisnick)! - Show a loading message while sticker collections are being fetched. Only show the empty message after an empty response, and keep an already selected pack visible when its tab is clicked again.

- [#481](https://github.com/thisnick/agent-wechat/pull/481) [`e9bc9f1`](https://github.com/thisnick/agent-wechat/commit/e9bc9f1dc0c47a42e0ccd6e2b967f4a1c4e13b85) Thanks [@thisnick](https://github.com/thisnick)! - Load missing Saved sticker media and official pack thumbnails when tiles enter the composer tray viewport. Limit concurrent transfers, skip off-screen metadata reads, and discard obsolete pack responses when switching tabs.

## 2.3.2

### Patch Changes

- [#465](https://github.com/thisnick/agent-wechat/pull/465) [`a49200c`](https://github.com/thisnick/agent-wechat/commit/a49200c49a8c439e367eb0c688f65bad39414818) Thanks [@thisnick](https://github.com/thisnick)! - Stop the daemon from filling the disk with database copies and from keeping every attachment inside each account's `control.sqlite`.

  - Starting the daemon no longer copies a database that is already up to date and was closed cleanly. Copies left behind when a start was interrupted (`.sqlite-admission-*` folders) are removed the next time that database opens. The desktop app now waits up to ten minutes for a hub that is still starting instead of stopping it after 30 seconds.
  - Images, files, videos and voice notes that were saved into the WeChat profile are read from there; the daemon no longer keeps a second copy. Stickers, link thumbnails and quoted images, which the profile has no place for, are kept as encrypted files in `accounts/<id>/agent/media/`.
  - Existing databases are upgraded in the background after start: stored attachments are moved out, files nothing refers to are deleted, and the database file shrinks. An upload is deleted a day after every send that used it has finished; stage the file again to send it later.
  - The viewable preview of a WXGF image is converted when requested and is no longer stored.
  - If an attachment's file is deleted from the profile or from `agent/media/`, fetching it returns `media_not_cached`. Nothing is downloaded again automatically.

## 2.3.1

### Patch Changes

- [#453](https://github.com/thisnick/agent-wechat/pull/453) [`0cfedb4`](https://github.com/thisnick/agent-wechat/commit/0cfedb40c49b4899f47bd26ac4266ca6e541930b) Thanks [@thisnick](https://github.com/thisnick)! - Chinese: call a WeChat profile 账号数据 throughout the app, instead of a mix of 配置 and 资料.

- Updated dependencies [[`0cfedb4`](https://github.com/thisnick/agent-wechat/commit/0cfedb40c49b4899f47bd26ac4266ca6e541930b)]:
  - @agent-wechat/client-ui@0.4.1

## 2.3.0

### Minor Changes

- [#443](https://github.com/thisnick/agent-wechat/pull/443) [`68f3958`](https://github.com/thisnick/agent-wechat/commit/68f3958a0c559bc8ee86008770a2cce8290e25b0) Thanks [@thisnick](https://github.com/thisnick)! - Show the desktop app and web UI in Simplified Chinese as well as English. The language follows your system by default; change it under Settings → Language or on the sign-in screen. The tray menu, notification previews and notification actions follow the same choice. A desktop settings file saved by this version cannot be opened by an older version of the desktop app.

### Patch Changes

- [#439](https://github.com/thisnick/agent-wechat/pull/439) [`7921590`](https://github.com/thisnick/agent-wechat/commit/7921590128af8bad472051d129697487be5dc340) Thanks [@thisnick](https://github.com/thisnick)! - Filter the Messages sidebar by multiple conversation categories, see unread counts, and return to the full inbox with All.

- [#441](https://github.com/thisnick/agent-wechat/pull/441) [`1b4c215`](https://github.com/thisnick/agent-wechat/commit/1b4c2152d4fcfa302c6bebc48a473eab97064f0f) Thanks [@Lazily01](https://github.com/Lazily01)! - Expose the sender's supplied display name as optional `quote.senderName` in received quoted replies, including replies quoting OpenIM members. The name comes from the delivered reply payload.

  Desktop quoted replies show the supplied author name, with cached-name fallback for older replies.

- Updated dependencies [[`68f3958`](https://github.com/thisnick/agent-wechat/commit/68f3958a0c559bc8ee86008770a2cce8290e25b0)]:
  - @agent-wechat/client-ui@0.4.0

## 2.2.1

### Patch Changes

- [#436](https://github.com/thisnick/agent-wechat/pull/436) [`d4bd0cc`](https://github.com/thisnick/agent-wechat/commit/d4bd0cc1a6304c3651f556e1f2fcb2c937dc0397) Thanks [@thisnick](https://github.com/thisnick)! - Show unnamed group chats with up to three known member names, or a short ID suffix when member names are unavailable.

  Load the room avatar for visible groups while their member list is unavailable.

- [#435](https://github.com/thisnick/agent-wechat/pull/435) [`072f7fb`](https://github.com/thisnick/agent-wechat/commit/072f7fb529e26b1e3f87b4d5606c1198a7177f86) Thanks [@thisnick](https://github.com/thisnick)! - Send `.opus`, `.oga`, `.caf` and `.amr` audio as voice notes. OpenClaw text-to-speech replies, which are written as `.opus`, no longer fail with "Voice sending requires an explicit audio attachment", and a remote file served with a generic content type is classified by its name. The daemon now also converts CAF and AMR sources. An unsupported local voice source is now rejected before OpenClaw records the send as dispatched.

## 2.2.0

### Minor Changes

- [#428](https://github.com/thisnick/agent-wechat/pull/428) [`8fbdc98`](https://github.com/thisnick/agent-wechat/commit/8fbdc98a1e310787699a5a57eec954bdcc39e114) Thanks [@thisnick](https://github.com/thisnick)! - On macOS, message notifications are grouped by chat in Notification Center and offer **Mark as Read** and **Reply**. Mark as Read marks the chat read unless a newer message has arrived since. Reply sends your text as a quote reply to that message and marks the chat read; it appears only when the message can be quoted. Opening a chat clears its notifications, and a notification still opens its chat after the app restarts. The first notification after updating may ask again to allow notifications.

### Patch Changes

- [#431](https://github.com/thisnick/agent-wechat/pull/431) [`82938af`](https://github.com/thisnick/agent-wechat/commit/82938affc9db1faf110639dd0bc4f4fb272bc840) Thanks [@thisnick](https://github.com/thisnick)! - Resume only the original group update after refreshing group metadata, instead of retrying every blocked sync batch. Unsupported commands remain retained for local repair.

- [#426](https://github.com/thisnick/agent-wechat/pull/426) [`62b93b1`](https://github.com/thisnick/agent-wechat/commit/62b93b101f39f7cc3c058a70b2fefd5beb1d5781) Thanks [@thisnick](https://github.com/thisnick)! - On macOS, clicking a message notification now opens its chat, whether you click the banner or the notification later in Notification Center. Previously a click only brought the app to the front.

## 2.1.0

### Minor Changes

- [#423](https://github.com/thisnick/agent-wechat/pull/423) [`4bfc492`](https://github.com/thisnick/agent-wechat/commit/4bfc492675cb8228abe1cf45a71fb624f63d7bff) Thanks [@thisnick](https://github.com/thisnick)! - Every view in the chat window now has its own address. Reloading keeps you on the same chat, Back and Forward move between chats, the account list, settings and the photo viewer, and a link to a chat or message opens it once the account is signed in. A link to a chat or message that no longer exists opens the chat list or the conversation with a note. Clicking a message notification now opens its chat scrolled to that message and highlights it.

## 2.0.0

### Minor Changes

- [#403](https://github.com/thisnick/agent-wechat/pull/403) [`635fbc9`](https://github.com/thisnick/agent-wechat/commit/635fbc912fe1890dd4779c414a080746815888b1) Thanks [@thisnick](https://github.com/thisnick)! - Video sends now accept sources up to 512 MiB, matching ordinary files, instead of 50 MiB. The CLI, HTTP API capabilities, desktop and web composer, and OpenClaw extension all use the new limit; OpenClaw still applies `channels.agent-wechat.mediaMaxMb`, which defaults to 50. Original-quality videos of 25 MiB and above upload in blocks through the same path as large files.

### Patch Changes

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`1bc8f55`](https://github.com/thisnick/agent-wechat/commit/1bc8f550f710319c9ab5cda507c07d5d899ed9ac) Thanks [@thisnick](https://github.com/thisnick)! - Add `wx config servers remove NAME` to remove a saved server entry. Removing the selected server clears the CLI's active server selection.

- Updated dependencies []:
  - @agent-wechat/client-ui@0.3.4

## 2.0.0-beta.1

## 2.0.0-beta.0

### Minor Changes

- [#403](https://github.com/thisnick/agent-wechat/pull/403) [`635fbc9`](https://github.com/thisnick/agent-wechat/commit/635fbc912fe1890dd4779c414a080746815888b1) Thanks [@thisnick](https://github.com/thisnick)! - Video sends now accept sources up to 512 MiB, matching ordinary files, instead of 50 MiB. The CLI, HTTP API capabilities, desktop and web composer, and OpenClaw extension all use the new limit; OpenClaw still applies `channels.agent-wechat.mediaMaxMb`, which defaults to 50. Original-quality videos of 25 MiB and above upload in blocks through the same path as large files.

### Patch Changes

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`1bc8f55`](https://github.com/thisnick/agent-wechat/commit/1bc8f550f710319c9ab5cda507c07d5d899ed9ac) Thanks [@thisnick](https://github.com/thisnick)! - Add `wx config servers remove NAME` to remove a saved server entry. Removing the selected server clears the CLI's active server selection.

- Updated dependencies []:
  - @agent-wechat/client-ui@0.3.4-beta.0

## 1.5.1

## 1.5.0

## 1.4.0

### Minor Changes

- [#366](https://github.com/thisnick/agent-wechat/pull/366) [`76c3ac5`](https://github.com/thisnick/agent-wechat/commit/76c3ac55198ce43bccd249cd8a7774b4b9369b9f) Thanks [@thisnick](https://github.com/thisnick)! - Show readable CLI results by default, including tables for chats and message history. The message table shows the sender, a preview, the timestamp and a shortened ID. Use `--json` for full results, event streams and daemon startup records in scripts.

### Patch Changes

- [#363](https://github.com/thisnick/agent-wechat/pull/363) [`476a041`](https://github.com/thisnick/agent-wechat/commit/476a041e7616bcb1485393facc715f69270baaab) Thanks [@thisnick](https://github.com/thisnick)! - Include local microphone/speaker support in released executables, add local audio-device discovery, and show live signal-level meters during interactive calls. Keep passive/JSON output free of terminal meters and retain separate daemon calling permissions and native transmission guards. Linux executables now require libpulse0; daemon operation does not require audio devices or a sound server.

  Include the call API, native worker, codec and device adapters in normal Cargo builds. Use the same complete default features for development, CI and release artifacts, without feature-selection flags. Verify calling routes and a passive control connection in the packaged executable and image; runtime calling authorization remains separate.

- [#366](https://github.com/thisnick/agent-wechat/pull/366) [`76c3ac5`](https://github.com/thisnick/agent-wechat/commit/76c3ac55198ce43bccd249cd8a7774b4b9369b9f) Thanks [@thisnick](https://github.com/thisnick)! - Use `accounts`, `profiles` and `config servers` as the canonical CLI groups and `select` to save account, profile and server choices. Keep previous singular names and selection verbs as hidden compatibility aliases. Alphabetize subcommands at every help level and add command descriptions, selection guidance and examples. Update bundled instructions and repository callers to use the canonical names.

  Use `wx auth logout --local` to sign out on the daemon and keep saved credentials without contacting WeChat. The old `logout-local` command remains available as a hidden alias.

  Use `wx chats list` to list chats. The previous `wx threads` command remains available as a hidden compatibility command.

  Use `wx contacts lookup` and `wx groups lookup` for lookups by ID. The previous top-level lookup commands remain available as hidden compatibility commands.

  Contact lookup skips blank remarks and nicknames when choosing a display name.

- [#366](https://github.com/thisnick/agent-wechat/pull/366) [`76c3ac5`](https://github.com/thisnick/agent-wechat/commit/76c3ac55198ce43bccd249cd8a7774b4b9369b9f) Thanks [@thisnick](https://github.com/thisnick)! - Shorten the interactive call prompts by removing the audio device startup message and the microphone status from the waiting prompt. Show which call controls require Enter and let users redisplay the keys with `?`.

  Set `WX_CALL_DEBUG=1` to trace call events, audio frame writes and WebSocket closure details on stderr.

## 1.4.0-beta.6

## 1.4.0-beta.5

## 1.4.0-beta.4

### Minor Changes

- [#366](https://github.com/thisnick/agent-wechat/pull/366) [`76c3ac5`](https://github.com/thisnick/agent-wechat/commit/76c3ac55198ce43bccd249cd8a7774b4b9369b9f) Thanks [@thisnick](https://github.com/thisnick)! - Show readable CLI results by default, including tables for chats and message history. The message table shows the sender, a preview, the timestamp and a shortened ID. Use `--json` for full results, event streams and daemon startup records in scripts.

### Patch Changes

- [#366](https://github.com/thisnick/agent-wechat/pull/366) [`76c3ac5`](https://github.com/thisnick/agent-wechat/commit/76c3ac55198ce43bccd249cd8a7774b4b9369b9f) Thanks [@thisnick](https://github.com/thisnick)! - Use `accounts`, `profiles` and `config servers` as the canonical CLI groups and `select` to save account, profile and server choices. Keep previous singular names and selection verbs as hidden compatibility aliases. Alphabetize subcommands at every help level and add command descriptions, selection guidance and examples. Update bundled instructions and repository callers to use the canonical names.

  Use `wx auth logout --local` to sign out on the daemon and keep saved credentials without contacting WeChat. The old `logout-local` command remains available as a hidden alias.

  Use `wx chats list` to list chats. The previous `wx threads` command remains available as a hidden compatibility command.

  Use `wx contacts lookup` and `wx groups lookup` for lookups by ID. The previous top-level lookup commands remain available as hidden compatibility commands.

  Contact lookup skips blank remarks and nicknames when choosing a display name.

- [#366](https://github.com/thisnick/agent-wechat/pull/366) [`76c3ac5`](https://github.com/thisnick/agent-wechat/commit/76c3ac55198ce43bccd249cd8a7774b4b9369b9f) Thanks [@thisnick](https://github.com/thisnick)! - Shorten the interactive call prompts by removing the audio device startup message and the microphone status from the waiting prompt. Show which call controls require Enter and let users redisplay the keys with `?`.

  Set `WX_CALL_DEBUG=1` to trace call events, audio frame writes and WebSocket closure details on stderr.

## 1.4.0-beta.3

## 1.4.0-beta.2

## 1.4.0-beta.1

### Patch Changes

- [#363](https://github.com/thisnick/agent-wechat/pull/363) [`476a041`](https://github.com/thisnick/agent-wechat/commit/476a041e7616bcb1485393facc715f69270baaab) Thanks [@thisnick](https://github.com/thisnick)! - Include local microphone/speaker support in released executables, add local audio-device discovery, and show live signal-level meters during interactive calls. Keep passive/JSON output free of terminal meters and retain separate daemon calling permissions and native transmission guards. Linux executables now require libpulse0; daemon operation does not require audio devices or a sound server.

  Include the call API, native worker, codec and device adapters in normal Cargo builds. Use the same complete default features for development, CI and release artifacts, without feature-selection flags. Verify calling routes and a passive control connection in the packaged executable and image; runtime calling authorization remains separate.

## 1.4.0-beta.0

## 1.3.3

## 1.3.2

## 1.3.1

### Patch Changes

- [#345](https://github.com/thisnick/agent-wechat/pull/345) [`956459a`](https://github.com/thisnick/agent-wechat/commit/956459a75980a6099b1472bdceb1cdd72a4c1f47) Thanks [@thisnick](https://github.com/thisnick)! - Allow group mentions in quoted text replies, retaining the original mention names and quote reference across recovery. Add quotes for ordinary/shared stickers, music/video cards, shared contacts, static locations and forwarded-message summaries while keeping unsupported or recalled targets blocked.

- [#348](https://github.com/thisnick/agent-wechat/pull/348) [`0a20c2b`](https://github.com/thisnick/agent-wechat/commit/0a20c2b6b15e5e73cc1cbe4e08752970ef6ce472) Thanks [@thisnick](https://github.com/thisnick)! - Keep following new messages after scrolling downward at the end of a conversation. Load older history automatically when scrolling upward near the beginning, preserving the reading position and a manual retry button.

- [#349](https://github.com/thisnick/agent-wechat/pull/349) [`5ab40ed`](https://github.com/thisnick/agent-wechat/commit/5ab40ede5f43427ad25e9f157747f573c79ffe9e) Thanks [@thisnick](https://github.com/thisnick)! - Stage attached, pasted and dropped files in the message composer with previews and remove controls. The composer's Send action queues text and each selected file as separate messages, retaining each chat's unsent attachments until sent or removed.

  Use the hub's per-type source limits for larger attachments and display local validation errors accurately. Upload browser File/Blob sources without first copying the whole file into memory. Show optional keyboard and original media quality guidance on demand.

- Updated dependencies [[`139e9e8`](https://github.com/thisnick/agent-wechat/commit/139e9e85a9180fac8e40a4f139bafacbbd3cd396), [`956459a`](https://github.com/thisnick/agent-wechat/commit/956459a75980a6099b1472bdceb1cdd72a4c1f47), [`0a20c2b`](https://github.com/thisnick/agent-wechat/commit/0a20c2b6b15e5e73cc1cbe4e08752970ef6ce472), [`5ab40ed`](https://github.com/thisnick/agent-wechat/commit/5ab40ede5f43427ad25e9f157747f573c79ffe9e)]:
  - @agent-wechat/client-ui@0.3.3

## 1.3.1-beta.0

### Patch Changes

- [#345](https://github.com/thisnick/agent-wechat/pull/345) [`956459a`](https://github.com/thisnick/agent-wechat/commit/956459a75980a6099b1472bdceb1cdd72a4c1f47) Thanks [@thisnick](https://github.com/thisnick)! - Allow group mentions in quoted text replies, retaining the original mention names and quote reference across recovery. Add quotes for ordinary/shared stickers, music/video cards, shared contacts, static locations and forwarded-message summaries while keeping unsupported or recalled targets blocked.

- [#348](https://github.com/thisnick/agent-wechat/pull/348) [`0a20c2b`](https://github.com/thisnick/agent-wechat/commit/0a20c2b6b15e5e73cc1cbe4e08752970ef6ce472) Thanks [@thisnick](https://github.com/thisnick)! - Keep following new messages after scrolling downward at the end of a conversation. Load older history automatically when scrolling upward near the beginning, preserving the reading position and a manual retry button.

- Updated dependencies [[`139e9e8`](https://github.com/thisnick/agent-wechat/commit/139e9e85a9180fac8e40a4f139bafacbbd3cd396), [`956459a`](https://github.com/thisnick/agent-wechat/commit/956459a75980a6099b1472bdceb1cdd72a4c1f47), [`0a20c2b`](https://github.com/thisnick/agent-wechat/commit/0a20c2b6b15e5e73cc1cbe4e08752970ef6ce472)]:
  - @agent-wechat/client-ui@0.3.3-beta.0

## 1.3.0

### Minor Changes

- [#328](https://github.com/thisnick/agent-wechat/pull/328) [`28f8ea8`](https://github.com/thisnick/agent-wechat/commit/28f8ea85f08d2811b162dc84b228a3ab6c25f690) Thanks [@thisnick](https://github.com/thisnick)! - Receive and read static location pins from profile history as structured coordinates, place names and addresses, with a readable text body. Location cards provide a place search near the shared coordinates, a direct Google Maps pin and coordinate copying, without converting coordinates. Preserve the supplied map type and leave the coordinate system unknown. Show location-sharing notices (application subtype 17) as supplied text without joining live tracking. OpenClaw applies its existing sender, mention and recall rules. Retained static pins can recover into ordinary profile history; live-tracking controls remain separate and unsupported. Location thumbnails and official preview-cache compatibility are not implemented.

### Patch Changes

- [#327](https://github.com/thisnick/agent-wechat/pull/327) [`199a33a`](https://github.com/thisnick/agent-wechat/commit/199a33a8e510d6de0885f710b589cd23f9810f8e) Thanks [@thisnick](https://github.com/thisnick)! - Prevent a queued window reload from restarting the local hub while the desktop app quits.

- [#331](https://github.com/thisnick/agent-wechat/pull/331) [`623cd81`](https://github.com/thisnick/agent-wechat/commit/623cd81f52c636e2ffc9ee6e58269bf6c3f04dbf) Thanks [@thisnick](https://github.com/thisnick)! - Detect image, MP4 video and file attachments automatically. Paste or drop files into either message editor, preview them before sending, and preserve text drafts when cancelling or changing conversations.

  Keep desktop file uploads working on WebKit versions that cannot stream FormData directly.

- [#329](https://github.com/thisnick/agent-wechat/pull/329) [`f94a66a`](https://github.com/thisnick/agent-wechat/commit/f94a66a714f5492b4032b392e2ded9d54d7611ff) Thanks [@thisnick](https://github.com/thisnick)! - Display recognized WeChat face aliases as Unicode emoji in messages, quotes, chat previews and desktop notifications. Preserve original text for sending, copying, search and storage.

- [#332](https://github.com/thisnick/agent-wechat/pull/332) [`a064296`](https://github.com/thisnick/agent-wechat/commit/a064296263ddf11f0c26c30ef40d70f280bccdac) Thanks [@thisnick](https://github.com/thisnick)! - Restrict group-wide mentions to the group owner and administrators. Refresh the administrator list from WeChat into the official profile and expose administrator IDs and mention eligibility through group info. Check permission before queuing and submitting a new message, while retaining existing send receipts and idempotency.

  Show Everyone in the composer when the server permits it, preserve drafts after permission changes, and retain the existing behavior with older servers that omit the permission field.

- [`7527cfc`](https://github.com/thisnick/agent-wechat/commit/7527cfc455be74b258cba34f75f38523b59ba1c7) Thanks [@thisnick](https://github.com/thisnick)! - Declare the project MIT license in package metadata and include its text with npm packages, native release notices, desktop resources, and the native container. Preserve all existing third-party license notices.

- [#328](https://github.com/thisnick/agent-wechat/pull/328) [`28f8ea8`](https://github.com/thisnick/agent-wechat/commit/28f8ea85f08d2811b162dc84b228a3ab6c25f690) Thanks [@thisnick](https://github.com/thisnick)! - Show plain system notices, including location-sharing end notices, with their supplied text and without attributing the transport peer as their author. Desktop and web clients display them as centered notices without an avatar or sender name. Recall messages retain their separate author-evidence handling, and raw system XML is not exposed as message text.

- [#328](https://github.com/thisnick/agent-wechat/pull/328) [`28f8ea8`](https://github.com/thisnick/agent-wechat/commit/28f8ea85f08d2811b162dc84b228a3ab6c25f690) Thanks [@thisnick](https://github.com/thisnick)! - Correct the cancellation and codec-format fields in outgoing voice uploads so SILK notes declare format 4 in the transmitted request, including continuation and final ranges.

- Updated dependencies [[`623cd81`](https://github.com/thisnick/agent-wechat/commit/623cd81f52c636e2ffc9ee6e58269bf6c3f04dbf), [`f94a66a`](https://github.com/thisnick/agent-wechat/commit/f94a66a714f5492b4032b392e2ded9d54d7611ff), [`a064296`](https://github.com/thisnick/agent-wechat/commit/a064296263ddf11f0c26c30ef40d70f280bccdac), [`bb2c31b`](https://github.com/thisnick/agent-wechat/commit/bb2c31bbe003647bbacbd9da03161c950281bc88)]:
  - @agent-wechat/client-ui@0.3.2

## 1.3.0-beta.1

### Patch Changes

- Updated dependencies [[`bb2c31b`](https://github.com/thisnick/agent-wechat/commit/bb2c31bbe003647bbacbd9da03161c950281bc88)]:
  - @agent-wechat/client-ui@0.3.2-beta.1

## 1.3.0-beta.0

### Minor Changes

- [#328](https://github.com/thisnick/agent-wechat/pull/328) [`28f8ea8`](https://github.com/thisnick/agent-wechat/commit/28f8ea85f08d2811b162dc84b228a3ab6c25f690) Thanks [@thisnick](https://github.com/thisnick)! - Receive and read static location pins from profile history as structured coordinates, place names and addresses, with a readable text body. Location cards provide a place search near the shared coordinates, a direct Google Maps pin and coordinate copying, without converting coordinates. Preserve the supplied map type and leave the coordinate system unknown. Show location-sharing notices (application subtype 17) as supplied text without joining live tracking. OpenClaw applies its existing sender, mention and recall rules. Retained static pins can recover into ordinary profile history; live-tracking controls remain separate and unsupported. Location thumbnails and official preview-cache compatibility are not implemented.

### Patch Changes

- [#327](https://github.com/thisnick/agent-wechat/pull/327) [`199a33a`](https://github.com/thisnick/agent-wechat/commit/199a33a8e510d6de0885f710b589cd23f9810f8e) Thanks [@thisnick](https://github.com/thisnick)! - Prevent a queued window reload from restarting the local hub while the desktop app quits.

- [#331](https://github.com/thisnick/agent-wechat/pull/331) [`623cd81`](https://github.com/thisnick/agent-wechat/commit/623cd81f52c636e2ffc9ee6e58269bf6c3f04dbf) Thanks [@thisnick](https://github.com/thisnick)! - Detect image, MP4 video and file attachments automatically. Paste or drop files into either message editor, preview them before sending, and preserve text drafts when cancelling or changing conversations.

  Keep desktop file uploads working on WebKit versions that cannot stream FormData directly.

- [#329](https://github.com/thisnick/agent-wechat/pull/329) [`f94a66a`](https://github.com/thisnick/agent-wechat/commit/f94a66a714f5492b4032b392e2ded9d54d7611ff) Thanks [@thisnick](https://github.com/thisnick)! - Display recognized WeChat face aliases as Unicode emoji in messages, quotes, chat previews and desktop notifications. Preserve original text for sending, copying, search and storage.

- [#332](https://github.com/thisnick/agent-wechat/pull/332) [`a064296`](https://github.com/thisnick/agent-wechat/commit/a064296263ddf11f0c26c30ef40d70f280bccdac) Thanks [@thisnick](https://github.com/thisnick)! - Restrict group-wide mentions to the group owner and administrators. Refresh the administrator list from WeChat into the official profile and expose administrator IDs and mention eligibility through group info. Check permission before queuing and submitting a new message, while retaining existing send receipts and idempotency.

  Show Everyone in the composer when the server permits it, preserve drafts after permission changes, and retain the existing behavior with older servers that omit the permission field.

- [`7527cfc`](https://github.com/thisnick/agent-wechat/commit/7527cfc455be74b258cba34f75f38523b59ba1c7) Thanks [@thisnick](https://github.com/thisnick)! - Declare the project MIT license in package metadata and include its text with npm packages, native release notices, desktop resources, and the native container. Preserve all existing third-party license notices.

- [#328](https://github.com/thisnick/agent-wechat/pull/328) [`28f8ea8`](https://github.com/thisnick/agent-wechat/commit/28f8ea85f08d2811b162dc84b228a3ab6c25f690) Thanks [@thisnick](https://github.com/thisnick)! - Show plain system notices, including location-sharing end notices, with their supplied text and without attributing the transport peer as their author. Desktop and web clients display them as centered notices without an avatar or sender name. Recall messages retain their separate author-evidence handling, and raw system XML is not exposed as message text.

- [#328](https://github.com/thisnick/agent-wechat/pull/328) [`28f8ea8`](https://github.com/thisnick/agent-wechat/commit/28f8ea85f08d2811b162dc84b228a3ab6c25f690) Thanks [@thisnick](https://github.com/thisnick)! - Correct the cancellation and codec-format fields in outgoing voice uploads so SILK notes declare format 4 in the transmitted request, including continuation and final ranges.

- Updated dependencies [[`623cd81`](https://github.com/thisnick/agent-wechat/commit/623cd81f52c636e2ffc9ee6e58269bf6c3f04dbf), [`f94a66a`](https://github.com/thisnick/agent-wechat/commit/f94a66a714f5492b4032b392e2ded9d54d7611ff), [`a064296`](https://github.com/thisnick/agent-wechat/commit/a064296263ddf11f0c26c30ef40d70f280bccdac)]:
  - @agent-wechat/client-ui@0.3.2-beta.0

## 1.2.0

### Minor Changes

- [#319](https://github.com/thisnick/agent-wechat/pull/319) [`1f8701d`](https://github.com/thisnick/agent-wechat/commit/1f8701decd8def7371a67fa2c8f0e669e613f057) Thanks [@thisnick](https://github.com/thisnick)! - Allow message notifications to be turned off for individual accounts on this device, while retaining the desktop-wide master switch and each chat's WeChat mute setting. Remove the sound-preview button and duplicate settings divider. Let a private web preview select between configured hubs through separate authenticated same-origin routes.

### Patch Changes

- Updated dependencies [[`1f8701d`](https://github.com/thisnick/agent-wechat/commit/1f8701decd8def7371a67fa2c8f0e669e613f057)]:
  - @agent-wechat/client-ui@0.3.1

## 1.1.0

### Minor Changes

- [#316](https://github.com/thisnick/agent-wechat/pull/316) [`8e007d7`](https://github.com/thisnick/agent-wechat/commit/8e007d70f04db207f9be34c913bceb759ca633fc) Thanks [@thisnick](https://github.com/thisnick)! - Add inline group mentions to the message composer, with member search, removable mentions and saved recipient identities. Keep attachment and mention actions in the bottom toolbar. Extend the native API to preserve inline positions using shared member names, and expose group mentions and quoted text replies through OpenClaw's existing message tool, including queued-send recovery.

### Patch Changes

- [#311](https://github.com/thisnick/agent-wechat/pull/311) [`5aaa239`](https://github.com/thisnick/agent-wechat/commit/5aaa239418b111b4f437b9200b4d4b860255eeb8) Thanks [@thisnick](https://github.com/thisnick)! - Show group notifications with the sender as the title, the group on a separate line and the message as the body. macOS and Windows use native subtitles; Linux places the group above the message in the body. Use names already saved on the hub, with “Member” as the fallback when the sender's name is unavailable. Direct-chat notifications keep their existing format.

- [#309](https://github.com/thisnick/agent-wechat/pull/309) [`f839413`](https://github.com/thisnick/agent-wechat/commit/f83941360c8866782c1441ffd0e6b79ef4fdb608) Thanks [@thisnick](https://github.com/thisnick)! - Keep IME candidate confirmation and cancellation inside the message input instead of sending a message or removing a quoted reply. Track composition events, handle WebKit's IME key code, and ignore repeated Enter presses when sending.

  Remove the duplicate browser tooltip from conversation previews, keeping the conversation hover card.

  Add cancellation for queued text messages and dismissal for uncertain or failed send notices. Dismissal keeps the receipt for recovery and does not claim to cancel a message that may already have been accepted.

- [#314](https://github.com/thisnick/agent-wechat/pull/314) [`34b0204`](https://github.com/thisnick/agent-wechat/commit/34b02044bd53357559a5d1fd125e9b3ef602399f) Thanks [@thisnick](https://github.com/thisnick)! - Send ordinary group-text mentions through repeated CLI --mention flags, --mention-all, and structured API/SDK options. Resolve visible names from the group profile and retain generated text/source metadata across send replay and official-format writeback. Recognize received all-members mentions and apply them to OpenClaw's group mention gate. Reject unsupported quote/media combinations and ambiguous member lists.

- [#313](https://github.com/thisnick/agent-wechat/pull/313) [`16934c3`](https://github.com/thisnick/agent-wechat/commit/16934c3bfb25118b819476d5c93ed715570547df) Thanks [@thisnick](https://github.com/thisnick)! - Display shared text and URLs, WeChat Channels card metadata, plain group announcements, and file-upload notices instead of unsupported messages. Support quoted text/card/announcement replies and received notice quotes, while preserving recall suppression and stored source bytes. Upload notices do not start media transfers or OpenClaw model work.

- Updated dependencies [[`f839413`](https://github.com/thisnick/agent-wechat/commit/f83941360c8866782c1441ffd0e6b79ef4fdb608), [`8e007d7`](https://github.com/thisnick/agent-wechat/commit/8e007d70f04db207f9be34c913bceb759ca633fc), [`16934c3`](https://github.com/thisnick/agent-wechat/commit/16934c3bfb25118b819476d5c93ed715570547df)]:
  - @agent-wechat/client-ui@0.3.0

## 1.0.0

### Minor Changes

- [#279](https://github.com/thisnick/agent-wechat/pull/279) [`e31e6c4`](https://github.com/thisnick/agent-wechat/commit/e31e6c47a1c49bd1884403bc7acc1854c07bb43f) Thanks [@thisnick](https://github.com/thisnick)! - Add the AgentWechat desktop app for macOS, Windows and Ubuntu x64/ARM64, with a bundled local hub and CLI, system-keyring credentials, optional HTTPS network access and native file saving. Integrate signed Windows installers and notarized macOS packages into the prerelease release flow. Keep the standalone CLI independent, with protected credential files and a confirmed profile-removal command that retains local files.

  Add a browser chat client with account and group management, quoted replies, confirmed recalls, shared-link cards, searchable history, message previews and group avatars. Support photo/video viewing, zoom and swipe navigation, voice playback, original downloads, visible-avatar refresh, version-checked unread clearing and event-stream updates. Remember recent chats, drafts and verified media on the device without resending uncertain operations.

  Download received thumbnails and voice notes on the hub, and apply a per-account 50 MB default limit to automatic image, video, file and sticker downloads. Expose the policy through Settings, the API and CLI. Batch thread summaries from existing profile data without upstream requests or a separate stored preview model. Improve native profile initialization, group-operation locking and Windows credential/profile handling, with isolated simulator coverage for client workflows.

### Patch Changes

- [#303](https://github.com/thisnick/agent-wechat/pull/303) [`dae1c62`](https://github.com/thisnick/agent-wechat/commit/dae1c62d16620e99dc61f5898e623eb3d9203b3b) Thanks [@thisnick](https://github.com/thisnick)! - Focus the message box immediately when selecting a conversation, including while history is loading. Show the account's cached WeChat avatar in the account chooser, switcher and sidebar, with initials as a fallback.

- [#286](https://github.com/thisnick/agent-wechat/pull/286) [`2c2a02c`](https://github.com/thisnick/agent-wechat/commit/2c2a02c704a563dafcdb9c616ce22ec70e620d4b) Thanks [@thisnick](https://github.com/thisnick)! - Render compact link cards, images and stickers inside quotes using the received reply content. Include structured quoted article, music and video cards in the API, and support eligible shared-sticker originals and thumbnails through the validated media pipeline. Preserve reply-owned media, account isolation and recall restrictions without fetching stored originals to fill quotes. Keep older OpenClaw queued excerpts compatible with the new display fields while retaining checks on their original content. Show the reply text in desktop notifications for quoted replies instead of labeling them as attachments.

- [#294](https://github.com/thisnick/agent-wechat/pull/294) [`312ffc9`](https://github.com/thisnick/agent-wechat/commit/312ffc95c2a40fe32dee92c227decbf6e2b64c19) Thanks [@thisnick](https://github.com/thisnick)! - Speed up chat opening with reusable read-only database connections for daemon-owned profiles, batched attachment metadata and an immediate event-stream heartbeat. Keep offline inspection on source-preserving snapshots.

  Reuse authenticated conversation caches by last message ID with a five-minute history validation limit, retain hidden cached history across sign-out, catch up missed changes before restoring messages, and avoid redundant startup and foreground reloads. Cancel obsolete history requests when switching chats.

  Show contact photos and group member collages in the chat header on narrow screens, using the same avatar cache as the conversation list.

- [#300](https://github.com/thisnick/agent-wechat/pull/300) [`4fc4ae8`](https://github.com/thisnick/agent-wechat/commit/4fc4ae8aea10b0c54dd70016dea5bd77f6c05444) Thanks [@thisnick](https://github.com/thisnick)! - Add chat pinning through direct hover/focus actions and conversation details, with optimistic presentation, a shared pending receipt, compact recovery feedback and keyboard/touch access. Keep unread badges visible, replace status indicators with Pin/Unpin and Mute/Unmute actions on hover, and show chat information without extra server requests. Preserve server ordering, refresh pin changes from other devices, and keep the selected chat, drafts, history and unread state while rows move.

  Add optional native notification sounds with a saved toggle and preview: the bundled Soft pair chime on macOS/Linux and the system notification sound on Windows. Keep existing notification suppression and limit sound during message bursts.

- [#285](https://github.com/thisnick/agent-wechat/pull/285) [`00ed529`](https://github.com/thisnick/agent-wechat/commit/00ed5292c541772683f7cabdd0c98c2f5a2856bd) Thanks [@thisnick](https://github.com/thisnick)! - Keep cached avatars and media readable after restarting the desktop app. Recover unreadable older image entries from the hub without clearing conversation history. Refresh saved hubs after forgetting a connection, add Back when switching hubs in the browser, clarify optional private certificates, and keep desktop settings reachable in shorter windows.

- [#292](https://github.com/thisnick/agent-wechat/pull/292) [`0071e0e`](https://github.com/thisnick/agent-wechat/commit/0071e0e7b2ee16e0cdd537c06d3ebe46ab0cd6b1) Thanks [@thisnick](https://github.com/thisnick)! - Restore the hidden desktop window when reopening AgentWechat from the macOS Dock. Reopening the app or choosing Open AgentWechat from the tray also restores minimized windows. Closing the window continues to keep the hub and notifications running in the background.

- [#282](https://github.com/thisnick/agent-wechat/pull/282) [`3f55bd1`](https://github.com/thisnick/agent-wechat/commit/3f55bd14ff6522467a05c87535635ded52a95e21) Thanks [@thisnick](https://github.com/thisnick)! - Expose saved direct-chat and group notification preferences as nullable `muted` values on thread lists and detail, using batched local reads per page. Receive phone contact changes through the independent contact sync stream, retain unsupported controls, and preserve official cursor publication and restart fences. Profile exports also wait for the contact checkpoint receipt. Ignore unmapped contact notices without selectors so they cannot interrupt message catch-up.

  Add native desktop notifications for new incoming messages in known unmuted chats, including when the window is hidden. Suppress history, outgoing messages, duplicates, stale mute state and the currently focused conversation. Add a settings toggle and click-to-open navigation.

  Support direct-chat mute/unmute through the existing thread notification API and CLI alongside group controls. Add signed desktop update discovery, channel settings, verified downloads, graceful install/restart, and final-artifact update manifests in the release workflow.

- Updated dependencies [[`dae1c62`](https://github.com/thisnick/agent-wechat/commit/dae1c62d16620e99dc61f5898e623eb3d9203b3b), [`2c2a02c`](https://github.com/thisnick/agent-wechat/commit/2c2a02c704a563dafcdb9c616ce22ec70e620d4b), [`312ffc9`](https://github.com/thisnick/agent-wechat/commit/312ffc95c2a40fe32dee92c227decbf6e2b64c19), [`4fc4ae8`](https://github.com/thisnick/agent-wechat/commit/4fc4ae8aea10b0c54dd70016dea5bd77f6c05444), [`e31e6c4`](https://github.com/thisnick/agent-wechat/commit/e31e6c47a1c49bd1884403bc7acc1854c07bb43f), [`00ed529`](https://github.com/thisnick/agent-wechat/commit/00ed5292c541772683f7cabdd0c98c2f5a2856bd), [`3f55bd1`](https://github.com/thisnick/agent-wechat/commit/3f55bd14ff6522467a05c87535635ded52a95e21)]:
  - @agent-wechat/client-ui@0.2.0

## 1.0.0-beta.20

### Patch Changes

- [#300](https://github.com/thisnick/agent-wechat/pull/300) [`4fc4ae8`](https://github.com/thisnick/agent-wechat/commit/4fc4ae8aea10b0c54dd70016dea5bd77f6c05444) Thanks [@thisnick](https://github.com/thisnick)! - Add chat pinning through direct hover/focus actions and conversation details, with optimistic presentation, a shared pending receipt, compact recovery feedback and keyboard/touch access. Keep unread badges visible, replace status indicators with Pin/Unpin and Mute/Unmute actions on hover, and show chat information without extra server requests. Preserve server ordering, refresh pin changes from other devices, and keep the selected chat, drafts, history and unread state while rows move.

  Add optional native notification sounds with a saved toggle and preview: the bundled Soft pair chime on macOS/Linux and the system notification sound on Windows. Keep existing notification suppression and limit sound during message bursts.

- Updated dependencies [[`4fc4ae8`](https://github.com/thisnick/agent-wechat/commit/4fc4ae8aea10b0c54dd70016dea5bd77f6c05444)]:
  - @agent-wechat/client-ui@0.2.0-beta.4

## 1.0.0-beta.19

## 1.0.0-beta.18

### Patch Changes

- [#294](https://github.com/thisnick/agent-wechat/pull/294) [`312ffc9`](https://github.com/thisnick/agent-wechat/commit/312ffc95c2a40fe32dee92c227decbf6e2b64c19) Thanks [@thisnick](https://github.com/thisnick)! - Speed up chat opening with reusable read-only database connections for daemon-owned profiles, batched attachment metadata and an immediate event-stream heartbeat. Keep offline inspection on source-preserving snapshots.

  Reuse authenticated conversation caches by last message ID with a five-minute history validation limit, retain hidden cached history across sign-out, catch up missed changes before restoring messages, and avoid redundant startup and foreground reloads. Cancel obsolete history requests when switching chats.

  Show contact photos and group member collages in the chat header on narrow screens, using the same avatar cache as the conversation list.

- [#292](https://github.com/thisnick/agent-wechat/pull/292) [`0071e0e`](https://github.com/thisnick/agent-wechat/commit/0071e0e7b2ee16e0cdd537c06d3ebe46ab0cd6b1) Thanks [@thisnick](https://github.com/thisnick)! - Restore the hidden desktop window when reopening AgentWechat from the macOS Dock. Reopening the app or choosing Open AgentWechat from the tray also restores minimized windows. Closing the window continues to keep the hub and notifications running in the background.

- Updated dependencies [[`312ffc9`](https://github.com/thisnick/agent-wechat/commit/312ffc95c2a40fe32dee92c227decbf6e2b64c19)]:
  - @agent-wechat/client-ui@0.2.0-beta.3

## 1.0.0-beta.17

### Patch Changes

- [#286](https://github.com/thisnick/agent-wechat/pull/286) [`2c2a02c`](https://github.com/thisnick/agent-wechat/commit/2c2a02c704a563dafcdb9c616ce22ec70e620d4b) Thanks [@thisnick](https://github.com/thisnick)! - Render compact link cards, images and stickers inside quotes using the received reply content. Include structured quoted article, music and video cards in the API, and support eligible shared-sticker originals and thumbnails through the validated media pipeline. Preserve reply-owned media, account isolation and recall restrictions without fetching stored originals to fill quotes. Keep older OpenClaw queued excerpts compatible with the new display fields while retaining checks on their original content. Show the reply text in desktop notifications for quoted replies instead of labeling them as attachments.

- [#285](https://github.com/thisnick/agent-wechat/pull/285) [`00ed529`](https://github.com/thisnick/agent-wechat/commit/00ed5292c541772683f7cabdd0c98c2f5a2856bd) Thanks [@thisnick](https://github.com/thisnick)! - Keep cached avatars and media readable after restarting the desktop app. Recover unreadable older image entries from the hub without clearing conversation history. Refresh saved hubs after forgetting a connection, add Back when switching hubs in the browser, clarify optional private certificates, and keep desktop settings reachable in shorter windows.

- Updated dependencies [[`2c2a02c`](https://github.com/thisnick/agent-wechat/commit/2c2a02c704a563dafcdb9c616ce22ec70e620d4b), [`00ed529`](https://github.com/thisnick/agent-wechat/commit/00ed5292c541772683f7cabdd0c98c2f5a2856bd)]:
  - @agent-wechat/client-ui@0.2.0-beta.2

## 1.0.0-beta.16

### Patch Changes

- [#282](https://github.com/thisnick/agent-wechat/pull/282) [`3f55bd1`](https://github.com/thisnick/agent-wechat/commit/3f55bd14ff6522467a05c87535635ded52a95e21) Thanks [@thisnick](https://github.com/thisnick)! - Expose saved direct-chat and group notification preferences as nullable `muted` values on thread lists and detail, using batched local reads per page. Receive phone contact changes through the independent contact sync stream, retain unsupported controls, and preserve official cursor publication and restart fences. Profile exports also wait for the contact checkpoint receipt. Ignore unmapped contact notices without selectors so they cannot interrupt message catch-up.

  Add native desktop notifications for new incoming messages in known unmuted chats, including when the window is hidden. Suppress history, outgoing messages, duplicates, stale mute state and the currently focused conversation. Add a settings toggle and click-to-open navigation.

  Support direct-chat mute/unmute through the existing thread notification API and CLI alongside group controls. Add signed desktop update discovery, channel settings, verified downloads, graceful install/restart, and final-artifact update manifests in the release workflow.

- Updated dependencies [[`3f55bd1`](https://github.com/thisnick/agent-wechat/commit/3f55bd14ff6522467a05c87535635ded52a95e21)]:
  - @agent-wechat/client-ui@0.2.0-beta.1

## 1.0.0-beta.15

## 1.0.0-beta.14

### Minor Changes

- [#279](https://github.com/thisnick/agent-wechat/pull/279) [`e31e6c4`](https://github.com/thisnick/agent-wechat/commit/e31e6c47a1c49bd1884403bc7acc1854c07bb43f) Thanks [@thisnick](https://github.com/thisnick)! - Add the AgentWechat desktop app for macOS, Windows and Ubuntu x64/ARM64, with a bundled local hub and CLI, system-keyring credentials, optional HTTPS network access and native file saving. Integrate signed Windows installers and notarized macOS packages into the prerelease release flow. Keep the standalone CLI independent, with protected credential files and a confirmed profile-removal command that retains local files.

  Add a browser chat client with account and group management, quoted replies, confirmed recalls, shared-link cards, searchable history, message previews and group avatars. Support photo/video viewing, zoom and swipe navigation, voice playback, original downloads, visible-avatar refresh, version-checked unread clearing and event-stream updates. Remember recent chats, drafts and verified media on the device without resending uncertain operations.

  Download received thumbnails and voice notes on the hub, and apply a per-account 50 MB default limit to automatic image, video, file and sticker downloads. Expose the policy through Settings, the API and CLI. Batch thread summaries from existing profile data without upstream requests or a separate stored preview model. Improve native profile initialization, group-operation locking and Windows credential/profile handling, with isolated simulator coverage for client workflows.

### Patch Changes

- Updated dependencies [[`e31e6c4`](https://github.com/thisnick/agent-wechat/commit/e31e6c47a1c49bd1884403bc7acc1854c07bb43f)]:
  - @agent-wechat/client-ui@0.2.0-beta.0
