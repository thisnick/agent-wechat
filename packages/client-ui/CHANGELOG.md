# @agent-wechat/client-ui

## 0.22.1

### Patch Changes

- [#1577](https://github.com/thisnick/agent-wechat/pull/1577) [`78223ba`](https://github.com/thisnick/agent-wechat/commit/78223ba5f12c8c2a60637b371f70f9dc16062249) Thanks [@thisnick](https://github.com/thisnick)! - Make `http://`, `https://`, and `www.` web addresses clickable inline inside plain-text chat messages, replies, pending sends, forwarded chat-history viewer items, Group Notes, translations, and voice transcripts while keeping visible text exact and leaving previews and notifications plain.

  Chat bubbles, previews and notifications also draw an emoji code that directly follows an address, such as `https://example.com/docs[OK]`.

- [#1581](https://github.com/thisnick/agent-wechat/pull/1581) [`079dc80`](https://github.com/thisnick/agent-wechat/commit/079dc80a12fd8c3d0888ecb91f15480b1491008c) Thanks [@thisnick](https://github.com/thisnick)! - Keep the "Marked unread here, but could not notify other devices." warning when an update for the same chat arrives while it is being marked unread, and keep Retry available when retrying fails. Both could disappear while other devices still showed the chat as read.

- [#1575](https://github.com/thisnick/agent-wechat/pull/1575) [`59b8943`](https://github.com/thisnick/agent-wechat/commit/59b8943c28ee3213143dd8fb4d1a30c8992ae500) Thanks [@thisnick](https://github.com/thisnick)! - Show a single neutral update notice instead of repeated error cards and dead-end retry buttons when a feature's collection route is missing on an older agent-wechat hub (plain HTTP 404). Official Accounts, personal Status on the Me screen, Message Reminders, and OmniSearch now explain which hub version is needed and recover cleanly when refreshed after an upgrade, while keeping existing error banners and Retry for network failures, 5xx errors, coded 404s, and missing individual items.

- [#1576](https://github.com/thisnick/agent-wechat/pull/1576) [`e1e16e0`](https://github.com/thisnick/agent-wechat/commit/e1e16e09abf84a56f714854911c94470c3cbfa83) Thanks [@thisnick](https://github.com/thisnick)! - Use the shared OmniSearch trigger across Messages, Contacts, Favorites, and Official Accounts so every sidebar search bar has the same appearance and behavior and opens OmniSearch with that tab's filter active (`All`, `Friends`, `Favorites`, and `Official accounts`). Remove the separate sidebar-only text inputs from Favorites and Official Accounts while keeping their filter chips and tags, and show the real note title or location name for untitled Favorites matches in OmniSearch.

## 0.22.0

### Minor Changes

- [#1558](https://github.com/thisnick/agent-wechat/pull/1558) [`714a209`](https://github.com/thisnick/agent-wechat/commit/714a209080b98a31c356ae414fdbfe1e90d975b5) Thanks [@thisnick](https://github.com/thisnick)! - Show WeChat ClawBot chats (`*@weclaw`) and send them text, images, videos (normal quality), files up to 25 MB and voice notes (contributed by @zzojin). Texts, images, videos and files can be forwarded to them one by one, and the chats can be read, marked unread, pinned and muted. Desktop notifications cover them too and show the text of the message. Other kinds of message (including quotes, combined forwards, media sets, files over 25 MB and original-quality video) are refused with `clawbot_send_unsupported`, and OpenClaw agents never answer a ClawBot. In every chat, sending a text over 64 KiB now says that it is too long.

  `wechat-protocol` adds the `clawbot` module, the ClawBot methods of `NativeClient` and `AsyncAccountRequest`, `Service::ClawBot`, `push::CLAWBOT_NOTICE`, `push::CLAWBOT_CONTACT_NOTICE`, and the `MediaQuality::Voice` variant, and marks `MediaQuality` as `#[non_exhaustive]`. Code that matches `MediaQuality` exhaustively needs an arm for `MediaQuality::Voice` and a wildcard arm.

### Patch Changes

- [#1564](https://github.com/thisnick/agent-wechat/pull/1564) [`78ecaa6`](https://github.com/thisnick/agent-wechat/commit/78ecaa6d00480806838d3cf30955498b987b8b8b) Thanks [@thisnick](https://github.com/thisnick)! - Keep marking chats read or unread fast on accounts with large contact lists while the contact catalog is reloading: refresh only the affected chat after marking unread, avoid dropping single-thread readback updates on mid-flight contact events, decouple thread-list refreshes from multi-page contact catalog reloads, let callers awaiting a refresh settle after their own pass, and coalesce repeated contact reloads without aborting or starving active passes.

- Updated dependencies [[`714a209`](https://github.com/thisnick/agent-wechat/commit/714a209080b98a31c356ae414fdbfe1e90d975b5)]:
  - @agent-wechat/shared@3.15.0

## 0.21.0

### Minor Changes

- [#1510](https://github.com/thisnick/agent-wechat/pull/1510) [`929f5a8`](https://github.com/thisnick/agent-wechat/commit/929f5a8f0c71e25747c559afbc0c9cc5ba890720) Thanks [@thisnick](https://github.com/thisnick)! - Add contact card Private notes (description autosave and remark image upload, viewer, replace, and remove for ordinary contacts) and Mark as unread / Mark as read actions in the chat list row menu.

- [#1511](https://github.com/thisnick/agent-wechat/pull/1511) [`c1676fb`](https://github.com/thisnick/agent-wechat/commit/c1676fb5a3ce03c35c8570f3d10b0a5d6ed2e555) Thanks [@thisnick](https://github.com/thisnick)! - Add desktop UI support for group pinned messages (dismissible top strip, Conversation details Pinned messages list, Pin/Unpin in the message menu with confirmation and 5-pin replace-earliest prompt) and group administration (Owner/Admin member badges, Join approval toggle/status, and the owner-only Administrators dialog). Also promote the message overflow menu to the browser top layer with viewport-aware upward flipping so it is never covered by the composer on the last message or in a short window.

- [#1516](https://github.com/thisnick/agent-wechat/pull/1516) [`3ae5f83`](https://github.com/thisnick/agent-wechat/commit/3ae5f834f043be82cfa783463374a8e453f9c482) Thanks [@thisnick](https://github.com/thisnick)! - Add desktop UI support for pinning your own Moments posts to the top of your album (overflow menu action, `Pinned` pill, pinned-first ordering in Feed view, dedicated Pinned section in Grid view, and read-only pinned display on friend albums) and starring Favorites (detail topbar `Star`/`Starred` toggle with honest unknown state, sidebar star indicator, and a **Starred** filter pill backed by a new `GET /v1/accounts/{account}/favorites?starred=true|false` query parameter, `wx favorites list --starred` CLI flag, and `favorites(..., { starred })` SDK option).

- [#1531](https://github.com/thisnick/agent-wechat/pull/1531) [`3b355b8`](https://github.com/thisnick/agent-wechat/commit/3b355b82a4b3586d65b0da4ecacefa106709bd06) Thanks [@thisnick](https://github.com/thisnick)! - Extend OmniSearch to search locally across Friends, Groups, Messages, Favorites, Moments, Followed Official Accounts, Saved Articles, and Other people with a single-row scrollable scope bar, IME composition safety, 3-item `All` section caps with `See all`, in-place Saved Article reading, and quiet partial-coverage notes for Moments and syncing Favorites. Remove the 600 ms automatic WeChat contact lookup and move WeChat server lookups into a separated **On WeChat** section with explicit, distinctly tagged **Person** and **Official account** choices, session caching, cooldowns, cancellation, and an Official Account preview/follow dialog.

- [#1490](https://github.com/thisnick/agent-wechat/pull/1490) [`c0f8c70`](https://github.com/thisnick/agent-wechat/commit/c0f8c7097f61dda255105064a946cf1d40686db3) Thanks [@thisnick](https://github.com/thisnick)! - Add support for viewing, setting, clearing, and listing active icons for your own 24-hour WeChat personal status across `wechat-protocol`, the daemon HTTP API (`/v1/accounts/{account}/profile/status` and `/icons`), `wx me status`, the TypeScript SDK, and the Me Hub UI with explicit visibility selection and audience preview (building on `#1457` by `@teest114514`).

- [#1517](https://github.com/thisnick/agent-wechat/pull/1517) [`114bbdd`](https://github.com/thisnick/agent-wechat/commit/114bbddc51f11a18d233c7341ee4141009a628e7) Thanks [@thisnick](https://github.com/thisnick)! - Add the Send location dialog (place name, optional address, coordinates, and WGS-84/GCJ-02 coordinate system selector) to the chat composer, and add the Mini Program info dialog to read the card's single-message metadata, inspect live package details, and download `.wxapkg` archives.

- [#1513](https://github.com/thisnick/agent-wechat/pull/1513) [`7ab0921`](https://github.com/thisnick/agent-wechat/commit/7ab0921cf24d49efa883c82ae2ae9d7fb2e76e03) Thanks [@thisnick](https://github.com/thisnick)! - Add message reminders UI (Messages header clock button with upcoming-reminders popover, jump-to-message, refresh/remove, and `More → Remind me…` scheduling dialog), multi-select batch recall (Recall button in the message selection bar with confirmation and per-message status/check-status dialog), and desktop push notification formatting for service notification / due reminder cards in `notifymessage`.

- [#1509](https://github.com/thisnick/agent-wechat/pull/1509) [`2896a9e`](https://github.com/thisnick/agent-wechat/commit/2896a9e0d949d5242c74df77dec5fe0f4e58df10) Thanks [@thisnick](https://github.com/thisnick)! - Add inline voice-note transcription (**Text** button on voice notes, with Copy, Hide/Show text, no-speech and retry states) and inline message translation (Translate action on text, quoted reply and voice messages, inline 18-language switcher with remembered preference, Clear, and one-click Transcribe & translate for untranscribed voice notes).

### Patch Changes

- [#1540](https://github.com/thisnick/agent-wechat/pull/1540) [`7461112`](https://github.com/thisnick/agent-wechat/commit/74611122b736e24e3d0d84412c97107c03aac9d7) Thanks [@thisnick](https://github.com/thisnick)! - Clicking a desktop notification for a due message reminder now opens the original chat at the reminded message (using the structured `reminder` target exposed on due reminder cards), falling back with the reminder list's notice wording if the message cannot be found in history and suppressing notices if the jump is cancelled.

- [#1508](https://github.com/thisnick/agent-wechat/pull/1508) [`a4c135e`](https://github.com/thisnick/agent-wechat/commit/a4c135e80d4753ba52255ea00a9188bee5aa6d66) Thanks [@thisnick](https://github.com/thisnick)! - Fix direct video call orientation for desktop peers and improve virtual-frame orientation handling:

  - Send upright (`0°`) video with wire orientation code `2` on direct calls when the server's negotiated capability rotation parameter indicates a desktop peer (`1`), while keeping the existing 90° CCW pixels and wire orientation code `1` for mobile peers, unknown/default values, and conferences.
  - Add call protocol v5 (compatible with v3 and v4 clients and daemons) with an optional `rotationDegrees` hint on outgoing video track formats so `wx`, the desktop app, and the browser UI encode directly in the target wire orientation without double-transcoding, while the daemon still rotates frames from older clients when needed.
  - `wechat-protocol`: relax virtual-frame header detection to ignore `x_groups` and clear stale virtual-frame orientation across encoder restarts (including restarts moving the frame index back by 256 or more) only when the restarted media packet header carries an explicit display orientation (`1..=4`).
  - `wechat-calls`: when `WX_CALL_VIDEO_TRACE=1` is enabled, trace incoming virtual-frame orientation packets, mid-call frame orientation transitions, server capability rotation parameters, and incoming RUDP app-command version headers.

- [#1553](https://github.com/thisnick/agent-wechat/pull/1553) [`ec00750`](https://github.com/thisnick/agent-wechat/commit/ec0075043c2fae7c85075b8bdf2d193b559c6640) Thanks [@thisnick](https://github.com/thisnick)! - Keep the first OmniSearch result highlighted when parallel local sources resolve out of display order (for example `non_contact` before `unknown` in **Other people**, or **Groups** before **Friends** in **All**), unless the user has explicitly moved selection by keyboard or pointer.

- [#1541](https://github.com/thisnick/agent-wechat/pull/1541) [`16e5611`](https://github.com/thisnick/agent-wechat/commit/16e56116a1b2db59ba8ac526a0a7b8c18f3eeeec) Thanks [@thisnick](https://github.com/thisnick)! - Keep the inline translation language picker menu inside the message list (never covering the chat header or composer), dismiss it when its message scrolls out of view, and reposition open message menus (both the translation language picker and the message overflow menu) when content above changes height. Release follow-the-bottom chat scrolling when the reader drags the scrollbar or moves focus upward with Tab right after an automatic scroll.

- [#1518](https://github.com/thisnick/agent-wechat/pull/1518) [`0401804`](https://github.com/thisnick/agent-wechat/commit/0401804a3edc677b22c7d6426509fc9bf493bcd5) Thanks [@thisnick](https://github.com/thisnick)! - Distinguish `article_blocked` in the article reader dialog so blocked pages show a clear notice and promote **Open original** instead of a futile **Try again** button.

- [#1533](https://github.com/thisnick/agent-wechat/pull/1533) [`ddda582`](https://github.com/thisnick/agent-wechat/commit/ddda582c6aa30b28e3150501138909c8eca1152b) Thanks [@thisnick](https://github.com/thisnick)! - Add the opt-in `unsafe-save` scope, local message projection and undo routes (`POST /v1/accounts/{account}/unsafe/projections/messages`, `DELETE /v1/accounts/{account}/unsafe/projections/{id}`), and hidden `wx unsafe project message|undo` CLI commands.

  Projected messages are written to the exclusively owned official profile with body-free sidecar provenance (`origin: "unsafe_local"`, `unread: false`, zero sync cursor changes, zero downloads or network calls, ignored by OpenClaw), exclude call records and VoIP XML, can be undone per row before real sync arrives (undo never recalls on WeChat), and are automatically superseded whenever authoritative real sync delivers the same `(threadId, serverId)`—even on differing body, type, or time. Undo active projections before downgrading to an older release or resetting `agent/control.sqlite`; without the sidecar provenance record, a later real sync message for the same `(threadId, serverId)` can stall sync with an identity/sender conflict (same creation time, different body/type) or be skipped as already present (different creation time).

- [#1529](https://github.com/thisnick/agent-wechat/pull/1529) [`4c09360`](https://github.com/thisnick/agent-wechat/commit/4c093606dd68521b86640f9cc21dd339bc7a9e33) Thanks [@thisnick](https://github.com/thisnick)! - Add the opt-in `unsafe-read` scope, the dedicated one-way SSE stream (`GET /v1/accounts/{account}/unsafe/pushes/stream`), push inbox listing/detail/ack routes, raw saved non-call message reading (`GET /v1/accounts/{account}/unsafe/messages/{id}/raw`), and hidden `wx unsafe pushes` / `wx unsafe message-raw` CLI commands (including the direct no-shell external handler runner `wx unsafe pushes listen`).

  Raw unrecognized pushes stay sealed in the sidecar (`agent/control.sqlite`) and are never written to the official profile; audio and video call signaling is excluded. User handlers only observe pushes `agent-wechat` does not handle and can never replace, delay, or veto built-in processing—when a future release learns to handle a push or card subtype, built-in processing takes over automatically and that push will no longer reach user handlers.

- [#1524](https://github.com/thisnick/agent-wechat/pull/1524) [`b918f78`](https://github.com/thisnick/agent-wechat/commit/b918f784f5a31ac4325c92d056279b2e2f566234) Thanks [@thisnick](https://github.com/thisnick)! - Add the opt-in `allowUnsafeProtocol` server configuration switch, the dedicated `unsafe-rpc` token scope (which refuses the owner token and `admin` directly as an accident guard), the hidden `POST /v1/accounts/{account}/unsafe/rpc` route and `wx unsafe rpc` CLI command for raw authenticated short-link requests with body-free idempotency receipts and zero body logging, simulator support, and an OpenClaw gateway facade block on `/unsafe/*`.

  Rollback note: earlier releases reject unknown keys in `server/config.toml` (`deny_unknown_fields`). If you add `allowUnsafeProtocol` (even `= false`) to `server/config.toml`, remove that line before downgrading to a previous version.

- Updated dependencies [[`a4c135e`](https://github.com/thisnick/agent-wechat/commit/a4c135e80d4753ba52255ea00a9188bee5aa6d66), [`c1676fb`](https://github.com/thisnick/agent-wechat/commit/c1676fb5a3ce03c35c8570f3d10b0a5d6ed2e555), [`752c5a4`](https://github.com/thisnick/agent-wechat/commit/752c5a45577e880bbb3d171cb8091f438720e67c), [`3ae5f83`](https://github.com/thisnick/agent-wechat/commit/3ae5f834f043be82cfa783463374a8e453f9c482), [`c0f8c70`](https://github.com/thisnick/agent-wechat/commit/c0f8c7097f61dda255105064a946cf1d40686db3), [`ddda582`](https://github.com/thisnick/agent-wechat/commit/ddda582c6aa30b28e3150501138909c8eca1152b), [`4c09360`](https://github.com/thisnick/agent-wechat/commit/4c093606dd68521b86640f9cc21dd339bc7a9e33), [`b918f78`](https://github.com/thisnick/agent-wechat/commit/b918f784f5a31ac4325c92d056279b2e2f566234)]:
  - @agent-wechat/shared@3.14.0

## 0.20.0

### Minor Changes

- [#1410](https://github.com/thisnick/agent-wechat/pull/1410) [`4667130`](https://github.com/thisnick/agent-wechat/commit/4667130183f4181818ef511debac2badc8d0c3e0) Thanks [@thisnick](https://github.com/thisnick)! - Mark a chat unread with `wx chats unread`, `PUT /threads/{thread}/unread-mark` or `markUnread()` in the TypeScript SDK. The mark is saved in the WeChat profile and sent to your other devices, and a mark made on another device arrives here. Chats now report `markedUnread` and `badgeCount`, and marking a chat read also removes the mark. Opening a chat on your phone now also marks it read here when the phone's notice doesn't name its last message; before, such a notice was skipped. `wechat-protocol` adds `NativeClient::notify_session_mark` and `parse_remote_thread_unread`; `wechat-profile` adds `apply_thread_unread_mark`. Thanks to @teest114514.

### Patch Changes

- [#1426](https://github.com/thisnick/agent-wechat/pull/1426) [`3d25403`](https://github.com/thisnick/agent-wechat/commit/3d25403db058aff7ff24e9a11c2035a62b33a1c4) Thanks [@thisnick](https://github.com/thisnick)! - Keep `idempotency_key_expired` and other store errors intact on `GET /v1/accounts/{account}/sends/by-idempotency-key` instead of masking them as `not_found`, and allow retrying unreceived single-media, batch, and text sends with their original idempotency key and uploaded sources after Check status confirms `404 not_found`.

- Updated dependencies [[`55d341b`](https://github.com/thisnick/agent-wechat/commit/55d341bdf46ed3909e5337d000f38fcaca4f3503), [`4667130`](https://github.com/thisnick/agent-wechat/commit/4667130183f4181818ef511debac2badc8d0c3e0), [`1f3abb6`](https://github.com/thisnick/agent-wechat/commit/1f3abb60d8e1b3aadd9bbbbb67049b90f1749d6c), [`304ce3f`](https://github.com/thisnick/agent-wechat/commit/304ce3fbef5e3426fd59db89640fc426496fcc51), [`9a14a0e`](https://github.com/thisnick/agent-wechat/commit/9a14a0e11be9dd73b67588fc3e1bf6458b3d3afe), [`ca5f539`](https://github.com/thisnick/agent-wechat/commit/ca5f5395b0f5b061b46690fa2d95923a9443a21a), [`7251e52`](https://github.com/thisnick/agent-wechat/commit/7251e528494a6db6ab45faa6bc4a84c8834214d4), [`e055972`](https://github.com/thisnick/agent-wechat/commit/e055972d9202cfedae78e853dd3fbf86eb959703)]:
  - @agent-wechat/shared@3.13.0

## 0.19.3

### Patch Changes

- Updated dependencies [[`7ba95d2`](https://github.com/thisnick/agent-wechat/commit/7ba95d28e977ddfcafcb8e521d67759993c00b22)]:
  - @agent-wechat/shared@3.12.0

## 0.19.2

### Patch Changes

- [#1353](https://github.com/thisnick/agent-wechat/pull/1353) [`12501df`](https://github.com/thisnick/agent-wechat/commit/12501df858c4cf3f9e36c081587f9af4118f168b) Thanks [@thisnick](https://github.com/thisnick)! - Upgrade direct WeChat video calls to HD (1080p/720p) at up to 24 fps, prevent standard-codec peers from getting locked into Vcodec1 fallback, and decode compressed H.265/H.264 receive video locally via FFmpeg in the desktop app instead of capping desktop receive at 640x480 JPEG.

## 0.19.1

### Patch Changes

- [#1333](https://github.com/thisnick/agent-wechat/pull/1333) [`03f0321`](https://github.com/thisnick/agent-wechat/commit/03f03211ab340bceedeeff549e50e203c48a99ec) Thanks [@thisnick](https://github.com/thisnick)! - Clear the Moments feed update dot whenever a fresh page-1 Moments feed load succeeds (including opening Moments from the sidebar even when the notified post is absent from page 1, SSE gap recovery, and post-publish refreshes), refresh and clear when clicking the sidebar Moment button or Feed tab while already on the Moments feed, and queue concurrent `markMomentsRead` calls instead of dropping newer cutoffs.

## 0.19.0

### Minor Changes

- [#1328](https://github.com/thisnick/agent-wechat/pull/1328) [`0ce3ba8`](https://github.com/thisnick/agent-wechat/commit/0ce3ba8cd9aa2bd81a704c93ef449172ec0b45bf) Thanks [@thisnick](https://github.com/thisnick)! - Add scoped access key (API token) management in **Settings → Access keys** across the desktop and web UI, backed by registry schema v5 token metadata (`tokenPrefix`, `createdAt`, `lastUsedAt`, `revokedAt`), `wxk_`-prefixed token generation, typed `/v1/tokens` HTTP/SDK contracts, `GET /v1/status` caller `auth` capability metadata, human-readable `wx tokens list` table output, and protected `0600` token file export on desktop.

### Patch Changes

- Updated dependencies [[`d8babe8`](https://github.com/thisnick/agent-wechat/commit/d8babe8ee2fa3054132162e312607df35b5e1a3c), [`0ce3ba8`](https://github.com/thisnick/agent-wechat/commit/0ce3ba8cd9aa2bd81a704c93ef449172ec0b45bf)]:
  - @agent-wechat/shared@3.11.0

## 0.18.0

### Minor Changes

- [#1305](https://github.com/thisnick/agent-wechat/pull/1305) [`a9ce706`](https://github.com/thisnick/agent-wechat/commit/a9ce70609779b747ed1b37d9c0690aa13f8e0c36) Thanks [@thisnick](https://github.com/thisnick)! - Add an adjustable six-level **Chat font size** slider (`Small` 12px through `Largest` 20px, preserving the `Default` 13px size) under **Settings → General → Display**. Changes apply immediately across direct and group conversations (messages, quotes, in-chat cards, notices, and composer) and persist per device across reloads and desktop restarts; when a conversation is open behind Settings, sliding yields the dialog chrome for a live peek-through preview (falling back to a compact sample bubble otherwise).

### Patch Changes

- Updated dependencies [[`2a5f2ce`](https://github.com/thisnick/agent-wechat/commit/2a5f2ce925de6fb05c31ded9e250dd086e73926f)]:
  - @agent-wechat/shared@3.10.1

## 0.17.0

### Minor Changes

- [#1298](https://github.com/thisnick/agent-wechat/pull/1298) [`bdd36f0`](https://github.com/thisnick/agent-wechat/commit/bdd36f09f47f8de24b8be8c6431752fe58b48796) Thanks [@thisnick](https://github.com/thisnick)! - Distinguish factual `article_unavailable` reasons and extract structured visible media from Official Account articles (#1282).

  - HTTP 502 `article_unavailable` responses now include an optional factual `reason` (`authorization_invalid`, `destination_not_allowed`, `timeout`, `response_too_large`, `fetch_failed`, `redirect_not_allowed`, `too_many_redirects`, `http_status`, `body_missing`, or `body_empty`) and, for `http_status`, an integer `upstreamStatus` (`100..=599`). Raw transport errors, authorized URLs, request headers, and page HTML are discarded and never returned. `wx` (human and `--json` output) and `NativeApiError` in `@agent-wechat/shared` surface `reason` and `upstreamStatus`.
  - `MessageArticle` adds an optional `media` list of visible images, videos, audio items, embedded players, and ID-only references declared inside `#js_content` in document order (distinguishing `direct`, `player`, and `reference` without synthesizing playback URLs). Media-only articles now succeed with empty `markdown` and populated `media`, and `wx` and the client UI article reader render them cleanly. Thanks to @yingjvwairen for the proposal.

- [#1293](https://github.com/thisnick/agent-wechat/pull/1293) [`4b07f7c`](https://github.com/thisnick/agent-wechat/commit/4b07f7c9fee34e585454290149894d75a319a097) Thanks [@thisnick](https://github.com/thisnick)! - Show compact quote previews above photo, video, sticker, voice, and media-set replies in the client UI (resolving loaded originals locally, keeping sender attribution when unloaded, and displaying recalled wording when recalled, with click-to-jump). Allow replying from the composer with photos, videos, voice notes, media sets, or saved stickers without typing text (keeping text required for plain files and older hubs), showing the quote on pending media previews and clearing the reply after sending. Advertise `quotedMediaSend` and `quotedMediaSendScopes` in daemon account capabilities.

### Patch Changes

- [#1294](https://github.com/thisnick/agent-wechat/pull/1294) [`7a1c043`](https://github.com/thisnick/agent-wechat/commit/7a1c0436aaa45880c6f144ba689852c09eda93cb) Thanks [@thisnick](https://github.com/thisnick)! - Align Settings dropdowns and hub action buttons, unify 32px control geometry across all Settings tabs, trim redundant section scope and explainer text, clarify technical copy with documentation links (including fixing `wx config servers add`), and update the onboarding preview illustration heading from "Chats" to "Messages" to match the chat sidebar.

- Updated dependencies [[`bdd36f0`](https://github.com/thisnick/agent-wechat/commit/bdd36f09f47f8de24b8be8c6431752fe58b48796), [`4575bdc`](https://github.com/thisnick/agent-wechat/commit/4575bdcfa8cdc2870b15428df4bbe225138640b8), [`d0b5243`](https://github.com/thisnick/agent-wechat/commit/d0b5243909bcdc14a611dcffb5c233e1caad5614), [`8290529`](https://github.com/thisnick/agent-wechat/commit/82905295d00eeb625e6f47ea747f682fbd08b2ee)]:
  - @agent-wechat/shared@3.10.0

## 0.16.0

### Minor Changes

- [#1273](https://github.com/thisnick/agent-wechat/pull/1273) [`62f036d`](https://github.com/thisnick/agent-wechat/commit/62f036dfea0b61a8a2f5dbc2b60292807cd49086) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: display grouped photo and video sets (`mediaGroup`) as borderless adaptive collages in chat, and add a "Send as a set" option to the attachment tray when staging 3 or more photos and videos. Recalled set members keep their recall notice visible alongside remaining items, clicking any tile opens the existing flat conversation carousel at that item, Show message jumps back to and highlights the collage, partial batch sends show failed tile overlays with Retry unsent, and same-second message ordering now uses numeric `serverId`s so set tiles stay in order. Also wires `SendPlan.media_group` into outgoing profile projection in `wechat-core` so sent media sets store `<extcommoninfo><groupinfo>` and expose `mediaGroup` immediately. Thanks to @muzi-xiaoren for the original image grouping work (#1258).

- [#1267](https://github.com/thisnick/agent-wechat/pull/1267) [`2a6b083`](https://github.com/thisnick/agent-wechat/commit/2a6b08336223b65884bf69125858b825e3bbb595) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: redesign the Settings modal with a scope-aligned three-tab Information Architecture (`General`, `Accounts`, `Hubs`) built on the shared `<Dialog>` and `<ModalHeader>` primitives:

  - **General**: Display (`Appearance`, `Language`), Calls (`Camera preview before video calls` toggle + passive `Microphone`, `Speaker`, and `Camera` selectors synced with `CallController`), Desktop app controls (`Open at login`, master `Message notifications`, `Notification sound`, and `Command-line tool` / `Install wx`), and `About` / `DesktopUpdates` + support links.
  - **Accounts**: Hub-scoped multi-account manager absorbing the retired `ProfileDialog`, allowing inspection and management of any account on the current hub across clearly separated `Hub settings`, `This app (local only)` (per-account notifications with shortcut to General + local temporary cache), and `WeChat session and profile` cards; reachable from both chat and the pre-account `AccountChooser` screen.
  - **Hubs**: Saved/current hub switcher with inline `+ Connect hub` form, Web `Switch hub` control, active remote hub credentials card, and a separated `This computer’s local hub daemon` section with Troubleshoot controls.

### Patch Changes

- [#1266](https://github.com/thisnick/agent-wechat/pull/1266) [`3161799`](https://github.com/thisnick/agent-wechat/commit/3161799d0cef379a3b0eebc35f031ee9a47a1904) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: standardize native modal dialogs across chats, contacts, groups, calls, Moments, Favorites, stickers, articles, and red packets onto a shared `<Dialog>` primitive with unified framing and `::backdrop`, top-layer `showModal()` lifecycle, focus restoration, drag-release-safe backdrop dismissal, and synthetic portal event isolation.

- [#1260](https://github.com/thisnick/agent-wechat/pull/1260) [`b11bb0d`](https://github.com/thisnick/agent-wechat/commit/b11bb0d54a778610fd0557f2157398863c4e5ba8) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: extract a shared zero-dependency `<HorizontalScroller>` primitive for horizontal pill/filter strips and migrate the conversation category filter bar and Favorites type filter strip onto it.

- [#1261](https://github.com/thisnick/agent-wechat/pull/1261) [`3787111`](https://github.com/thisnick/agent-wechat/commit/37871115a9d943b9760b1ea77cbfe39940645c3a) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: standardize circular video play overlay badges across chat media, chat history, Channels cards, Moments, and Favorites onto a shared domain-agnostic `<PlayBadge>` primitive with unified sizing, optical triangle alignment, dark mode styling, and reduced-motion support.

- [#1262](https://github.com/thisnick/agent-wechat/pull/1262) [`83c555a`](https://github.com/thisnick/agent-wechat/commit/83c555add1cea2e299307148356b938d8be600d0) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: standardize toggle switch controls across conversation details, group settings, contact privacy/block cards, account notifications, and desktop preferences onto a shared zero-dependency `<Switch>` primitive with consistent design tokens, destructive tone, unknown/loading states, ref forwarding, reduced-motion support, and coarse-pointer touch targets.

- Updated dependencies [[`4cb89da`](https://github.com/thisnick/agent-wechat/commit/4cb89da91c848cd7c4b4128bb38fc6a3ccb8d4ca)]:
  - @agent-wechat/shared@3.9.0

## 0.15.2

### Patch Changes

- [#1248](https://github.com/thisnick/agent-wechat/pull/1248) [`a516043`](https://github.com/thisnick/agent-wechat/commit/a5160439edca5495540eee4447f02890d4186c48) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: center multi-item carousel images in the media lightbox by moving arrow-clearance padding from `react-zoom-pan-pinch`'s `.photo-stage` wrapper to `.photo-viewer-body.has-arrows`.

- [#1254](https://github.com/thisnick/agent-wechat/pull/1254) [`fe8b3e3`](https://github.com/thisnick/agent-wechat/commit/fe8b3e30efd341b67390e199f90ecfedfd9fd326) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: standardize icon/close button geometry (`IconButton`, `CloseButton`) and the outgoing message progress/cancel indicator (`ProgressRing`), fixing off-center and horizontally squished close buttons across pending sends, video views, composer attachments, chips, stickers, and dialogs.

- [#1252](https://github.com/thisnick/agent-wechat/pull/1252) [`18029b6`](https://github.com/thisnick/agent-wechat/commit/18029b697d0bba1773543634af48e91319f664c5) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: migrate the bespoke `<Icon>` SVG path map, onboarding external-link arrows, and sticker reorder arrows onto `lucide-react` while keeping `<Logo>` and the WeChat Moments aperture mark intact.

- [#1253](https://github.com/thisnick/agent-wechat/pull/1253) [`fdba18e`](https://github.com/thisnick/agent-wechat/commit/fdba18ec4cfec655c283a45deefc3ad7c6b0e0b9) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: standardize modal and dialog headers onto a shared `<ModalHeader>` primitive with centered 32x32 close buttons while preserving existing dialog lifecycle, focus management, and accessibility bindings.

- [#1251](https://github.com/thisnick/agent-wechat/pull/1251) [`636d84c`](https://github.com/thisnick/agent-wechat/commit/636d84c699ad66856eafea7e2a4d1f92af5763d7) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: standardize loading spinners onto a shared zero-dependency `<Spinner>` primitive with unified sizing, tones, ARIA status semantics, reduced-motion support, and a single `@keyframes ui-spinner-rotate` animation.

## 0.15.1

### Patch Changes

- [#1244](https://github.com/thisnick/agent-wechat/pull/1244) [`70d6a76`](https://github.com/thisnick/agent-wechat/commit/70d6a76ba0f5055e11132869684c92d48427ecc5) Thanks [@thisnick](https://github.com/thisnick)! - Include Simplified Chinese (`zh-CN`) UI translations for Red Packet inspection and opening from #1243.

## 0.15.0

### Minor Changes

- [#1241](https://github.com/thisnick/agent-wechat/pull/1241) [`3fc13c0`](https://github.com/thisnick/agent-wechat/commit/3fc13c03240f1b695b7160ae58b481bcd3b2d2b5) Thanks [@thisnick](https://github.com/thisnick)! - Add ordinary WeChat Red Packet inspection and opening across protocol, daemon HTTP API, CLI (`wx`), and desktop/web UI, following the official Linux 4.1.13.26 client (`receivewxhb`, `openwxhb`, and `qrydetailwxhb`, with status persisted to `redEnvelopeTable` in `general.db`):

  - **Protocol & profile**: Add `wechat_protocol::red_packets` (`receive_red_packet`, `open_red_packet`, `query_red_packet_detail`) and `wechat_profile::apply_red_packet_action_update`.
  - **HTTP API & SDK**: Add `GET /v1/accounts/{a}/messages/{id}/red-packet` (`read` scope) and `POST /v1/accounts/{a}/messages/{id}/red-packet/open` (`admin` scope), plus `redPacket()` and `openRedPacket()` on `NativeWeChatClient`.
  - **CLI**: Add `wx messages red-packet show` and `wx messages red-packet open`.
  - **Desktop & web UI**: Make ordinary Red Packet message bubbles interactive with a cover and receipt-details modal (including Open action, refusal/uncertain notices, claim records, and pagination), backed by stateful simulator fixtures.

  Verified live against WeChat Pay servers on Linux for direct one-to-one red packets (`receivewxhb`, `openwxhb`, `qrydetailwxhb`, repeat-open settlement, and `redEnvelopeTable` writeback); group lucky-draw and refusal paths are covered by unit and simulator tests.

## 0.14.3

### Patch Changes

- [#1236](https://github.com/thisnick/agent-wechat/pull/1236) [`055a311`](https://github.com/thisnick/agent-wechat/commit/055a311428ccab916a11a7f02026ca5e3cfec15f) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: right-align chat header action buttons again in 1:1 conversations after the clickable contact header identity button was introduced, and keep the 1:1 header avatar wrapper sized consistently on narrow screens and active call layouts.

- [#1234](https://github.com/thisnick/agent-wechat/pull/1234) [`18d66cb`](https://github.com/thisnick/agent-wechat/commit/18d66cb74cc39f0aeb01c35a430942b14e17ae41) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: keep conversations scrolled to the latest messages when images load and when sending new messages by preloading thumbnail previews before swapping out the loading skeleton, avoiding a brief error flash when cached assets start loading, and mounting each pending attachment as its own scroller item instead of an always-present empty placeholder.

## 0.14.2

### Patch Changes

- [#1232](https://github.com/thisnick/agent-wechat/pull/1232) [`f42b509`](https://github.com/thisnick/agent-wechat/commit/f42b50935479230b86249eb442c43d653be89196) Thanks [@thisnick](https://github.com/thisnick)! - Improve macOS desktop video streaming playback smoothness, audio/video sync, and cold-start latency across chat, Moments, and Favorites:

  - Replace the desktop custom `wxmedia://` scheme handler with an authenticated loopback HTTP/1.1 streaming proxy (`http://127.0.0.1:<port>/<token>/...`), keeping macOS `WKWebView`/`AVFoundation` on its native streaming HTTP pipeline without 4 MiB slice buffering or custom-scheme atom-walk storms, and cancelling upstream transfers immediately on seek or close.
  - Deduplicate concurrent cold video probes (singleflight) and cache ephemeral `ChannelsTicket` values in memory across sequential Channels resolutions, clearing them on logout or account stop.
  - Pipeline AES-128-ECB CDN (`/download`, `/downloadbig`, `/downloadstorage`, `/downloadstoragev4`) and Mars `cmd = 10005` Moments range reads across up to 4 concurrent slices, and stream direct-HTTPS Moments video ranges via `send_streaming_async`.

## 0.14.1

### Patch Changes

- [#1225](https://github.com/thisnick/agent-wechat/pull/1225) [`bc4e6bd`](https://github.com/thisnick/agent-wechat/commit/bc4e6bd994aeb6ff1c51147ef967a375d0091fc6) Thanks [@thisnick](https://github.com/thisnick)! - Stream both Channels and regular (non-Channels) videos on demand over HTTP Range across Chat messages, Moments, and Favorites, with consistent `HEAD`/`GET` metadata and `206 Partial Content` responses for macOS `WKWebView` and range-capable players.

  - `wechat-protocol` adds pure-Rust async byte-range readers: block-aligned AES-128-ECB + PKCS#7 range probing and streaming for chat (`/download`, `/downloadbig`), Favorites (`/downloadstorage`, `/downloadstoragev4`), and WeCom (`tp_media`) videos (`media::CdnRangeProbe`, `media::RangeUnsupported`, `media::CdnClient::{probe_media_range_async, stream_media_range_async, probe_favorite_range_async, stream_favorite_range_async}`, `media::{probe_tp_media_range_async, stream_tp_media_range_async}`), plus prefix-cached ISAAC-64 range probing and streaming for regular Moments videos (`moments::SnsVideoRangeProbe`, `moments::{probe_sns_video_range_cdn, stream_sns_video_range_cdn, probe_sns_video_range_https, stream_sns_video_range_https}`). Download endpoints (`/download*`) now also surface non-zero packed CDN `retcode` values carried inside HTTP 400 replies (such as `-5103017` expiry), leaving upload endpoints unchanged.
  - Unify Channels and regular video range planning across `/v1/accounts/{a}/media/{id}/content`, `/v1/accounts/{a}/moments/{id}/media/{index}/content`, and `/v1/accounts/{a}/favorites/{id}/channels/content` so `HEAD` and `GET` always report the same authoritative length, `Content-Type`, and `ETag`, every satisfiable `Range` request (including open-ended `bytes=0-` and non-faststart EOF `moov` seeks) returns `206 Partial Content`, and non-zero reads inside encrypted 128 KiB prefixes are served from the bounded in-memory decrypted prefix cache.
  - Keep verified cached files served directly from disk, never write unverified partial bytes to official profile paths or the sidecar store during streaming, clear ephemeral probe/prefix caches on logout/stop/disconnect/shutdown, and fall back to a complete verified download when a carrier rejects out-of-order ranges. **Storage behavior note:** unlike earlier releases that downloaded and persisted an uncached video before playback, streaming playback does not write watched videos to `cache/Sns/` or the official/sidecar media cache unless the user explicitly saves them (Download button / `wx` CLI) or a carrier falls back to a full download; unsaved videos re-stream from the CDN on replay and stop playing once the CDN link expires.
  - Update the client UI so Chat regular videos, Chat Channels cards, and Favorites videos stream immediately through `StreamingVideo` without waiting for a full transfer job, while explicit Download actions continue to save complete files cleanly.

## 0.14.0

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

- [#1201](https://github.com/thisnick/agent-wechat/pull/1201) [`58f98b5`](https://github.com/thisnick/agent-wechat/commit/58f98b5a62527482f505f29fc42628b91befdbe4) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: add Group Settings extras in Conversation details — edit or clear your private group remark (up to 256 UTF-8 bytes), toggle Save to contacts, publish or edit a text-only group announcement (up to 2,000 characters with persisted idempotency-key receipt recovery when `canMentionAll` is true), and open the on-demand Group QR code dialog with dynamic 7-day expiry, reusable `InfoPopover` progressive disclosure, PNG download, invite link copy when provided, refresh, and error recovery. The daemon's `/capabilities` response now advertises `remark`, `save_to_contacts`, and `set_announcement` in `groupMutations` along with `groupQrCode: true`.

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

- [#1201](https://github.com/thisnick/agent-wechat/pull/1201) [`24ffb44`](https://github.com/thisnick/agent-wechat/commit/24ffb444550ab614e9725d5637539cbe3ef337e0) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: fix three WeCom (`@openim`) contact and chat bugs:

  - Allow editing remarks on WeCom contacts that have a `privacyVersion` without Moments `privacy` settings, keeping Moments privacy controls hidden and settling remark saves cleanly when contact sync delivers the updated remark.
  - Accept `contact_mutation` operation receipts for WeCom direct-chat pin and mute changes (across `awaiting_contact_sync`, already-applied no-ops, and superseded edits) while keeping strict account, target, action and state validation.
  - Pass `groupId` when searching a WeCom (`@openim`) member from an ordinary `@chatroom` group (including from Conversation details' member list), and show a clear message when a WeCom lookup fails with `wecom_context_required`.

- Updated dependencies [[`ef73d81`](https://github.com/thisnick/agent-wechat/commit/ef73d812e4f3e14091e041e5f1c9d608cbf3409b), [`9fc31e0`](https://github.com/thisnick/agent-wechat/commit/9fc31e0bbab92644f84b159d01f30473d62a89a6), [`da833be`](https://github.com/thisnick/agent-wechat/commit/da833bef2925171472f98504af65caa8bb4f0ea6)]:
  - @agent-wechat/shared@3.8.0

## 0.13.4

### Patch Changes

- Updated dependencies [[`e40f381`](https://github.com/thisnick/agent-wechat/commit/e40f381a25edcc6bcff8541289bc979bd896c4cc), [`9e5b383`](https://github.com/thisnick/agent-wechat/commit/9e5b38351076076eb4b557291cda21d66b31b815), [`ffb7993`](https://github.com/thisnick/agent-wechat/commit/ffb7993e6568e52c8e27887035c6720cb199e9a5), [`e599643`](https://github.com/thisnick/agent-wechat/commit/e5996433cf47fe684f95a7e2e836de51e4091652), [`8125141`](https://github.com/thisnick/agent-wechat/commit/81251410aab09fa8b7aa568d71da9fcc23e8cb75), [`bc61597`](https://github.com/thisnick/agent-wechat/commit/bc615975fd73ca3bcaf59ab7532a5de8eb9c336a)]:
  - @agent-wechat/shared@3.7.0

## 0.13.3

### Patch Changes

- Updated dependencies [[`4173659`](https://github.com/thisnick/agent-wechat/commit/4173659756b3cbffc23738b5ce59f85c28f861b9), [`ec8ab90`](https://github.com/thisnick/agent-wechat/commit/ec8ab90793fbfdf812c918b860c60d36686aee38), [`4e27399`](https://github.com/thisnick/agent-wechat/commit/4e2739906067969b8174a16f1d4c30aebd043579)]:
  - @agent-wechat/shared@3.6.0

## 0.13.2

### Patch Changes

- Updated dependencies [[`d0a2bdf`](https://github.com/thisnick/agent-wechat/commit/d0a2bdf83961807e09422bdb1f01df923fb81fbb), [`fd9e1bb`](https://github.com/thisnick/agent-wechat/commit/fd9e1bbb101cbbed264a078c2ae8c4018bb9d337), [`fdd8e10`](https://github.com/thisnick/agent-wechat/commit/fdd8e10563b5d8c5d98df2ad05c80612ee13a257), [`4d8045f`](https://github.com/thisnick/agent-wechat/commit/4d8045fb2f02146ae95eeeb7e5875a29d1a1d8ec), [`4b37735`](https://github.com/thisnick/agent-wechat/commit/4b37735ed3275b493670dbca44edb1cd4af6de9c)]:
  - @agent-wechat/shared@3.5.0

## 0.13.1

### Patch Changes

- Updated dependencies [[`2b1476c`](https://github.com/thisnick/agent-wechat/commit/2b1476ca4480150c5c35b4a5f8b396a7c1cea983)]:
  - @agent-wechat/shared@3.4.0

## 0.13.0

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

- [#901](https://github.com/thisnick/agent-wechat/pull/901) [`2d013c9`](https://github.com/thisnick/agent-wechat/commit/2d013c9714de9324d208178e29c2dd37ae180f3d) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: let clicking the other person's avatar on incoming direct-message bubbles open their contact card, matching group chat avatar behavior (excluding system threads such as `filehelper` and own outgoing messages).

- [#1018](https://github.com/thisnick/agent-wechat/pull/1018) [`d4087f7`](https://github.com/thisnick/agent-wechat/commit/d4087f739147c2667f76411acc8b6d57d4954cfa) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: the ⋯ menu on a message no longer has a Download item, which was easy to confuse with the Download button on an image and made little sense on a text message. To download messages, choose Select messages and then Download.

- [#1016](https://github.com/thisnick/agent-wechat/pull/1016) [`874ee2a`](https://github.com/thisnick/agent-wechat/commit/874ee2a5391b6ee59adea9280dfcf92c29cf6589) Thanks [@thisnick](https://github.com/thisnick)! - Search everything marks its results `aria-busy` from typing until the WeChat lookup for that text answers, so assistive technology knows an "Add someone on WeChat" result may still appear.

- Updated dependencies [[`7f88ff5`](https://github.com/thisnick/agent-wechat/commit/7f88ff5c57f5f42c98431774140e2bbc83c6e5c2), [`2f80e18`](https://github.com/thisnick/agent-wechat/commit/2f80e18e696f1c9524199a718d86c7236976214a), [`5e9989d`](https://github.com/thisnick/agent-wechat/commit/5e9989d6079bda7ddc9ae07a4bdfae5a1599b8ff), [`576aa67`](https://github.com/thisnick/agent-wechat/commit/576aa67250c5cf83b3cb7c46eafd6d607350aba5), [`5b998a2`](https://github.com/thisnick/agent-wechat/commit/5b998a20b587814445cb14eb04e0dbf1bd53a478), [`170646c`](https://github.com/thisnick/agent-wechat/commit/170646c72e055155d585e0d56f10b8a95934a416), [`a0095b4`](https://github.com/thisnick/agent-wechat/commit/a0095b45b84fbc5ffc1efbc921690a1876cb81b5), [`c1ff5f0`](https://github.com/thisnick/agent-wechat/commit/c1ff5f0272e36335ebc16d405b81e5e86d9cc5db)]:
  - @agent-wechat/shared@3.3.0

## 0.13.0-beta.1

### Minor Changes

- [#996](https://github.com/thisnick/agent-wechat/pull/996) [`576aa67`](https://github.com/thisnick/agent-wechat/commit/576aa67250c5cf83b3cb7c46eafd6d607350aba5) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: show a Group Note (接龙) as a text bubble with its entry count below, and a shared Channels account as a contact card with its verified mark and a "Channels contact card" footer, without an add-contact action. Chat-list and quote previews read "[Group Note] title" and "[Channels contact card] name".

- [#997](https://github.com/thisnick/agent-wechat/pull/997) [`5b998a2`](https://github.com/thisnick/agent-wechat/commit/5b998a20b587814445cb14eb04e0dbf1bd53a478) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: add your entry to a Group Note from the "Join" link under it, in a dialog that shows the newest copy of the note, and start one from the "Group Note" button in a group's composer.

- [#1000](https://github.com/thisnick/agent-wechat/pull/1000) [`68b0890`](https://github.com/thisnick/agent-wechat/commit/68b0890f32403141e423e37f7f9831cbe83eb515) Thanks [@thisnick](https://github.com/thisnick)! - Pats (拍一拍) are received, shown, sent and recalled. A received pat, in a direct chat or a group, is stored the way the official client stores it, as a type 49 subtype 62 line, and no longer skipped. Reads give its sentence filled in with current names and a `summary` of kind `pat` (`fromId`, `pattedId`, `targetsSelf`, `template`, `suffix`); a group pat has no `senderId`. A pat never counts as unread and raises no desktop notification. Send one with `POST /sends` `{"kind": "pat", "threadId", "userId", "referenceMessageId"?}` or `wx messages send CHAT --pat USER [--pat-message MESSAGE]`; your own pat is stored from WeChat's reply. Recall your own pat within 120 seconds with the usual recall route. A recalled pat's row is deleted, as in the official client, and its `message.recalled` event says `removed: true`. The desktop app shows pats as centred grey lines, with "Pat" on a member's avatar menu and "Recall" on your own pat for two minutes. OpenClaw keeps pats in history but never starts a turn for one.

- [#994](https://github.com/thisnick/agent-wechat/pull/994) [`c1ff5f0`](https://github.com/thisnick/agent-wechat/commit/c1ff5f0272e36335ebc16d405b81e5e86d9cc5db) Thanks [@thisnick](https://github.com/thisnick)! - A received file now replaces its upload notice in place, as the official client does, instead of showing as a second message. While the sender uploads, the notice reads `[File uploading] name` with `summary.size`, the chat list shows `[File] name`, and asking for its attachment returns `file_upload_pending` (409). When the file arrives, the same message ID becomes the file, the chat keeps its place and unread count, and the daemon emits `message.updated` with `change: "file_upload_completed"`. A notice whose file arrived first, or in the same sync, or that is delivered again after its file, is dropped; when the file was already saved or was recalled first, the notice is deleted and announced with `change: "file_upload_removed"`; a file that names a message that isn't a notice is skipped with its raw bytes kept; a recall aimed at the replaced notice within 300 seconds reaches the file. Only new messages are reconciled: notices already saved stay as they are.

  The client shows a file still uploading as a file card marked "Uploading…" with no actions, which turns into the normal file card. `wx messages list` prints the notice's size. OpenClaw never starts a turn for the notice and takes in the completed file as one incoming file.

  `wechat-profile` gains `apply_file_upload_completion` with `FileUploadCompletion`, which overwrites an upload-notice row with its file, and `apply_file_upload_notice_removal`.

### Patch Changes

- Updated dependencies [[`7f88ff5`](https://github.com/thisnick/agent-wechat/commit/7f88ff5c57f5f42c98431774140e2bbc83c6e5c2), [`576aa67`](https://github.com/thisnick/agent-wechat/commit/576aa67250c5cf83b3cb7c46eafd6d607350aba5), [`5b998a2`](https://github.com/thisnick/agent-wechat/commit/5b998a20b587814445cb14eb04e0dbf1bd53a478), [`170646c`](https://github.com/thisnick/agent-wechat/commit/170646c72e055155d585e0d56f10b8a95934a416), [`c1ff5f0`](https://github.com/thisnick/agent-wechat/commit/c1ff5f0272e36335ebc16d405b81e5e86d9cc5db)]:
  - @agent-wechat/shared@3.3.0-beta.1

## 0.13.0-beta.0

### Minor Changes

- [#943](https://github.com/thisnick/agent-wechat/pull/943) [`a490d89`](https://github.com/thisnick/agent-wechat/commit/a490d89469fe3ca6c99021f787453bef4de58009) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: show a forwarded chat history (Combine and Forward) as a card with its title and first lines, and open it in a viewer that lists each forwarded message with its sender and time. Images and videos show their thumbnails and open full size, files offer the usual Download action, links open their address, a nested chat history opens on its own screen with a way back, and other items show a labeled row. Unavailable, expired and failed copies say so plainly. The simulator's `receive_media` control takes `kind: "chat_history"` to deliver one with downloadable item media.

- [#921](https://github.com/thisnick/agent-wechat/pull/921) [`a0095b4`](https://github.com/thisnick/agent-wechat/commit/a0095b45b84fbc5ffc1efbc921690a1876cb81b5) Thanks [@thisnick](https://github.com/thisnick)! - Add multi-select message download across the native daemon, HTTP API, `wx` CLI, shared SDK, Tauri desktop app, and client UI.

  - Daemon & HTTP API: add ephemeral `/v1/accounts/{account}/downloads/preview`, `/downloads`, `/downloads/{id}`, and `/downloads/{id}/content` routes (with `capabilities.messageDownload: true`) that keep zero state in `control.sqlite`, default to `original` quality with automatic fallback to the best available copy, stream single-item selections as raw files, and stream multi-item selections as ZIP archives (`messages.txt`, `manifest.json`, and numbered media files) in constant memory.
  - CLI: add `wx messages download` (`--dry-run`, `--standard`, `--cached-only`, `--format zip|dir`, `--output`, `--detach`, `--wait`) and `wx messages downloads <get|save|cancel>`.
  - Desktop & Client UI: generalize multi-select to allow selecting downloadable messages including voice notes and WeCom cards, add a Download button and Preview/Progress dialog (showing estimated or unknown sizes, original-file toggle ON by default, and automatic fallback notices), and stream ready downloads directly from the desktop hub to disk without buffering bytes in WebView memory.

### Patch Changes

- [#901](https://github.com/thisnick/agent-wechat/pull/901) [`2d013c9`](https://github.com/thisnick/agent-wechat/commit/2d013c9714de9324d208178e29c2dd37ae180f3d) Thanks [@thisnick](https://github.com/thisnick)! - Client UI: let clicking the other person's avatar on incoming direct-message bubbles open their contact card, matching group chat avatar behavior (excluding system threads such as `filehelper` and own outgoing messages).

- Updated dependencies [[`2f80e18`](https://github.com/thisnick/agent-wechat/commit/2f80e18e696f1c9524199a718d86c7236976214a), [`5e9989d`](https://github.com/thisnick/agent-wechat/commit/5e9989d6079bda7ddc9ae07a4bdfae5a1599b8ff), [`a0095b4`](https://github.com/thisnick/agent-wechat/commit/a0095b45b84fbc5ffc1efbc921690a1876cb81b5)]:
  - @agent-wechat/shared@3.3.0-beta.0

## 0.12.0

### Minor Changes

- [#895](https://github.com/thisnick/agent-wechat/pull/895) [`6079662`](https://github.com/thisnick/agent-wechat/commit/60796628588e7c9a96d868caf94791d6faf843ac) Thanks [@thisnick](https://github.com/thisnick)! - Sort contacts, groups, and group members alphabetically (with Chinese pinyin support) across the native daemon, CLI, and client UI, and close remaining pinyin projection gaps:

  - Native daemon & crates: sort paginated `/contacts`, `/groups`, and `/groups/{id}/members` views in `wechat-core` using stored official pinyin columns (`remark_quan_pin`, `remark_pin_yin_initial`, `quan_pin`, `pin_yin_initial`) with an in-memory Hanzi-to-pinyin fallback for room display names and rows without stored pinyin, placing letters and Chinese pinyin before digits and symbols (`#`) while keeping encrypted pagination cursors stable across renames.
  - Protocol & group projection: add `decode_group_member_pinyin` / `GroupMemberPinyin` in `wechat-protocol` and persist server-supplied member nickname pinyin from CGI 119/120 replies, clear stale group pinyin on rename (`op27`) until server sync updates it, add `ProfileReader::contact_pinyin` / `ContactPinyin` in `wechat-profile`, and populate server-format pinyin in `wechat-simulator`.
  - Client UI: preserve backend alphabetical order across the Contacts tab, pickers, group member lists, and OmniSearch (including when enriching saved contacts with matching contact requests), and apply consistent letter-before-symbol pinyin sorting to OmniSearch's merged "Other people" section.

### Patch Changes

- [#887](https://github.com/thisnick/agent-wechat/pull/887) [`01eca58`](https://github.com/thisnick/agent-wechat/commit/01eca58a594628858055a336c68efdd2f4bff6fe) Thanks [@thisnick](https://github.com/thisnick)! - - OpenClaw: deliver incoming contact cards (types `42`, `66`, and `67`) to the agent and group chat history with their display-safe card details (WeChat ID, username, verification, organization, certification info, and region), keep custody rechecks stable across per-read `recipientRef` rotation, and align `49/40` forwarded chat-history stub read-receipt and history tool handling with `49/19`.
  - Client UI: let clicking another member's avatar in a group chat open their contact card directly (resolving uncached group member metadata when needed), and fix contact card message avatars being vertically clipped by the outer message avatar margin rule.

## 0.11.0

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

- [#874](https://github.com/thisnick/agent-wechat/pull/874) [`d7fef16`](https://github.com/thisnick/agent-wechat/commit/d7fef16e3ac5db084d0e00bac62f90e2ae20fc75) Thanks [@thisnick](https://github.com/thisnick)! - List only eligible saved contacts in the group add-member and new-chat pickers, and let clicking any other member in group details open their shared contact card.

## 0.10.0

### Minor Changes

- [#859](https://github.com/thisnick/agent-wechat/pull/859) [`477e352`](https://github.com/thisnick/agent-wechat/commit/477e3522b5b3b913eb21db55ecccba75f0ad0734) Thanks [@thisnick](https://github.com/thisnick)! - Replace the fixed-size video call popup with a full-app call stage that resizes with the window. Add a resizable Split Chat mode that shows the real conversation beside the video stage (or stacked vertically on narrow screens), an upgraded Pop out mode with corner snapping, resizing, aspect-aware portrait/landscape framing, and a context-aware return chip when browsing other chats, plus ambient portrait framing and zero-flicker Fullscreen.

### Patch Changes

- Updated dependencies [[`40c6e43`](https://github.com/thisnick/agent-wechat/commit/40c6e4340ff393b7cc8073f32fdea9a814a17955)]:
  - @agent-wechat/shared@3.2.0

## 0.9.0

### Minor Changes

- [#823](https://github.com/thisnick/agent-wechat/pull/823) [`7e67599`](https://github.com/thisnick/agent-wechat/commit/7e6759949e4df6b51f59788a1577e2aec3bf39fd) Thanks [@thisnick](https://github.com/thisnick)! - Messages being sent look like the messages they become: photos and videos show at once with a progress ring and a cancel button, and words appear only when a send fails or can't be confirmed.

### Patch Changes

- [#811](https://github.com/thisnick/agent-wechat/pull/811) [`f86a229`](https://github.com/thisnick/agent-wechat/commit/f86a2299b8164f18db8784792c79b3ed0dd604fb) Thanks [@teest114514](https://github.com/teest114514)! - A sent attachment's "Accepted" bubble no longer comes back after its message has loaded.

## 0.8.1

### Patch Changes

- [#802](https://github.com/thisnick/agent-wechat/pull/802) [`141129c`](https://github.com/thisnick/agent-wechat/commit/141129c3c39dcdb70e32ac195776b268098481e7) Thanks [@thisnick](https://github.com/thisnick)! - Received stickers download from every sticker CDN host in the official client's approved list, plus the emoticon path on `mmbiz.qpic.cn`. These stickers previously failed with `sticker_source_not_allowed`.

  - Any path: `snsvideo.hk.wechat.com`, `snsvideo.c2c.qq.com.cn`, `wxapp.tc.qq.com.cn`, `wxappthumb.tc.qq.com` and `wxappthumb.tc.qq.com.cn`.
  - The numeric `/<region>/<id>/stodownload` path only, like `vweixinf.tc.qq.com`: `weixinf.tc.qq.com`, `vweixinthumb.tc.qq.com` and their `.com.cn` names.
  - `mmbiz.qpic.cn/mmemoticon/<id>/<digits>` only.

  A failed sticker download can be requested again, as images and voice notes already could: a new transfer request starts a fresh download instead of returning the failed job. Failed image, voice note and sticker assets now report `retryable: true`. The desktop and web client show **Retry** for them, and the OpenClaw media tools start the fresh download instead of reporting the old failure. Inbound message delivery still reports the earlier failure without fetching again. **Retry** also reruns a cancelled download. Automatic downloads no longer restart a download that already failed or was cancelled.

## 0.8.0

### Minor Changes

- [#791](https://github.com/thisnick/agent-wechat/pull/791) [`2fd87b7`](https://github.com/thisnick/agent-wechat/commit/2fd87b7d4395e7e31446d6fdfa9c7bd03381b226) Thanks [@thisnick](https://github.com/thisnick)! - Add a typed `summary` (`MessageSummary`) field to messages, embedded quotes, and thread previews, with localized read-only UI cards and OpenClaw formatting while keeping plain-text `body` fallbacks.

### Patch Changes

- [#779](https://github.com/thisnick/agent-wechat/pull/779) [`6743768`](https://github.com/thisnick/agent-wechat/commit/67437687fd96e5072e21e47bfb6667e68d26f466) Thanks [@teest114514](https://github.com/teest114514)! - Share a single `IntersectionObserver` across avatar components with per-key subscriptions and `memo` to avoid full-list rerenders, evict idle offscreen avatar object URLs while pinning visible ones, and add short backoff on temporary cached-avatar fetch failures.

- [#787](https://github.com/thisnick/agent-wechat/pull/787) [`4a35374`](https://github.com/thisnick/agent-wechat/commit/4a35374f38d332d0b2861b321798c987f8890cf2) Thanks [@thisnick](https://github.com/thisnick)! - Speed up desktop call startup and keep controls responsive by moving audio and camera opening/switching off the main call actor, showing live full-stage self-view with a working camera toggle while ringing, and scoping media teardown to each call.

- [#787](https://github.com/thisnick/agent-wechat/pull/787) [`3b58428`](https://github.com/thisnick/agent-wechat/commit/3b58428674349d81474f7f269e741c6f2b64f4e8) Thanks [@thisnick](https://github.com/thisnick)! - Reduce desktop video call and camera preview CPU and memory usage by streaming frames over binary IPC and pausing video rendering while the window is hidden or minimized while audio continues playing.

- [#782](https://github.com/thisnick/agent-wechat/pull/782) [`81b1270`](https://github.com/thisnick/agent-wechat/commit/81b12704ad05770d3b43f3fc6fe341da3b8a1e24) Thanks [@teest114514](https://github.com/teest114514)! - Retry bodyless desktop hub `GET`/`HEAD` reads once after a brief transport disconnect without retrying mutations, uploads, or timeouts. Watch the bundled local hub process directly so unexpected exits, clean stops, port conflicts, and official WeChat conflicts surface a `Troubleshoot` link to a dedicated Troubleshoot section in Desktop settings (with manual Start, Restart, Stop, Cancel, and issue-reporting controls instead of silent auto-restarts), while keeping Settings, hub switching, and Quit responsive during slow startups.

- [#780](https://github.com/thisnick/agent-wechat/pull/780) [`dcf919d`](https://github.com/thisnick/agent-wechat/commit/dcf919da636b6c53fb855946c380aa206073f1da) Thanks [@teest114514](https://github.com/teest114514)! - When sticker pack thumbnails fail, share one pack download per account and pack to show the original stickers.

- Updated dependencies [[`2fd87b7`](https://github.com/thisnick/agent-wechat/commit/2fd87b7d4395e7e31446d6fdfa9c7bd03381b226)]:
  - @agent-wechat/shared@3.1.0

## 0.7.3

### Patch Changes

- [#748](https://github.com/thisnick/agent-wechat/pull/748) [`4f821a4`](https://github.com/thisnick/agent-wechat/commit/4f821a44c264e92bfcebf1ad5adf5981dfb48720) Thanks [@teest114514](https://github.com/teest114514)! - Stream desktop HTTP proxy uploads as raw binary Tauri IPC chunks instead of JSON byte arrays, and stream responses as binary frames instead of base64 strings.

- [#747](https://github.com/thisnick/agent-wechat/pull/747) [`18f18dc`](https://github.com/thisnick/agent-wechat/commit/18f18dcbd87f896106d7371ff0d65374a01dd84f) Thanks [@teest114514](https://github.com/teest114514)! - Keep cached media and avatar recency metadata separate from their file bytes so opening a cached image, video, or avatar does not write its contents back to disk or load full payloads for cache stats and eviction. Local cache storage is upgraded to a new schema version (waiting up to 3 seconds if another open tab holds the previous version); installing an earlier version afterwards turns off local cache persistence (including reading saved drafts and pending-send receipts) until app data is cleared or you upgrade again.

## 0.7.2

### Patch Changes

- [#707](https://github.com/thisnick/agent-wechat/pull/707) [`7889f30`](https://github.com/thisnick/agent-wechat/commit/7889f30a981f0625a1858b0e7fc3566374349769) Thanks [@thisnick](https://github.com/thisnick)! - Fix the voice note player in Safari and the macOS app, where the overflow (»)
  button could be drawn on top of the play button. WebKit doesn't always lay out
  its native media controls again after the media loads or after the page returns
  from the background, so the voice player now makes WebKit redo that layout. Removes
  the font override from the previous attempt, which had no visible effect.

## 0.7.1

### Patch Changes

- [#696](https://github.com/thisnick/agent-wechat/pull/696) [`e30326b`](https://github.com/thisnick/agent-wechat/commit/e30326b94aa3cc4589fa1cbfa3d7c9b764a02ade) Thanks [@thisnick](https://github.com/thisnick)! - Fix the voice message player's layout in the macOS app and Safari, where the time labels overlapped the progress bar and the play button rendered incorrectly.

## 0.7.0

### Minor Changes

- [#644](https://github.com/thisnick/agent-wechat/pull/644) [`2169084`](https://github.com/thisnick/agent-wechat/commit/2169084b5938fc04e7b667135ed0ac80aff3c10d) Thanks [@thisnick](https://github.com/thisnick)! - Add direct and group voice and video calling to the browser client UI. Conversations now expose voice and video call triggers in the chat header and details panel, an anchored pre-call camera preview popover, a group member call picker, an in-chat active conference join bar, a non-blocking incoming call toast with a looping synthesized ringtone, a docked voice strip, draggable picture-in-picture, and a Theater and full-screen video stage with an in-call chat and participant drawer. Also adds ticket-authenticated WebSocket upgrade proxying in the preview launcher (`connect.mjs`) and visual review scenes covering the calling screens. Desktop keeps calling disabled until the native Tauri bridge lands.

- [#659](https://github.com/thisnick/agent-wechat/pull/659) [`7e7e3ba`](https://github.com/thisnick/agent-wechat/commit/7e7e3bab2f4b4921cd5e7c32bb4b4ee7c8fd84e4) Thanks [@thisnick](https://github.com/thisnick)! - Add a non-intrusive two-step feedback and GitHub star prompt in the client UI after 3 distinct active days and 15 sent messages once the window is idle, along with permanent Star on GitHub and Report an issue links in Settings. The issue link opens the bug report template pre-filled with the app version and platform only.

### Patch Changes

- [#653](https://github.com/thisnick/agent-wechat/pull/653) [`e70b27a`](https://github.com/thisnick/agent-wechat/commit/e70b27ae1286fcdae13a79cce1b54908e8acacf1) Thanks [@thisnick](https://github.com/thisnick)! - Expand oversized merged-forward chat history cards arriving as app message subtype `40` (`49:40`) in place, and show an explicit unavailable fallback when expansion cannot complete.

  - Add CGI `221` (`downloadappattach`) chunked download support to `wechat-protocol` (`AppAttachRequest`, `AppAttachChunk`, `download_app_attach_chunk`, `Service::AppAttachment`) and in-place subtype-`40` expansion updates to `wechat-profile` (`AppMessageExpansion`, `apply_app_message_expansion`).
  - Automatically download and expand incoming `49:40` messages in `wechat-core`, rewriting the official `Msg_*` row to its inner subtype (such as `49:19`) and emitting `message.updated` if a later retry succeeds after an initial failure.
  - Render unexpanded `49:40` forwarded cards with an explicit `[Chat History unavailable]` fallback instead of `body: null` across the daemon API, OpenClaw extension, and browser client UI, and allow quoting expanded `49:19` cards up to the 1 MiB forwarded-XML limit.

- [#648](https://github.com/thisnick/agent-wechat/pull/648) [`3c7803d`](https://github.com/thisnick/agent-wechat/commit/3c7803d82c7f0c5156543c358b370c5f1aedbe7f) Thanks [@thisnick](https://github.com/thisnick)! - Add native Desktop voice and video calling backed by `wechat-call-client`, `wechat-audio`, and the bundled `ffmpeg` binary, including Tauri IPC media channels, live camera preview and self-view, bundled `AgentWechatSoftRing.wav` ringtone, macOS camera/microphone entitlements and usage descriptions, and passive OS incoming-call and group-call notification coordination. Also fail closed on macOS when no camera is reported by FFmpeg instead of falling back to AVFoundation index `0` (which can be a screen capture device), and suppress Windows console windows for FFmpeg subprocesses in both Desktop and `wx`.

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

- Updated dependencies [[`e70b27a`](https://github.com/thisnick/agent-wechat/commit/e70b27ae1286fcdae13a79cce1b54908e8acacf1), [`d74e89f`](https://github.com/thisnick/agent-wechat/commit/d74e89f2f5ed5258eba62aa2288059a911edf0d7)]:
  - @agent-wechat/shared@3.0.0

## 0.7.0-beta.3

### Patch Changes

- [#677](https://github.com/thisnick/agent-wechat/pull/677) [`a579b45`](https://github.com/thisnick/agent-wechat/commit/a579b45aaff49667423eba8d5a3ddd7ce9b41df3) Thanks [@thisnick](https://github.com/thisnick)! - Show the full uncropped local camera frame in pre-call video previews, in-call self-view overlays, and conference self tiles (`object-fit: contain`) and adapt preview and self-view container proportions for portrait cameras (such as macOS Center Stage cameras capturing 9:16 portrait video) so the preview matches what is transmitted.

## 0.7.0-beta.2

### Patch Changes

- [#663](https://github.com/thisnick/agent-wechat/pull/663) [`a36a58f`](https://github.com/thisnick/agent-wechat/commit/a36a58fbc79e51ca3c54320c0e557294a2b86aef) Thanks [@thisnick](https://github.com/thisnick)! - Improve native video calling across desktop UI, `wx calls`, and daemon transcoding:

  - Render local self-capture directly inside the local participant's conference grid tile (with local speaking, mute, and camera indicators), hide the redundant corner self-view overlay when the self tile is visible, avoid duplicating the local participant in the conference roster drawer, and raise desktop self-view resolution to 640x480 without `-fflags nobuffer` IDR drops.
  - Fix incoming transcoded MJPEG video stalling on `Waiting for video...` under FFmpeg 7.1/8.0 (such as Homebrew FFmpeg on macOS) by explicitly converting MJPEG encoder frames to full-range YUV (`out_range=full`, `-strict unofficial -pix_fmt yuv420p -color_range pc`), forwarding control-socket track events into `wx calls` video reception, and using per-track latest-frame decoding. Also normalize WebSocket close teardown errors so `wx calls` does not print raw `Sending after closing is not allowed` errors.
  - Reduce desktop video lag, choppiness, and macroblocking by dropping unreferenced P-frames after packet/queue loss until the next IDR keyframe (including carrying eviction drop flags across multi-packet RSM reassembly), replacing the 16-frame FIFO JPEG transcoder buffer with a latest-frame slot and AUD frame flushing, keeping receive queues shallow for independent JPEG frames (2) while preserving deeper bursts for inter-frame H.264/H.265 tracks (16), skipping SQLite `spawn_blocking` grant lookups for owner bearer tokens on media frames, pacing desktop WebView JPEG IPC with `requestAnimationFrame` acknowledgements, and deduplicating steady-state audio level updates.

## 0.7.0-beta.1

### Minor Changes

- [#659](https://github.com/thisnick/agent-wechat/pull/659) [`7e7e3ba`](https://github.com/thisnick/agent-wechat/commit/7e7e3bab2f4b4921cd5e7c32bb4b4ee7c8fd84e4) Thanks [@thisnick](https://github.com/thisnick)! - Add a non-intrusive two-step feedback and GitHub star prompt in the client UI after 3 distinct active days and 15 sent messages once the window is idle, along with permanent Star on GitHub and Report an issue links in Settings. The issue link opens the bug report template pre-filled with the app version and platform only.

### Patch Changes

- [#653](https://github.com/thisnick/agent-wechat/pull/653) [`e70b27a`](https://github.com/thisnick/agent-wechat/commit/e70b27ae1286fcdae13a79cce1b54908e8acacf1) Thanks [@thisnick](https://github.com/thisnick)! - Expand oversized merged-forward chat history cards arriving as app message subtype `40` (`49:40`) in place, and show an explicit unavailable fallback when expansion cannot complete.

  - Add CGI `221` (`downloadappattach`) chunked download support to `wechat-protocol` (`AppAttachRequest`, `AppAttachChunk`, `download_app_attach_chunk`, `Service::AppAttachment`) and in-place subtype-`40` expansion updates to `wechat-profile` (`AppMessageExpansion`, `apply_app_message_expansion`).
  - Automatically download and expand incoming `49:40` messages in `wechat-core`, rewriting the official `Msg_*` row to its inner subtype (such as `49:19`) and emitting `message.updated` if a later retry succeeds after an initial failure.
  - Render unexpanded `49:40` forwarded cards with an explicit `[Chat History unavailable]` fallback instead of `body: null` across the daemon API, OpenClaw extension, and browser client UI, and allow quoting expanded `49:19` cards up to the 1 MiB forwarded-XML limit.

- [#654](https://github.com/thisnick/agent-wechat/pull/654) [`cb66b2f`](https://github.com/thisnick/agent-wechat/commit/cb66b2f41cc87b195d3b0a5266c8f30a7fa3668e) Thanks [@thisnick](https://github.com/thisnick)! - Match the gap between the voice and video call buttons in the chat header to the rest of the header toolbar across desktop, narrow, and compact layouts. Also drain all ready nonblocking PulseAudio mainloop events per audio poll on Linux so multiplexed capture and playback do not stall into playback queue overflows.

- [#656](https://github.com/thisnick/agent-wechat/pull/656) [`69b4718`](https://github.com/thisnick/agent-wechat/commit/69b47185d9980ef1a9fb40c722727a2d11048ef0) Thanks [@thisnick](https://github.com/thisnick)! - Chinese: use state wording (`麦克风已开`, `摄像头已开`, `摄像头已关`, `扬声器已关`) for call device toggles and status labels instead of action verbs (`开启…`/`关闭…`), and translate the contact/search `Message` action button as `发消息`.

- [#661](https://github.com/thisnick/agent-wechat/pull/661) [`c38356d`](https://github.com/thisnick/agent-wechat/commit/c38356da36129e6dc5fc8323d1afc5c81575d00c) Thanks [@thisnick](https://github.com/thisnick)! - Fix video calling orientation, conference join/create reliability, local preview smoothness, incoming CLI/transcoded video recovery, and OpenClaw call-end media teardown:

  - Pre-rotate outgoing call video 90° CCW across native capture (`LocalVideoCapture`), browser WebCodecs H.264, and daemon TX transcoding while signaling wire `orientation = 1` (+90° CW) in both `EncFecHeader` and `workMode = 3` virtual-frame metadata packets (`pkg_seq = 0`, `hdr[12] = 0x07`, `hdr[15] = 0x00`, `VideoPktExtHeader` fields `1..=9` and `16` with `f2 = 0`), with desktop `SelfViewDecoder` undoing the rotation for upright local self-view so outgoing video displays upright on Android, iOS/iPadOS, Official Linux, and native clients.
  - Fix conference media mutex starvation by releasing the conference roster lock before media encoding/decoding and UDP reads, allow `connected()` to race ahead of `Admitted` without regressing state, accept initial `sequence = 0` and proto3-omitted zero values in `AVMemberList`, preserve conference `video_flags = 100`, add periodic UDP relay check-in retransmits and bounded `SubscribeVideo` retries, and hide the desktop self-view corner tile until the call is connected.
  - Reduce desktop camera preview and in-call self-view lag with event-driven drop-oldest MJPEG capture (`480x360 @ 24 fps`, `-fflags nobuffer -flags low_delay`), low-latency single-threaded `SelfViewDecoder` without `fps=10` rate-conversion buffering, and single-in-flight `createImageBitmap` canvas coalescing.
  - Prevent incoming transcoded video (`wx calls monitor` / JPEG clients) from stalling on `Waiting for video...` by caching codec parameter sets (`VPS`/`SPS`/`PPS`), requiring parameter sets before latching the keyframe gate, resetting exited or stalled FFmpeg transcoders, upgrading `wechat-calls` JPEG extraction to segment-aware marker scanning, tracking the peer's observed `stream_id` for `IRequest`, and sending bounded initial keyframe requests.
  - Avoid spurious `needs_review` escalation in OpenClaw `CallsService` when `media_closed` races slightly ahead of a concurrent `call.state(ended)` control event.

- Updated dependencies [[`e70b27a`](https://github.com/thisnick/agent-wechat/commit/e70b27ae1286fcdae13a79cce1b54908e8acacf1)]:
  - @agent-wechat/shared@3.0.0-beta.1

## 0.7.0-beta.0

### Minor Changes

- [#644](https://github.com/thisnick/agent-wechat/pull/644) [`2169084`](https://github.com/thisnick/agent-wechat/commit/2169084b5938fc04e7b667135ed0ac80aff3c10d) Thanks [@thisnick](https://github.com/thisnick)! - Add direct and group voice and video calling to the browser client UI. Conversations now expose voice and video call triggers in the chat header and details panel, an anchored pre-call camera preview popover, a group member call picker, an in-chat active conference join bar, a non-blocking incoming call toast with a looping synthesized ringtone, a docked voice strip, draggable picture-in-picture, and a Theater and full-screen video stage with an in-call chat and participant drawer. Also adds ticket-authenticated WebSocket upgrade proxying in the preview launcher (`connect.mjs`) and visual review scenes covering the calling screens. Desktop keeps calling disabled until the native Tauri bridge lands.

### Patch Changes

- [#648](https://github.com/thisnick/agent-wechat/pull/648) [`3c7803d`](https://github.com/thisnick/agent-wechat/commit/3c7803d82c7f0c5156543c358b370c5f1aedbe7f) Thanks [@thisnick](https://github.com/thisnick)! - Add native Desktop voice and video calling backed by `wechat-call-client`, `wechat-audio`, and the bundled `ffmpeg` binary, including Tauri IPC media channels, live camera preview and self-view, bundled `AgentWechatSoftRing.wav` ringtone, macOS camera/microphone entitlements and usage descriptions, and passive OS incoming-call and group-call notification coordination. Also fail closed on macOS when no camera is reported by FFmpeg instead of falling back to AVFoundation index `0` (which can be a screen capture device), and suppress Windows console windows for FFmpeg subprocesses in both Desktop and `wx`.

- Updated dependencies [[`d74e89f`](https://github.com/thisnick/agent-wechat/commit/d74e89f2f5ed5258eba62aa2288059a911edf0d7)]:
  - @agent-wechat/shared@3.0.0-beta.0

## 0.6.1

### Patch Changes

- [#621](https://github.com/thisnick/agent-wechat/pull/621) [`7adb228`](https://github.com/thisnick/agent-wechat/commit/7adb228e5fbafd7c55220f260a5b5a18fa586e08) Thanks [@thisnick](https://github.com/thisnick)! - The app no longer signs in again on its own after WeChat signs an account out. When that happens while the account's chats are open, the sign-in screen now waits with **Sign in** and **Sign in with a QR code instead**. Before, it started a sign-in at once, which on a trusted computer can finish without the phone, even if you had just signed in somewhere else on purpose. Opening the account from the account list still signs in right away.

  The sign-in screen also no longer stops on "This profile has an operation in progress" right after a sign-in succeeds. The hub refuses a new sign-in for a few seconds while the account's first sync runs. The screen now says the account is still finishing other work, tries again on its own, and opens the chats as soon as the account is signed in.

- [#612](https://github.com/thisnick/agent-wechat/pull/612) [`309f731`](https://github.com/thisnick/agent-wechat/commit/309f73192979ddf6f90eb870d34509b9cf617e59) Thanks [@thisnick](https://github.com/thisnick)! - When signing in to an existing account fails, or its phone prompt goes unanswered or is declined, without showing a QR code, the sign-in screen now offers **Sign in with a QR code instead** under **Try again**. It skips the saved sign-in and shows a QR code for the same account, so the account keeps its chats, like `wx auth login --force-qr`. Before, **Try again** only repeated the saved sign-in, and **Add WeChat account** created a new, empty account.

  A failed sign-in's result now names the step WeChat refused and the code it returned, in `service` and `serviceCode`, when WeChat returned one. The sign-in screen shows them on a **Details** line.

## 0.6.0

### Minor Changes

- [#602](https://github.com/thisnick/agent-wechat/pull/602) [`2b26e58`](https://github.com/thisnick/agent-wechat/commit/2b26e582f77af1f95fd3868bf449f5c4acaffd85) Thanks [@thisnick](https://github.com/thisnick)! - Contact cards show and edit your remark for a friend. The card names the contact by the remark, with their nickname and WeChat ID below it. Friend edits now save on their own: privacy right after a change, the remark once you stop typing or leave the field. Several changes in a row save one after another without Save buttons. Each field shows its own state beside its heading (saving, syncing with WeChat, saved, not saved with Retry, or not confirmed with Check) instead of a banner at the bottom of the card. The remark and privacy explanations open from info buttons. Editing needs account administrator access.

### Patch Changes

- [#607](https://github.com/thisnick/agent-wechat/pull/607) [`24ce64b`](https://github.com/thisnick/agent-wechat/commit/24ce64b39f00b681084fea8a949741480ec07054) Thanks [@thisnick](https://github.com/thisnick)! - The contact card keeps contact data and remark and privacy saves in TanStack Query. Behavior is unchanged: a reloading contact stays on screen, edits save one after another, and a save whose outcome is unknown is checked before it is retried.

- [#598](https://github.com/thisnick/agent-wechat/pull/598) [`eabe990`](https://github.com/thisnick/agent-wechat/commit/eabe990b84a677d7c2faab7aa6aac30a710b8ec9) Thanks [@thisnick](https://github.com/thisnick)! - Read relationship privacy with contact details and lists using account read access. Open contact cards using those settings, refresh details and privacy together, and preserve unsaved changes when a newer saved version arrives. Privacy edits still require account administrator access.

- Updated dependencies [[`eabe990`](https://github.com/thisnick/agent-wechat/commit/eabe990b84a677d7c2faab7aa6aac30a710b8ec9)]:
  - @agent-wechat/shared@2.2.0

## 0.5.0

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

- Updated dependencies [[`cc1f5f1`](https://github.com/thisnick/agent-wechat/commit/cc1f5f1b51e04547cb4e2652ee9189fd3432c998), [`6de620e`](https://github.com/thisnick/agent-wechat/commit/6de620ee73cc3fad4d2e974f8cb448e4facbe509), [`8208b47`](https://github.com/thisnick/agent-wechat/commit/8208b474e2794561f74dafd9d58088c120adedb0)]:
  - @agent-wechat/shared@2.1.0

## 0.4.3

### Patch Changes

- [#553](https://github.com/thisnick/agent-wechat/pull/553) [`d0e0e7d`](https://github.com/thisnick/agent-wechat/commit/d0e0e7d483b1d7d78d1f0f152a17f05de2e3d963) Thanks [@thisnick](https://github.com/thisnick)! - The message box's **Original media quality** choice now also covers images. When it is checked, each staged image is sent with a full-resolution original as well as the compressed copy, as each staged video already includes its unchanged file. The choice appears whenever an image or video is staged, and its help explains what it adds for each. Standard image sends are unchanged.

## 0.4.2

### Patch Changes

- [#495](https://github.com/thisnick/agent-wechat/pull/495) [`7bcef20`](https://github.com/thisnick/agent-wechat/commit/7bcef20d8c3c0e8fa7b57e438b32f7c929b9469a) Thanks [@thisnick](https://github.com/thisnick)! - Fix adding larger custom stickers by splitting encrypted upload requests across transport records. Preserve collection revision headers in the desktop app so moving and removing Saved stickers reaches the daemon with the required precondition.

  Make Add to Saved use one primary Add button, show saving progress, and return to Saved after successful imports. Keep partial failures open for retry without resubmitting completed items.

  Simplify import review to previews and file selection by removing fit, start and duration controls.

  Accept verified complete-upload acknowledgements when adding previously uploaded stickers again. Show sticker job failures separately from connection errors, and show the dragged sticker and its drop position while reordering Saved. Keep edit controls still instead of jiggling.

## 0.4.1

### Patch Changes

- [#453](https://github.com/thisnick/agent-wechat/pull/453) [`0cfedb4`](https://github.com/thisnick/agent-wechat/commit/0cfedb40c49b4899f47bd26ac4266ca6e541930b) Thanks [@thisnick](https://github.com/thisnick)! - Chinese: call a WeChat profile 账号数据 throughout the app, instead of a mix of 配置 and 资料.

## 0.4.0

### Minor Changes

- [#443](https://github.com/thisnick/agent-wechat/pull/443) [`68f3958`](https://github.com/thisnick/agent-wechat/commit/68f3958a0c559bc8ee86008770a2cce8290e25b0) Thanks [@thisnick](https://github.com/thisnick)! - Show the desktop app and web UI in Simplified Chinese as well as English. The language follows your system by default; change it under Settings → Language or on the sign-in screen. The tray menu, notification previews and notification actions follow the same choice. A desktop settings file saved by this version cannot be opened by an older version of the desktop app.

## 0.3.4

### Patch Changes

- Updated dependencies [[`e4efdf3`](https://github.com/thisnick/agent-wechat/commit/e4efdf3e00757571c7d7f07718e71679688c25d2)]:
  - @agent-wechat/shared@2.0.0

## 0.3.4-beta.0

### Patch Changes

- Updated dependencies [[`e4efdf3`](https://github.com/thisnick/agent-wechat/commit/e4efdf3e00757571c7d7f07718e71679688c25d2)]:
  - @agent-wechat/shared@2.0.0-beta.0

## 0.3.3

### Patch Changes

- [#343](https://github.com/thisnick/agent-wechat/pull/343) [`139e9e8`](https://github.com/thisnick/agent-wechat/commit/139e9e85a9180fac8e40a4f139bafacbbd3cd396) Thanks [@thisnick](https://github.com/thisnick)! - Recognize MOV, 3GP, 3G2 and MJ2 attachments as videos and prepare them as MP4 playback, including older QuickTime movies without an `ftyp` header. Add an Original video choice in the desktop and web attachment review to include the unchanged source alongside playback. Use the verified container type for original-video download extensions and show a fallback when the browser cannot preview a selected video.

- [#345](https://github.com/thisnick/agent-wechat/pull/345) [`956459a`](https://github.com/thisnick/agent-wechat/commit/956459a75980a6099b1472bdceb1cdd72a4c1f47) Thanks [@thisnick](https://github.com/thisnick)! - Allow group mentions in quoted text replies, retaining the original mention names and quote reference across recovery. Add quotes for ordinary/shared stickers, music/video cards, shared contacts, static locations and forwarded-message summaries while keeping unsupported or recalled targets blocked.

- [#348](https://github.com/thisnick/agent-wechat/pull/348) [`0a20c2b`](https://github.com/thisnick/agent-wechat/commit/0a20c2b6b15e5e73cc1cbe4e08752970ef6ce472) Thanks [@thisnick](https://github.com/thisnick)! - Keep following new messages after scrolling downward at the end of a conversation. Load older history automatically when scrolling upward near the beginning, preserving the reading position and a manual retry button.

- [#349](https://github.com/thisnick/agent-wechat/pull/349) [`5ab40ed`](https://github.com/thisnick/agent-wechat/commit/5ab40ede5f43427ad25e9f157747f573c79ffe9e) Thanks [@thisnick](https://github.com/thisnick)! - Stage attached, pasted and dropped files in the message composer with previews and remove controls. The composer's Send action queues text and each selected file as separate messages, retaining each chat's unsent attachments until sent or removed.

  Use the hub's per-type source limits for larger attachments and display local validation errors accurately. Upload browser File/Blob sources without first copying the whole file into memory. Show optional keyboard and original media quality guidance on demand.

- Updated dependencies [[`956459a`](https://github.com/thisnick/agent-wechat/commit/956459a75980a6099b1472bdceb1cdd72a4c1f47)]:
  - @agent-wechat/shared@1.1.1

## 0.3.3-beta.0

### Patch Changes

- [#343](https://github.com/thisnick/agent-wechat/pull/343) [`139e9e8`](https://github.com/thisnick/agent-wechat/commit/139e9e85a9180fac8e40a4f139bafacbbd3cd396) Thanks [@thisnick](https://github.com/thisnick)! - Recognize MOV, 3GP, 3G2 and MJ2 attachments as videos and prepare them as MP4 playback, including older QuickTime movies without an `ftyp` header. Add an Original video choice in the desktop and web attachment review to include the unchanged source alongside playback. Use the verified container type for original-video download extensions and show a fallback when the browser cannot preview a selected video.

- [#345](https://github.com/thisnick/agent-wechat/pull/345) [`956459a`](https://github.com/thisnick/agent-wechat/commit/956459a75980a6099b1472bdceb1cdd72a4c1f47) Thanks [@thisnick](https://github.com/thisnick)! - Allow group mentions in quoted text replies, retaining the original mention names and quote reference across recovery. Add quotes for ordinary/shared stickers, music/video cards, shared contacts, static locations and forwarded-message summaries while keeping unsupported or recalled targets blocked.

- [#348](https://github.com/thisnick/agent-wechat/pull/348) [`0a20c2b`](https://github.com/thisnick/agent-wechat/commit/0a20c2b6b15e5e73cc1cbe4e08752970ef6ce472) Thanks [@thisnick](https://github.com/thisnick)! - Keep following new messages after scrolling downward at the end of a conversation. Load older history automatically when scrolling upward near the beginning, preserving the reading position and a manual retry button.

- Updated dependencies [[`956459a`](https://github.com/thisnick/agent-wechat/commit/956459a75980a6099b1472bdceb1cdd72a4c1f47)]:
  - @agent-wechat/shared@1.1.1-beta.0

## 0.3.2

### Patch Changes

- [#331](https://github.com/thisnick/agent-wechat/pull/331) [`623cd81`](https://github.com/thisnick/agent-wechat/commit/623cd81f52c636e2ffc9ee6e58269bf6c3f04dbf) Thanks [@thisnick](https://github.com/thisnick)! - Detect image, MP4 video and file attachments automatically. Paste or drop files into either message editor, preview them before sending, and preserve text drafts when cancelling or changing conversations.

  Keep desktop file uploads working on WebKit versions that cannot stream FormData directly.

- [#329](https://github.com/thisnick/agent-wechat/pull/329) [`f94a66a`](https://github.com/thisnick/agent-wechat/commit/f94a66a714f5492b4032b392e2ded9d54d7611ff) Thanks [@thisnick](https://github.com/thisnick)! - Display recognized WeChat face aliases as Unicode emoji in messages, quotes, chat previews and desktop notifications. Preserve original text for sending, copying, search and storage.

- [#332](https://github.com/thisnick/agent-wechat/pull/332) [`a064296`](https://github.com/thisnick/agent-wechat/commit/a064296263ddf11f0c26c30ef40d70f280bccdac) Thanks [@thisnick](https://github.com/thisnick)! - Restrict group-wide mentions to the group owner and administrators. Refresh the administrator list from WeChat into the official profile and expose administrator IDs and mention eligibility through group info. Check permission before queuing and submitting a new message, while retaining existing send receipts and idempotency.

  Show Everyone in the composer when the server permits it, preserve drafts after permission changes, and retain the existing behavior with older servers that omit the permission field.

- [#338](https://github.com/thisnick/agent-wechat/pull/338) [`bb2c31b`](https://github.com/thisnick/agent-wechat/commit/bb2c31bbe003647bbacbd9da03161c950281bc88) Thanks [@thisnick](https://github.com/thisnick)! - Prepare large JPEG photos with reduced-resolution decoding, including 50-megapixel camera images, while retaining source, dimension and output limits. Show an actionable error when an image exceeds processing limits or cannot be decoded, without retrying its send automatically.

## 0.3.2-beta.1

### Patch Changes

- [#338](https://github.com/thisnick/agent-wechat/pull/338) [`bb2c31b`](https://github.com/thisnick/agent-wechat/commit/bb2c31bbe003647bbacbd9da03161c950281bc88) Thanks [@thisnick](https://github.com/thisnick)! - Prepare large JPEG photos with reduced-resolution decoding, including 50-megapixel camera images, while retaining source, dimension and output limits. Show an actionable error when an image exceeds processing limits or cannot be decoded, without retrying its send automatically.

## 0.3.2-beta.0

### Patch Changes

- [#331](https://github.com/thisnick/agent-wechat/pull/331) [`623cd81`](https://github.com/thisnick/agent-wechat/commit/623cd81f52c636e2ffc9ee6e58269bf6c3f04dbf) Thanks [@thisnick](https://github.com/thisnick)! - Detect image, MP4 video and file attachments automatically. Paste or drop files into either message editor, preview them before sending, and preserve text drafts when cancelling or changing conversations.

  Keep desktop file uploads working on WebKit versions that cannot stream FormData directly.

- [#329](https://github.com/thisnick/agent-wechat/pull/329) [`f94a66a`](https://github.com/thisnick/agent-wechat/commit/f94a66a714f5492b4032b392e2ded9d54d7611ff) Thanks [@thisnick](https://github.com/thisnick)! - Display recognized WeChat face aliases as Unicode emoji in messages, quotes, chat previews and desktop notifications. Preserve original text for sending, copying, search and storage.

- [#332](https://github.com/thisnick/agent-wechat/pull/332) [`a064296`](https://github.com/thisnick/agent-wechat/commit/a064296263ddf11f0c26c30ef40d70f280bccdac) Thanks [@thisnick](https://github.com/thisnick)! - Restrict group-wide mentions to the group owner and administrators. Refresh the administrator list from WeChat into the official profile and expose administrator IDs and mention eligibility through group info. Check permission before queuing and submitting a new message, while retaining existing send receipts and idempotency.

  Show Everyone in the composer when the server permits it, preserve drafts after permission changes, and retain the existing behavior with older servers that omit the permission field.

## 0.3.1

### Patch Changes

- [#319](https://github.com/thisnick/agent-wechat/pull/319) [`1f8701d`](https://github.com/thisnick/agent-wechat/commit/1f8701decd8def7371a67fa2c8f0e669e613f057) Thanks [@thisnick](https://github.com/thisnick)! - Allow message notifications to be turned off for individual accounts on this device, while retaining the desktop-wide master switch and each chat's WeChat mute setting. Remove the sound-preview button and duplicate settings divider. Let a private web preview select between configured hubs through separate authenticated same-origin routes.

## 0.3.0

### Minor Changes

- [#316](https://github.com/thisnick/agent-wechat/pull/316) [`8e007d7`](https://github.com/thisnick/agent-wechat/commit/8e007d70f04db207f9be34c913bceb759ca633fc) Thanks [@thisnick](https://github.com/thisnick)! - Add inline group mentions to the message composer, with member search, removable mentions and saved recipient identities. Keep attachment and mention actions in the bottom toolbar. Extend the native API to preserve inline positions using shared member names, and expose group mentions and quoted text replies through OpenClaw's existing message tool, including queued-send recovery.

### Patch Changes

- [#309](https://github.com/thisnick/agent-wechat/pull/309) [`f839413`](https://github.com/thisnick/agent-wechat/commit/f83941360c8866782c1441ffd0e6b79ef4fdb608) Thanks [@thisnick](https://github.com/thisnick)! - Keep IME candidate confirmation and cancellation inside the message input instead of sending a message or removing a quoted reply. Track composition events, handle WebKit's IME key code, and ignore repeated Enter presses when sending.

  Remove the duplicate browser tooltip from conversation previews, keeping the conversation hover card.

  Add cancellation for queued text messages and dismissal for uncertain or failed send notices. Dismissal keeps the receipt for recovery and does not claim to cancel a message that may already have been accepted.

- [#313](https://github.com/thisnick/agent-wechat/pull/313) [`16934c3`](https://github.com/thisnick/agent-wechat/commit/16934c3bfb25118b819476d5c93ed715570547df) Thanks [@thisnick](https://github.com/thisnick)! - Display shared text and URLs, WeChat Channels card metadata, plain group announcements, and file-upload notices instead of unsupported messages. Support quoted text/card/announcement replies and received notice quotes, while preserving recall suppression and stored source bytes. Upload notices do not start media transfers or OpenClaw model work.

- Updated dependencies [[`8e007d7`](https://github.com/thisnick/agent-wechat/commit/8e007d70f04db207f9be34c913bceb759ca633fc), [`bafeb28`](https://github.com/thisnick/agent-wechat/commit/bafeb28e06ff91dce78fa030a3a08cbed6a83a3c)]:
  - @agent-wechat/shared@1.1.0

## 0.2.0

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

- [#282](https://github.com/thisnick/agent-wechat/pull/282) [`3f55bd1`](https://github.com/thisnick/agent-wechat/commit/3f55bd14ff6522467a05c87535635ded52a95e21) Thanks [@thisnick](https://github.com/thisnick)! - Expose saved direct-chat and group notification preferences as nullable `muted` values on thread lists and detail, using batched local reads per page. Receive phone contact changes through the independent contact sync stream, retain unsupported controls, and preserve official cursor publication and restart fences. Profile exports also wait for the contact checkpoint receipt. Ignore unmapped contact notices without selectors so they cannot interrupt message catch-up.

  Add native desktop notifications for new incoming messages in known unmuted chats, including when the window is hidden. Suppress history, outgoing messages, duplicates, stale mute state and the currently focused conversation. Add a settings toggle and click-to-open navigation.

  Support direct-chat mute/unmute through the existing thread notification API and CLI alongside group controls. Add signed desktop update discovery, channel settings, verified downloads, graceful install/restart, and final-artifact update manifests in the release workflow.

- Updated dependencies [[`312ffc9`](https://github.com/thisnick/agent-wechat/commit/312ffc95c2a40fe32dee92c227decbf6e2b64c19), [`e31e6c4`](https://github.com/thisnick/agent-wechat/commit/e31e6c47a1c49bd1884403bc7acc1854c07bb43f), [`1e33596`](https://github.com/thisnick/agent-wechat/commit/1e335969911474870764926cf30f8c105c91107c), [`2d0b57c`](https://github.com/thisnick/agent-wechat/commit/2d0b57c3f2f5141aa85515a29384e50668c8928d), [`e12e189`](https://github.com/thisnick/agent-wechat/commit/e12e1899910641730927fb8f5d603d2f3f2c61f5), [`700f2c1`](https://github.com/thisnick/agent-wechat/commit/700f2c132eecd0fe16a80b5fee10efd1d2c3fdb9), [`b4c9e8a`](https://github.com/thisnick/agent-wechat/commit/b4c9e8a1886abdf773d9cefff45474646fcef9d7), [`c1147ed`](https://github.com/thisnick/agent-wechat/commit/c1147edca08fc2cdb126ac591a54b67b75077f37), [`3f55bd1`](https://github.com/thisnick/agent-wechat/commit/3f55bd14ff6522467a05c87535635ded52a95e21), [`acbc39d`](https://github.com/thisnick/agent-wechat/commit/acbc39d8039943de2f61054a249a0a0cbefb685c)]:
  - @agent-wechat/shared@1.0.0

## 0.2.0-beta.4

### Patch Changes

- [#300](https://github.com/thisnick/agent-wechat/pull/300) [`4fc4ae8`](https://github.com/thisnick/agent-wechat/commit/4fc4ae8aea10b0c54dd70016dea5bd77f6c05444) Thanks [@thisnick](https://github.com/thisnick)! - Add chat pinning through direct hover/focus actions and conversation details, with optimistic presentation, a shared pending receipt, compact recovery feedback and keyboard/touch access. Keep unread badges visible, replace status indicators with Pin/Unpin and Mute/Unmute actions on hover, and show chat information without extra server requests. Preserve server ordering, refresh pin changes from other devices, and keep the selected chat, drafts, history and unread state while rows move.

  Add optional native notification sounds with a saved toggle and preview: the bundled Soft pair chime on macOS/Linux and the system notification sound on Windows. Keep existing notification suppression and limit sound during message bursts.

- Updated dependencies [[`acbc39d`](https://github.com/thisnick/agent-wechat/commit/acbc39d8039943de2f61054a249a0a0cbefb685c)]:
  - @agent-wechat/shared@1.0.0-beta.6

## 0.2.0-beta.3

### Patch Changes

- [#294](https://github.com/thisnick/agent-wechat/pull/294) [`312ffc9`](https://github.com/thisnick/agent-wechat/commit/312ffc95c2a40fe32dee92c227decbf6e2b64c19) Thanks [@thisnick](https://github.com/thisnick)! - Speed up chat opening with reusable read-only database connections for daemon-owned profiles, batched attachment metadata and an immediate event-stream heartbeat. Keep offline inspection on source-preserving snapshots.

  Reuse authenticated conversation caches by last message ID with a five-minute history validation limit, retain hidden cached history across sign-out, catch up missed changes before restoring messages, and avoid redundant startup and foreground reloads. Cancel obsolete history requests when switching chats.

  Show contact photos and group member collages in the chat header on narrow screens, using the same avatar cache as the conversation list.

- Updated dependencies [[`312ffc9`](https://github.com/thisnick/agent-wechat/commit/312ffc95c2a40fe32dee92c227decbf6e2b64c19)]:
  - @agent-wechat/shared@1.0.0-beta.5

## 0.2.0-beta.2

### Patch Changes

- [#286](https://github.com/thisnick/agent-wechat/pull/286) [`2c2a02c`](https://github.com/thisnick/agent-wechat/commit/2c2a02c704a563dafcdb9c616ce22ec70e620d4b) Thanks [@thisnick](https://github.com/thisnick)! - Render compact link cards, images and stickers inside quotes using the received reply content. Include structured quoted article, music and video cards in the API, and support eligible shared-sticker originals and thumbnails through the validated media pipeline. Preserve reply-owned media, account isolation and recall restrictions without fetching stored originals to fill quotes. Keep older OpenClaw queued excerpts compatible with the new display fields while retaining checks on their original content. Show the reply text in desktop notifications for quoted replies instead of labeling them as attachments.

- [#285](https://github.com/thisnick/agent-wechat/pull/285) [`00ed529`](https://github.com/thisnick/agent-wechat/commit/00ed5292c541772683f7cabdd0c98c2f5a2856bd) Thanks [@thisnick](https://github.com/thisnick)! - Keep cached avatars and media readable after restarting the desktop app. Recover unreadable older image entries from the hub without clearing conversation history. Refresh saved hubs after forgetting a connection, add Back when switching hubs in the browser, clarify optional private certificates, and keep desktop settings reachable in shorter windows.

## 0.2.0-beta.1

### Patch Changes

- [#282](https://github.com/thisnick/agent-wechat/pull/282) [`3f55bd1`](https://github.com/thisnick/agent-wechat/commit/3f55bd14ff6522467a05c87535635ded52a95e21) Thanks [@thisnick](https://github.com/thisnick)! - Expose saved direct-chat and group notification preferences as nullable `muted` values on thread lists and detail, using batched local reads per page. Receive phone contact changes through the independent contact sync stream, retain unsupported controls, and preserve official cursor publication and restart fences. Profile exports also wait for the contact checkpoint receipt. Ignore unmapped contact notices without selectors so they cannot interrupt message catch-up.

  Add native desktop notifications for new incoming messages in known unmuted chats, including when the window is hidden. Suppress history, outgoing messages, duplicates, stale mute state and the currently focused conversation. Add a settings toggle and click-to-open navigation.

  Support direct-chat mute/unmute through the existing thread notification API and CLI alongside group controls. Add signed desktop update discovery, channel settings, verified downloads, graceful install/restart, and final-artifact update manifests in the release workflow.

- Updated dependencies [[`3f55bd1`](https://github.com/thisnick/agent-wechat/commit/3f55bd14ff6522467a05c87535635ded52a95e21)]:
  - @agent-wechat/shared@1.0.0-beta.4

## 0.2.0-beta.0

### Minor Changes

- [#279](https://github.com/thisnick/agent-wechat/pull/279) [`e31e6c4`](https://github.com/thisnick/agent-wechat/commit/e31e6c47a1c49bd1884403bc7acc1854c07bb43f) Thanks [@thisnick](https://github.com/thisnick)! - Add the AgentWechat desktop app for macOS, Windows and Ubuntu x64/ARM64, with a bundled local hub and CLI, system-keyring credentials, optional HTTPS network access and native file saving. Integrate signed Windows installers and notarized macOS packages into the prerelease release flow. Keep the standalone CLI independent, with protected credential files and a confirmed profile-removal command that retains local files.

  Add a browser chat client with account and group management, quoted replies, confirmed recalls, shared-link cards, searchable history, message previews and group avatars. Support photo/video viewing, zoom and swipe navigation, voice playback, original downloads, visible-avatar refresh, version-checked unread clearing and event-stream updates. Remember recent chats, drafts and verified media on the device without resending uncertain operations.

  Download received thumbnails and voice notes on the hub, and apply a per-account 50 MB default limit to automatic image, video, file and sticker downloads. Expose the policy through Settings, the API and CLI. Batch thread summaries from existing profile data without upstream requests or a separate stored preview model. Improve native profile initialization, group-operation locking and Windows credential/profile handling, with isolated simulator coverage for client workflows.

### Patch Changes

- Updated dependencies [[`e31e6c4`](https://github.com/thisnick/agent-wechat/commit/e31e6c47a1c49bd1884403bc7acc1854c07bb43f)]:
  - @agent-wechat/shared@1.0.0-beta.3
