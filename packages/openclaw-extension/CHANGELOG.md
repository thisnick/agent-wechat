# @agent-wechat/wechat

## 4.19.0

## 4.18.0

### Patch Changes

- [#1558](https://github.com/thisnick/agent-wechat/pull/1558) [`714a209`](https://github.com/thisnick/agent-wechat/commit/714a209080b98a31c356ae414fdbfe1e90d975b5) Thanks [@thisnick](https://github.com/thisnick)! - Show WeChat ClawBot chats (`*@weclaw`) and send them text, images, videos (normal quality), files up to 25 MB and voice notes (contributed by @zzojin). Texts, images, videos and files can be forwarded to them one by one, and the chats can be read, marked unread, pinned and muted. Desktop notifications cover them too and show the text of the message. Other kinds of message (including quotes, combined forwards, media sets, files over 25 MB and original-quality video) are refused with `clawbot_send_unsupported`, and OpenClaw agents never answer a ClawBot. In every chat, sending a text over 64 KiB now says that it is too long.

  `wechat-protocol` adds the `clawbot` module, the ClawBot methods of `NativeClient` and `AsyncAccountRequest`, `Service::ClawBot`, `push::CLAWBOT_NOTICE`, `push::CLAWBOT_CONTACT_NOTICE`, and the `MediaQuality::Voice` variant, and marks `MediaQuality` as `#[non_exhaustive]`. Code that matches `MediaQuality` exhaustively needs an arm for `MediaQuality::Voice` and a wildcard arm.

## 4.17.0

### Minor Changes

- [#1520](https://github.com/thisnick/agent-wechat/pull/1520) [`536388c`](https://github.com/thisnick/agent-wechat/commit/536388c998bf84eb47e8c182f439a2e8a32047dc) Thanks [@thisnick](https://github.com/thisnick)! - Parse WeChat due message reminder cards as `template_notification` summaries instead of URL-less article cards, and expose their reminded target chat and message through an optional additive `reminder` field on messages delivered on the built-in reminders and service-notifications chats (resolving local `messageId` when a single matching message is saved).

- [#1523](https://github.com/thisnick/agent-wechat/pull/1523) [`28c692c`](https://github.com/thisnick/agent-wechat/commit/28c692c0c515b0c28688d57cf1cebad5ae6aafc8) Thanks [@thisnick](https://github.com/thisnick)! - Add strictly local-only text search for saved Favorites and Moments (`GET /v1/accounts/{account}/favorites?search=...`, `GET /v1/accounts/{account}/moments?search=...`, `wx favorites list --search`, `wx moments list --search`), with Chinese/full-width normalization, contact name and pinyin resolution, deterministic row-bounded scanning, coverage metadata (`scanComplete`, `synced`, `pendingDetailsCount`, `savedCount`, `partial`), and additive `wechat-profile` readers (`favorite_items_batch`, `favorite_storage_status`, `stored_timeline_rows`, `stored_moments_coverage`, `contact_aliases`). Track posts deleted through Moments sync whose album rows remain so they are also hidden from ordinary Moments lists, read as deleted by ID, refuse likes/comments/pins, and do not serve cached media or shared articles.

- [#1494](https://github.com/thisnick/agent-wechat/pull/1494) [`ecc939c`](https://github.com/thisnick/agent-wechat/commit/ecc939c49251b6e9df8755a31e74c4459165e328) Thanks [@thisnick](https://github.com/thisnick)! - Add Official Account management: exact-ID search (`wx official-accounts search`), following by search match or direct `gh_…` ID (`wx official-accounts follow`), unfollowing (`wx official-accounts unfollow`), starring (`wx official-accounts star` / `unstar`), and fixing `wx chats pin` / `mute` (and `/threads` pin/mute state) for followed Official Accounts, along with Follow, Star, and Unfollow controls in the desktop and web app.

- [#1497](https://github.com/thisnick/agent-wechat/pull/1497) [`1e6e202`](https://github.com/thisnick/agent-wechat/commit/1e6e20202590c3d55e70a60b3df52fece4c68515) Thanks [@thisnick](https://github.com/thisnick)! - Add Official Account custom menu inspection (`wx official-accounts menu <ID>`), idempotent menu clicks (`wx official-accounts menu click <ID> --button-id <N> --key <KEY>`), and read-only subscribe-message notification settings (`wx official-accounts notices <ID>`), along with the matching HTTP routes, TypeScript SDK methods, and Linux-verified `wechat-protocol` codecs. Thanks to `@teest114514` for the initial menu-click and subscribe-message protocol work in #1455.

- [#1498](https://github.com/thisnick/agent-wechat/pull/1498) [`50db791`](https://github.com/thisnick/agent-wechat/commit/50db79181611d8188e339ca0e85e87d5eeb59d85) Thanks [@thisnick](https://github.com/thisnick)! - Add the optional, owner-private `wechat_official_accounts` OpenClaw tool with `list`, `get`, `feed`, `read`, `search`, `follow`, `unfollow`, and `menu_click` actions.

- [#1493](https://github.com/thisnick/agent-wechat/pull/1493) [`0a5d73e`](https://github.com/thisnick/agent-wechat/commit/0a5d73ecdf79ad8da667f9c87a65f0c4b2e75fa1) Thanks [@thisnick](https://github.com/thisnick)! - Add Official Accounts reading support: list, inspect, refresh and read the combined article feed (`wx official-accounts list|get|refresh|feed`), select secondary articles from multi-article pushes (`wx messages article <ID> --item <N>` and `GET /messages/{id}/article?item=<N>`), parse full multi-article pushes and template notification cards, and browse Official Accounts and their articles in the app's new Official tab.

- [#1491](https://github.com/thisnick/agent-wechat/pull/1491) [`02de8be`](https://github.com/thisnick/agent-wechat/commit/02de8be113cac287349882914cb990dd56a8ca14) Thanks [@thisnick](https://github.com/thisnick)! - Add the optional owner-only `wechat_text_status` OpenClaw tool (off by default, private owner session only) with `get`, `icons`, `set` (requiring explicit visibility and idempotency key and returning who can see the status), and `clear` actions.

- [#1521](https://github.com/thisnick/agent-wechat/pull/1521) [`b137174`](https://github.com/thisnick/agent-wechat/commit/b137174b02817603ea96259c145c62b09c5df3df) Thanks [@thisnick](https://github.com/thisnick)! - Add local text search over saved Official Account articles (`GET /v1/accounts/{account}/official-accounts/feed?search=...` and `wx official-accounts feed --search`), preserving each matched article's original `index` in multi-article pushes and reporting `scanComplete` with deterministic push-count scan pagination. Add Chinese pinyin (full pinyin, initials, and remark pinyin) and full-width text matching plus `search` / `query` parameter aliases on followed Official Account listings (`GET /v1/accounts/{account}/official-accounts` and `wx official-accounts list --search`).

- [#1526](https://github.com/thisnick/agent-wechat/pull/1526) [`c1dbe5f`](https://github.com/thisnick/agent-wechat/commit/c1dbe5fb6402ea15e38d3f18df1f82fbea8dc742) Thanks [@thisnick](https://github.com/thisnick)! - Replace the full-catalog in-memory snapshot load for message search (`GET /v1/accounts/{a}/messages?search=...` and `GET /v1/accounts/{a}/threads/{thread}/messages?search=...`) with a streaming newest-first `sort_seq` k-way scanner in `wechat-profile` (`ProfileReader::message_scanner`) and `wechat-core` bounded deterministically by rows (`MAX_MESSAGE_SEARCH_SCAN_ROWS`) and decoded bytes (`MAX_MESSAGE_SEARCH_SCAN_BYTES`), using sealed keyset cursors and an optional `scanComplete` flag on `NativePage`. Add full-width ASCII/space folding to search matching, add `--search`, `--kind`, and optional `<THREAD>` support to `wx messages list`, and update in-chat history search to continue through empty scan windows with a `Stop` action instead of showing a premature empty state.

- [#1524](https://github.com/thisnick/agent-wechat/pull/1524) [`b918f78`](https://github.com/thisnick/agent-wechat/commit/b918f784f5a31ac4325c92d056279b2e2f566234) Thanks [@thisnick](https://github.com/thisnick)! - Add the opt-in `allowUnsafeProtocol` server configuration switch, the dedicated `unsafe-rpc` token scope (which refuses the owner token and `admin` directly as an accident guard), the hidden `POST /v1/accounts/{account}/unsafe/rpc` route and `wx unsafe rpc` CLI command for raw authenticated short-link requests with body-free idempotency receipts and zero body logging, simulator support, and an OpenClaw gateway facade block on `/unsafe/*`.

  Rollback note: earlier releases reject unknown keys in `server/config.toml` (`deny_unknown_fields`). If you add `allowUnsafeProtocol` (even `= false`) to `server/config.toml`, remove that line before downgrading to a previous version.

### Patch Changes

- [#1504](https://github.com/thisnick/agent-wechat/pull/1504) [`f9c0302`](https://github.com/thisnick/agent-wechat/commit/f9c0302dc8e837b420cbd2a03fdabd892bfa9722) Thanks [@thisnick](https://github.com/thisnick)! - Add per-call info-level milestone timing logs in the OpenClaw WeChat voice call path (offer/start, context preflight, voice session request and readiness, answer/dial/join/start submission, connect, media attach, first caller audio, first non-silent caller audio, first forwarded audio, first caller transcript, first reply audio sent, and call end) with elapsed milliseconds and frame counts only.

- [#1507](https://github.com/thisnick/agent-wechat/pull/1507) [`120a9da`](https://github.com/thisnick/agent-wechat/commit/120a9da8a72f01fe1f9e1a7675fb712e85ddc04f) Thanks [@thisnick](https://github.com/thisnick)! - Avoid the deprecated synchronous `runtime.agent.session.getSessionEntry` call during OpenClaw tool visibility checks when `getSessionEntryAsync` is available (OpenClaw 2026.12.20+ and January 2027+), deciding visibility for owner-only tools (`wechat_contacts`, `wechat_contact_request`, `wechat_text_status`) from the synchronous tool context while keeping the strict asynchronous stored-session checks before and after every tool execution.

- [#1527](https://github.com/thisnick/agent-wechat/pull/1527) [`a1d3960`](https://github.com/thisnick/agent-wechat/commit/a1d3960b369557cd852e1b0b87e07bfec5f12f5b) Thanks [@thisnick](https://github.com/thisnick)! - Show readable system notice text in OpenClaw history, search, and message lookup tools (for open-policy chats and the archive tools; current-chat tools still omit system notices in allowlist chats because a notice has no sender) instead of the unsupported-message placeholder, keeping the placeholder when a notice has no text, and mark returned lookup results as untrusted external content.

- [#1533](https://github.com/thisnick/agent-wechat/pull/1533) [`ddda582`](https://github.com/thisnick/agent-wechat/commit/ddda582c6aa30b28e3150501138909c8eca1152b) Thanks [@thisnick](https://github.com/thisnick)! - Add the opt-in `unsafe-save` scope, local message projection and undo routes (`POST /v1/accounts/{account}/unsafe/projections/messages`, `DELETE /v1/accounts/{account}/unsafe/projections/{id}`), and hidden `wx unsafe project message|undo` CLI commands.

  Projected messages are written to the exclusively owned official profile with body-free sidecar provenance (`origin: "unsafe_local"`, `unread: false`, zero sync cursor changes, zero downloads or network calls, ignored by OpenClaw), exclude call records and VoIP XML, can be undone per row before real sync arrives (undo never recalls on WeChat), and are automatically superseded whenever authoritative real sync delivers the same `(threadId, serverId)`—even on differing body, type, or time. Undo active projections before downgrading to an older release or resetting `agent/control.sqlite`; without the sidecar provenance record, a later real sync message for the same `(threadId, serverId)` can stall sync with an identity/sender conflict (same creation time, different body/type) or be skipped as already present (different creation time).

- [#1529](https://github.com/thisnick/agent-wechat/pull/1529) [`4c09360`](https://github.com/thisnick/agent-wechat/commit/4c093606dd68521b86640f9cc21dd339bc7a9e33) Thanks [@thisnick](https://github.com/thisnick)! - Add the opt-in `unsafe-read` scope, the dedicated one-way SSE stream (`GET /v1/accounts/{account}/unsafe/pushes/stream`), push inbox listing/detail/ack routes, raw saved non-call message reading (`GET /v1/accounts/{account}/unsafe/messages/{id}/raw`), and hidden `wx unsafe pushes` / `wx unsafe message-raw` CLI commands (including the direct no-shell external handler runner `wx unsafe pushes listen`).

  Raw unrecognized pushes stay sealed in the sidecar (`agent/control.sqlite`) and are never written to the official profile; audio and video call signaling is excluded. User handlers only observe pushes `agent-wechat` does not handle and can never replace, delay, or veto built-in processing—when a future release learns to handle a push or card subtype, built-in processing takes over automatically and that push will no longer reach user handlers.

## 4.16.0

### Patch Changes

- [#1487](https://github.com/thisnick/agent-wechat/pull/1487) [`7dca10a`](https://github.com/thisnick/agent-wechat/commit/7dca10a23dfe459dd627db2c3f4a4031a2b959c0) Thanks [@thisnick](https://github.com/thisnick)! - Use OpenClaw's async realtime voice provider and session lookup APIs (`resolveConfiguredRealtimeVoiceProviderAsync` and `getSessionEntryAsync`) and `onPreparedAgentRunStart` for voice consultations, keeping fallbacks for older supported OpenClaw releases, and validate against OpenClaw 2026.12.20.

## 4.15.0

### Minor Changes

- [#1414](https://github.com/thisnick/agent-wechat/pull/1414) [`1a9388d`](https://github.com/thisnick/agent-wechat/commit/1a9388dd0a491a6662b984cba1139cf510b8790d) Thanks [@thisnick](https://github.com/thisnick)! - Raise the native call duration limit from 20 minutes to 24 hours across direct, group, and older-style incoming voice calls, align the client UI cap warning to 23:55 and format multi-hour call timers as `HH:MM:SS`, and allow OpenClaw `calls.voice.maxDurationSeconds` up to 86,400 seconds (keeping the 3,600-second default).

- [#1416](https://github.com/thisnick/agent-wechat/pull/1416) [`7251e52`](https://github.com/thisnick/agent-wechat/commit/7251e528494a6db6ab45faa6bc4a84c8834214d4) Thanks [@thisnick](https://github.com/thisnick)! - Send a location pin with `wx messages send CHAT_ID --location LAT,LON --title NAME` or `kind: "location"` on `POST /v1/accounts/{account}/sends`. The pin is saved to your own chat history like other messages. Coordinates are WGS-84, as GPS gives them, and are converted for mainland China, where WeChat uses GCJ-02; add `--coordinate-system gcj02` to send numbers copied from WeChat, Tencent Maps or Amap unchanged.

  Locations you read are now WGS-84 too: for a pin or favorite in mainland China, `latitude` and `longitude` change by up to about 700 meters, and `coordinateSystem` is `wgs84` instead of `unknown`. The place of a Moments post is converted in the same way. WeChat's own numbers are in the new `wechatLatitude` and `wechatLongitude`. Elsewhere the numbers stay the same.

  `wechat-protocol` gets `location::static_location_xml`, which builds the pin's message XML, and `wechat-profile` gets `ProfileReader::moment_place_ids`. Thanks @teest114514 for the original implementation.

- [#1400](https://github.com/thisnick/agent-wechat/pull/1400) [`71ace50`](https://github.com/thisnick/agent-wechat/commit/71ace50b8110349b780bb6cb0189de2851b83273) Thanks [@thisnick](https://github.com/thisnick)! - Route multiple WeChat accounts through a single OpenClaw Gateway and daemon. Bind each account to an agent, override messaging policies per account, and choose one account for calls. Existing single-account configurations continue to work. Thanks to @venti0824.

### Patch Changes

- [#1430](https://github.com/thisnick/agent-wechat/pull/1430) [`ca5f539`](https://github.com/thisnick/agent-wechat/commit/ca5f5395b0f5b061b46690fa2d95923a9443a21a) Thanks [@thisnick](https://github.com/thisnick)! - The place of a Moments post whose saved latitude and longitude are exchanged is now read in the right order, when the saved latitude is beyond 90 degrees and so can't be one. Other exchanged pairs can't be recognized and stay as saved.

- [#1449](https://github.com/thisnick/agent-wechat/pull/1449) [`0100930`](https://github.com/thisnick/agent-wechat/commit/01009302ca37569d5153de02af37b3a5dbd8b611) Thanks [@thisnick](https://github.com/thisnick)! - A photo, video, file, voice note or sticker that waits until the account reconnects now has the time its send starts, not the time it was queued. Before, it had the earlier time in the chat.

- [#1443](https://github.com/thisnick/agent-wechat/pull/1443) [`0e0509c`](https://github.com/thisnick/agent-wechat/commit/0e0509c9226178db83fe946e47c8434938f17810) Thanks [@thisnick](https://github.com/thisnick)! - A text, quote, card, Group Note or share that waits until the account reconnects now has the time it is sent, not the time it was queued. Before, it had the earlier time in the chat, and recalling it could be refused right after it was sent.

- [#1412](https://github.com/thisnick/agent-wechat/pull/1412) [`f9127e3`](https://github.com/thisnick/agent-wechat/commit/f9127e315dec16cff741fcc2f2f67d34528e1355) Thanks [@thisnick](https://github.com/thisnick)! - Fix recalls of old messages that did nothing but were reported as done. WeChat answers a recall that comes too late as if it had worked, so the message showed as recalled in your own history while the other person still had it. Such a recall is now refused with `recall_window_expired`, and nothing changes on either side. As in the official app, most messages can be recalled within 2 minutes of sending and files within 3 hours. Call records, transfers, red packets, and messages to official accounts or built-in chats such as File Transfer can't be recalled; those requests fail with `not_eligible`. The time counts from when WeChat accepted the message, also for media and stickers that waited for their upload.

  A forwarded message now has the time it was sent. Before, all messages of one forward got times planned at its start, which could be minutes early after a slow video.

- [#1420](https://github.com/thisnick/agent-wechat/pull/1420) [`02b591e`](https://github.com/thisnick/agent-wechat/commit/02b591e801414d0d01ae933b1b9abb9da6fdfa70) Thanks [@thisnick](https://github.com/thisnick)! - Fix accounts that stopped saving their sync position to the profile, and stopped their background housekeeping, once a profile file reached 4 MiB after many thousands of saves. The daemon now rewrites the file with only its current values when the old ones no longer fit; an account already at the limit recovers on its own after the update. A failed save no longer stops the rest of the housekeeping or shows the connection as unavailable, and `wx store export` refuses while a rewrite is unfinished. `wechat-profile` adds `AccountPosition`, `read_account_position`, `stage_account_position`, `stage_account_position_rewrite`, `account_position_needs_rewrite`, `mmkv_rewrite_unfinished` and `StagedMmkv::is_rewrite`.

- [#1396](https://github.com/thisnick/agent-wechat/pull/1396) [`7166081`](https://github.com/thisnick/agent-wechat/commit/71660810a5efd1d8ccb62beedf7f20b6ea202a3b) Thanks [@thisnick](https://github.com/thisnick)! - Wake the originating OpenClaw session when a call placed or joined through `wechat_call` ends by capturing the session event target at call start and delivering the outcome via `api.runtime.system.enqueueSessionEvent` (replacing the removed `requestHeartbeatNow` call, with a fallback for older hosts). Outbound and tool-joined calls now also report back when unanswered, cancelled, failed, or ended without a transcript summary.

## 4.14.0

### Minor Changes

- [#1368](https://github.com/thisnick/agent-wechat/pull/1368) [`104d75c`](https://github.com/thisnick/agent-wechat/commit/104d75caf19f274d1b9e15c6ed864d35fbe47019) Thanks [@thisnick](https://github.com/thisnick)! - Add end-to-end support for WeChat partial-text quoted replies (`<partialtext>`): verify and expose selected quoted excerpts on receive (`NativeQuoteReference.partial`) across text and photo/video/sticker replies, pass quoted excerpts accurately to OpenClaw agents, send verified partial quotes via API (`QuoteSendReference.partial`) and CLI (`wx messages send --quote-text/--quote-occurrence`, `wx stickers send`), and add a selection-hover Quote pill and partial-quote composer preview in the client UI.

### Patch Changes

- [#1369](https://github.com/thisnick/agent-wechat/pull/1369) [`c169832`](https://github.com/thisnick/agent-wechat/commit/c1698324ca3a3ed57cd3625f20a212748675dc88) Thanks [@thisnick](https://github.com/thisnick)! - Allow configuring the device name (`computerName`) that the daemon reports to WeChat via `server/config.toml` or `AGENT_WECHAT_COMPUTER_NAME` (default `agent-wechat`, 1–100 UTF-8 bytes, no control characters), and use it across all logins and session renewals without subsystem suffixes. Deprecate and ignore `computerName` on `POST /v1/accounts/{account}/auth/login`, stop sending a hardcoded `computerName` from the OpenClaw plugin, and isolate the Desktop app's bundled hub from `AGENT_WECHAT_COMPUTER_NAME`.

- [#1361](https://github.com/thisnick/agent-wechat/pull/1361) [`295d7e9`](https://github.com/thisnick/agent-wechat/commit/295d7e977fadeca639aea98575dbd5d54c409b9b) Thanks [@thisnick](https://github.com/thisnick)! - Validate the OpenClaw integration against 2026.12.17.

## 4.13.0

## 4.12.1

## 4.12.0

## 4.11.1

## 4.11.0

## 4.10.1

## 4.10.0

## 4.9.0

### Minor Changes

- [#1293](https://github.com/thisnick/agent-wechat/pull/1293) [`53c9a54`](https://github.com/thisnick/agent-wechat/commit/53c9a5499049413e90e5715c59633c765f738681) Thanks [@thisnick](https://github.com/thisnick)! - Support replying to a saved message with photos, videos, voice notes, photo/video batches and Saved stickers in OpenClaw. When `replyTo` is set on a photo, video, voice note or multi-item photo/video batch send, the media send carries the quote (on the first item for photo/video batches and multi-voice sends) and any follow-up text is sent unquoted; plain file attachments send unquoted and place the quote on accompanying text (or refuse when no text is provided). The owner `sticker` action accepts `replyTo` for Saved sticker replies while continuing to refuse text or media alongside a sticker.

### Patch Changes

- [#1286](https://github.com/thisnick/agent-wechat/pull/1286) [`621af7e`](https://github.com/thisnick/agent-wechat/commit/621af7e8baab36b157545e7125451180c8c98e95) Thanks [@thisnick](https://github.com/thisnick)! - Show who a sticker, photo, voice note or video replies to when the original is in the same chat. The message's `quote` names the original's sender and type, without its content, and the OpenClaw agent is told which message the reply answers. Thanks @muzi-xiaoren.

- [#1284](https://github.com/thisnick/agent-wechat/pull/1284) [`7cf85d8`](https://github.com/thisnick/agent-wechat/commit/7cf85d803c183df12a0930f627850b02bee6aea3) Thanks [@thisnick](https://github.com/thisnick)! - Keep still PNG stickers as PNG when preparing them, so soft transparent edges survive. Preparation removes metadata such as text, EXIF and color profiles, encodes a resized PNG again, and converts to GIF only when the PNG would be over 1 MiB. Animated PNGs are refused instead of being flattened to one frame. OpenClaw downloads a prepared PNG with a `.png` extension. `wechat-media` adds `prepare_sticker_file_keeping_png`. Thanks @muzi-xiaoren and @HypoxanthineOvO.

## 4.8.0

### Minor Changes

- [#1272](https://github.com/thisnick/agent-wechat/pull/1272) [`cfbadc3`](https://github.com/thisnick/agent-wechat/commit/cfbadc316a9294a1fb19856a9e365b28e0e04026) Thanks [@thisnick](https://github.com/thisnick)! - Add outbound WeChat typing and voice-recording indicators across `wechat-protocol`, the daemon HTTP API (`PUT /v1/accounts/{a}/threads/{id}/typing`), the TypeScript SDK (`setThreadTyping`), `wx chats typing`, the desktop composer, and the OpenClaw channel plugin (matching OpenClaw's WhatsApp typing lifecycle).

### Patch Changes

- [#1259](https://github.com/thisnick/agent-wechat/pull/1259) [`1d3d883`](https://github.com/thisnick/agent-wechat/commit/1d3d883e7ecb7817665261c17a9bac451a710993) Thanks [@thisnick](https://github.com/thisnick)! - Validate the OpenClaw integration against OpenClaw 2026.12.11. On that version, a read-only call or conference consultation is shown the agent's full tool list, but OpenClaw refuses to run any tool outside the read-only set.

## 4.7.2

## 4.7.1

## 4.7.0

## 4.6.2

## 4.6.1

## 4.6.0

## 4.5.0

### Patch Changes

- [#1213](https://github.com/thisnick/agent-wechat/pull/1213) [`2e6a40b`](https://github.com/thisnick/agent-wechat/commit/2e6a40b63057ba32110c2893b10ea695618f9ac3) Thanks [@thisnick](https://github.com/thisnick)! - Keep SQLite WAL locks intact during store admission checks and stop `-shm` read-mark updates from triggering repeated validation copies (`#1209`).

  - Pin admission read descriptors on `control.sqlite` and `control.sqlite-shm` for the lifetime of active SQLite connections on Unix, eliminate `try_clone()` descriptor churn, skip reopening descriptors in `Family::unchanged` and `open_prepared` while connections are open, and release unpinned handles before `connect()` so closing extra descriptors never strips POSIX `fcntl` WAL locks.
  - Compare `-shm` using file identity, length, and the first 100 bytes (`WalIndexHdr` copies and `nBackfill`) instead of hashing the entire `-shm` file past offset 100 or failing on delayed `-shm` timestamp flushes during copy-validation, eliminating false cached-connection evictions and `500 operation_failed` copy loops.

## 4.4.0

## 4.3.0

## 4.2.0

### Minor Changes

- [#1102](https://github.com/thisnick/agent-wechat/pull/1102) [`a2d3c32`](https://github.com/thisnick/agent-wechat/commit/a2d3c32d1124fc9ca7d59fa846b1776a152df3eb) Thanks [@thisnick](https://github.com/thisnick)! - Voice calls on Gemini Live and `gpt-realtime-2.1` can hang up and invite people without asking the agent. Anyone on the call can ask the speech model to hang up; it says goodbye first and hangs up once that has played, or straight away if someone talks over the goodbye, and in a conference only leaves. In a conference with owner tools, it can also ring group members listed in `outboundAllowTo`.

- [#1121](https://github.com/thisnick/agent-wechat/pull/1121) [`fd9e1bb`](https://github.com/thisnick/agent-wechat/commit/fd9e1bbb101cbbed264a078c2ae8c4018bb9d337) Thanks [@thisnick](https://github.com/thisnick)! - Contact edits, contact removal and deleting a friend request's local history no longer take an idempotency key, because repeating any of them leaves the same result. `PATCH` and `DELETE /v1/accounts/{account}/contacts/{id}` and `DELETE /v1/accounts/{account}/contact-requests/{id}` ignore an `Idempotency-Key` header, and each request is its own attempt. `wx contacts set`, `wx contacts remove` and `wx contacts requests delete` drop `--idempotency-key`, and `wx contacts set` no longer saves an intent file under `receipts/`. The TypeScript SDK's `updateContact`, `removeContact` and `deleteContactRequest` drop their `key` argument. The OpenClaw contact tools' `remove` and request `delete` actions no longer take `idempotencyKey`. If a reply is lost, send the change again: a removal of someone already removed, a delete of history already gone, and a privacy change already in place now succeed without sending anything. Sending and accepting friend requests still take a key. Intent files that earlier versions of `wx contacts set` left under `receipts/` (`contact-update-*.json` and `.lock`) are no longer read and can be deleted.

## 4.1.0

### Minor Changes

- [#1047](https://github.com/thisnick/agent-wechat/pull/1047) [`95c69de`](https://github.com/thisnick/agent-wechat/commit/95c69de2c8a9bde1ddebfd0bac9320b219fe1115) Thanks [@thisnick](https://github.com/thisnick)! - Voice calls can use Google Gemini Live. Set `calls.voice.realtime.provider` to `google` and `realtime.model` to a Gemini Live model such as `gemini-4-live`. The speech model asks your agent through the consult tool, as it does with `gpt-realtime-2.1`. The key comes from the new `calls.voice.realtime.providers.google.apiKey`, or else OpenClaw's Google key. Providers other than `openai` and `google` still fail preflight.

### Patch Changes

- [#1083](https://github.com/thisnick/agent-wechat/pull/1083) [`5cbf7ef`](https://github.com/thisnick/agent-wechat/commit/5cbf7efd15bf5f8d72ab05d4427898afd0f89466) Thanks [@thisnick](https://github.com/thisnick)! - Voice calls no longer end after 256 replies. Calls with a speech model such as `gpt-realtime-2.1` or Gemini Live, and agent-mode calls, kept every reply they had played and failed when the 257th began; with Gemini Live each interruption also counted. A call now keeps only its 256 most recent replies, which is all it needs to stop audio from a reply that was interrupted.

- [#1036](https://github.com/thisnick/agent-wechat/pull/1036) [`b82195b`](https://github.com/thisnick/agent-wechat/commit/b82195be11d7b199cb312325e79696cfd63c1e68) Thanks [@thisnick](https://github.com/thisnick)! - Validate the OpenClaw integration against 2026.12.4.

## 4.0.0

### Patch Changes

- [#993](https://github.com/thisnick/agent-wechat/pull/993) [`7f88ff5`](https://github.com/thisnick/agent-wechat/commit/7f88ff5c57f5f42c98431774140e2bbc83c6e5c2) Thanks [@thisnick](https://github.com/thisnick)! - OpenClaw now gives the model a shared sticker (app message subtype 8) as an image, as it does for an ordinary sticker, instead of "[Unsupported WeChat app message subtype 8]"; `wechat_history` lists it as a sticker. The other upload-notice form (131), Relative Card records (2002) and the other transfer form (2011) never start a turn and are left out of group context, like upload notices, transfers and red packets already. `wx messages list` prints `[File]`, `[Sticker]`, `[Chat History]`, `[Mini Program]` or `[Channels]` for an app message with no text, instead of `[Shared content]`.

- [#911](https://github.com/thisnick/agent-wechat/pull/911) [`e7c74cf`](https://github.com/thisnick/agent-wechat/commit/e7c74cff9868ab7d7f742c867e22a9aac4a11bb1) Thanks [@thisnick](https://github.com/thisnick)! - Fix combine-and-forward (`49/19`) record serialization when forwarding Channels posts or other CDATA-bearing messages, and migrate outgoing/profile XML builders to `quick-xml::Writer`.

  - Encode `<recorditem>` in `wechat-protocol::forward::combine_record_xml` as XML-escaped PCDATA instead of CDATA, and re-serialize preserved child fragments (`<finderFeed>`, `<finderLive>`, `<emojiitem>`, `<appbranditem>`, `<weappinfo>`, `<musicShareItem>`) and nested `<recordinfo>` subtrees without inner CDATA sections so WeChat's server no longer re-indents split CDATA joins and truncates Channels cards or subsequent messages.
  - Migrate hand-rolled XML builders across `wechat-protocol` (`forward`, `quote_send`, `media_send`, `contact_card`), `wechat-core` (`quote_send`, `mention_send`, `sticker_send`, `payments`, `forwards`, `big_xml`), and `wechat-profile` (`recalls`) to `quick-xml::Writer`.

- [#996](https://github.com/thisnick/agent-wechat/pull/996) [`576aa67`](https://github.com/thisnick/agent-wechat/commit/576aa67250c5cf83b3cb7c46eafd6d607350aba5) Thanks [@thisnick](https://github.com/thisnick)! - Read Group Notes (接龙, `49/53`) and Channels contact cards (`49/50`) (#399). A Group Note's `body` is its whole text as the sender wrote it, and its `summary` is `{kind: "group_note", noteId, title, format, extra, authorId, entries}` with up to 200 entries, each with its sender, text and time; a note whose data can't be read keeps its `body` and has no `summary`. A Channels card's `summary` is a `contact_card` with `cardKind: "channels"`, its nickname, account name, verification line and verified mark, and `GET /messages/{id}/card-avatar` serves its avatar. `wx messages show` lists a note's entries, and OpenClaw passes both to the model as text. The simulator's `receive_media` control takes `group_note`, `group_note_joined` and `channels_card`.

- [#1000](https://github.com/thisnick/agent-wechat/pull/1000) [`68b0890`](https://github.com/thisnick/agent-wechat/commit/68b0890f32403141e423e37f7f9831cbe83eb515) Thanks [@thisnick](https://github.com/thisnick)! - Pats (拍一拍) are received, shown, sent and recalled. A received pat, in a direct chat or a group, is stored the way the official client stores it, as a type 49 subtype 62 line, and no longer skipped. Reads give its sentence filled in with current names and a `summary` of kind `pat` (`fromId`, `pattedId`, `targetsSelf`, `template`, `suffix`); a group pat has no `senderId`. A pat never counts as unread and raises no desktop notification. Send one with `POST /sends` `{"kind": "pat", "threadId", "userId", "referenceMessageId"?}` or `wx messages send CHAT --pat USER [--pat-message MESSAGE]`; your own pat is stored from WeChat's reply. Recall your own pat within 120 seconds with the usual recall route. A recalled pat's row is deleted, as in the official client, and its `message.recalled` event says `removed: true`. The desktop app shows pats as centred grey lines, with "Pat" on a member's avatar menu and "Recall" on your own pat for two minutes. OpenClaw keeps pats in history but never starts a turn for one.

- [#994](https://github.com/thisnick/agent-wechat/pull/994) [`c1ff5f0`](https://github.com/thisnick/agent-wechat/commit/c1ff5f0272e36335ebc16d405b81e5e86d9cc5db) Thanks [@thisnick](https://github.com/thisnick)! - A received file now replaces its upload notice in place, as the official client does, instead of showing as a second message. While the sender uploads, the notice reads `[File uploading] name` with `summary.size`, the chat list shows `[File] name`, and asking for its attachment returns `file_upload_pending` (409). When the file arrives, the same message ID becomes the file, the chat keeps its place and unread count, and the daemon emits `message.updated` with `change: "file_upload_completed"`. A notice whose file arrived first, or in the same sync, or that is delivered again after its file, is dropped; when the file was already saved or was recalled first, the notice is deleted and announced with `change: "file_upload_removed"`; a file that names a message that isn't a notice is skipped with its raw bytes kept; a recall aimed at the replaced notice within 300 seconds reaches the file. Only new messages are reconciled: notices already saved stay as they are.

  The client shows a file still uploading as a file card marked "Uploading…" with no actions, which turns into the normal file card. `wx messages list` prints the notice's size. OpenClaw never starts a turn for the notice and takes in the completed file as one incoming file.

  `wechat-profile` gains `apply_file_upload_completion` with `FileUploadCompletion`, which overwrites an upload-notice row with its file, and `apply_file_upload_notice_removal`.

## 4.0.0-beta.2

## 4.0.0-beta.1

### Patch Changes

- [#993](https://github.com/thisnick/agent-wechat/pull/993) [`7f88ff5`](https://github.com/thisnick/agent-wechat/commit/7f88ff5c57f5f42c98431774140e2bbc83c6e5c2) Thanks [@thisnick](https://github.com/thisnick)! - OpenClaw now gives the model a shared sticker (app message subtype 8) as an image, as it does for an ordinary sticker, instead of "[Unsupported WeChat app message subtype 8]"; `wechat_history` lists it as a sticker. The other upload-notice form (131), Relative Card records (2002) and the other transfer form (2011) never start a turn and are left out of group context, like upload notices, transfers and red packets already. `wx messages list` prints `[File]`, `[Sticker]`, `[Chat History]`, `[Mini Program]` or `[Channels]` for an app message with no text, instead of `[Shared content]`.

- [#996](https://github.com/thisnick/agent-wechat/pull/996) [`576aa67`](https://github.com/thisnick/agent-wechat/commit/576aa67250c5cf83b3cb7c46eafd6d607350aba5) Thanks [@thisnick](https://github.com/thisnick)! - Read Group Notes (接龙, `49/53`) and Channels contact cards (`49/50`) (#399). A Group Note's `body` is its whole text as the sender wrote it, and its `summary` is `{kind: "group_note", noteId, title, format, extra, authorId, entries}` with up to 200 entries, each with its sender, text and time; a note whose data can't be read keeps its `body` and has no `summary`. A Channels card's `summary` is a `contact_card` with `cardKind: "channels"`, its nickname, account name, verification line and verified mark, and `GET /messages/{id}/card-avatar` serves its avatar. `wx messages show` lists a note's entries, and OpenClaw passes both to the model as text. The simulator's `receive_media` control takes `group_note`, `group_note_joined` and `channels_card`.

- [#1000](https://github.com/thisnick/agent-wechat/pull/1000) [`68b0890`](https://github.com/thisnick/agent-wechat/commit/68b0890f32403141e423e37f7f9831cbe83eb515) Thanks [@thisnick](https://github.com/thisnick)! - Pats (拍一拍) are received, shown, sent and recalled. A received pat, in a direct chat or a group, is stored the way the official client stores it, as a type 49 subtype 62 line, and no longer skipped. Reads give its sentence filled in with current names and a `summary` of kind `pat` (`fromId`, `pattedId`, `targetsSelf`, `template`, `suffix`); a group pat has no `senderId`. A pat never counts as unread and raises no desktop notification. Send one with `POST /sends` `{"kind": "pat", "threadId", "userId", "referenceMessageId"?}` or `wx messages send CHAT --pat USER [--pat-message MESSAGE]`; your own pat is stored from WeChat's reply. Recall your own pat within 120 seconds with the usual recall route. A recalled pat's row is deleted, as in the official client, and its `message.recalled` event says `removed: true`. The desktop app shows pats as centred grey lines, with "Pat" on a member's avatar menu and "Recall" on your own pat for two minutes. OpenClaw keeps pats in history but never starts a turn for one.

- [#994](https://github.com/thisnick/agent-wechat/pull/994) [`c1ff5f0`](https://github.com/thisnick/agent-wechat/commit/c1ff5f0272e36335ebc16d405b81e5e86d9cc5db) Thanks [@thisnick](https://github.com/thisnick)! - A received file now replaces its upload notice in place, as the official client does, instead of showing as a second message. While the sender uploads, the notice reads `[File uploading] name` with `summary.size`, the chat list shows `[File] name`, and asking for its attachment returns `file_upload_pending` (409). When the file arrives, the same message ID becomes the file, the chat keeps its place and unread count, and the daemon emits `message.updated` with `change: "file_upload_completed"`. A notice whose file arrived first, or in the same sync, or that is delivered again after its file, is dropped; when the file was already saved or was recalled first, the notice is deleted and announced with `change: "file_upload_removed"`; a file that names a message that isn't a notice is skipped with its raw bytes kept; a recall aimed at the replaced notice within 300 seconds reaches the file. Only new messages are reconciled: notices already saved stay as they are.

  The client shows a file still uploading as a file card marked "Uploading…" with no actions, which turns into the normal file card. `wx messages list` prints the notice's size. OpenClaw never starts a turn for the notice and takes in the completed file as one incoming file.

  `wechat-profile` gains `apply_file_upload_completion` with `FileUploadCompletion`, which overwrites an upload-notice row with its file, and `apply_file_upload_notice_removal`.

## 4.0.0-beta.0

### Patch Changes

- [#911](https://github.com/thisnick/agent-wechat/pull/911) [`e7c74cf`](https://github.com/thisnick/agent-wechat/commit/e7c74cff9868ab7d7f742c867e22a9aac4a11bb1) Thanks [@thisnick](https://github.com/thisnick)! - Fix combine-and-forward (`49/19`) record serialization when forwarding Channels posts or other CDATA-bearing messages, and migrate outgoing/profile XML builders to `quick-xml::Writer`.

  - Encode `<recorditem>` in `wechat-protocol::forward::combine_record_xml` as XML-escaped PCDATA instead of CDATA, and re-serialize preserved child fragments (`<finderFeed>`, `<finderLive>`, `<emojiitem>`, `<appbranditem>`, `<weappinfo>`, `<musicShareItem>`) and nested `<recordinfo>` subtrees without inner CDATA sections so WeChat's server no longer re-indents split CDATA joins and truncates Channels cards or subsequent messages.
  - Migrate hand-rolled XML builders across `wechat-protocol` (`forward`, `quote_send`, `media_send`, `contact_card`), `wechat-core` (`quote_send`, `mention_send`, `sticker_send`, `payments`, `forwards`, `big_xml`), and `wechat-profile` (`recalls`) to `quick-xml::Writer`.

## 3.10.0

### Minor Changes

- [#887](https://github.com/thisnick/agent-wechat/pull/887) [`01eca58`](https://github.com/thisnick/agent-wechat/commit/01eca58a594628858055a336c68efdd2f4bff6fe) Thanks [@thisnick](https://github.com/thisnick)! - - OpenClaw: deliver incoming contact cards (types `42`, `66`, and `67`) to the agent and group chat history with their display-safe card details (WeChat ID, username, verification, organization, certification info, and region), keep custody rechecks stable across per-read `recipientRef` rotation, and align `49/40` forwarded chat-history stub read-receipt and history tool handling with `49/19`.
  - Client UI: let clicking another member's avatar in a group chat open their contact card directly (resolving uncached group member metadata when needed), and fix contact card message avatars being vertically clipped by the outer message avatar margin rule.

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

## 3.8.0

### Minor Changes

- [#863](https://github.com/thisnick/agent-wechat/pull/863) [`40c6e43`](https://github.com/thisnick/agent-wechat/commit/40c6e4340ff393b7cc8073f32fdea9a814a17955) Thanks [@thisnick](https://github.com/thisnick)! - Calls: support lip-synced synthetic audio/video and video interruption without toggling the camera off.

  - Negotiate call protocol version 4 alongside version 3 (`supportedProtocolVersions: [3, 4]`) so older clients and daemons stay compatible both ways.
  - Add opt-in `mediaSync: "shared_clock"` (with optional `maxSyncSkewMs`, default 400 ms, cap 1000 ms) on `media.attach` plus `timestampMicros` support on outgoing PCM so the daemon aligns bursted or skewed synthetic audio and video onto the wire together while keeping live calls unpaced with zero added delay.
  - Add `call.clear_video` and `wx calls session clear-video` to drop queued outgoing video immediately without turning the camera off for the other party, restarting cleanly on a keyframe with parameter sets.
  - Fix gradual outgoing audio drift (~1.9 ms/s) on multi-minute calls by pacing `CallService` audio output on a fixed cadence grid and keeping direct-call audio RTP timestamps advancing across underruns.

## 3.7.0

## 3.6.0

### Patch Changes

- [#832](https://github.com/thisnick/agent-wechat/pull/832) [`9824d4c`](https://github.com/thisnick/agent-wechat/commit/9824d4c28b6551725ba4fbba790ada1ab5a12867) Thanks [@thisnick](https://github.com/thisnick)! - Validate the OpenClaw integration against 2026.11.12.

## 3.5.0

### Patch Changes

- [#816](https://github.com/thisnick/agent-wechat/pull/816) [`47c0d67`](https://github.com/thisnick/agent-wechat/commit/47c0d67d5c8f753fdad7264dc83d6bfed22a58c0) Thanks [@thisnick](https://github.com/thisnick)! - When a call client sends audio faster than it plays and fills the daemon's eight-second queue, the media socket now sends `call.error` with code `capacity` before it closes, and the daemon logs `media-pcm-queue-full`. Previously the call ended without a reason. The limit is unchanged: clients keep longer replies in their own buffer and send them as they play. Audio sent while a call is ending no longer fills the queue.

- [#814](https://github.com/thisnick/agent-wechat/pull/814) [`95bd0c5`](https://github.com/thisnick/agent-wechat/commit/95bd0c5f1aa9d87de1afcfdf115d15bd49a3b75b) Thanks [@thisnick](https://github.com/thisnick)! - The daemon now starts when another SQLite program opened one of its databases while it was stopped and left a 0-byte `-wal` beside a 32 KiB `-shm` ("database WAL index references a missing log"). It starts only when the `-shm` and the database's size both show that every commit in the log was already saved into the database. Otherwise it still refuses, with the files unchanged. `wx daemon doctor` reports the same result, and its bug report now includes the part of the `-shm` header that records this.

  When this device's hub stops with an error, the desktop app now shows that error instead of the hint to run `wx feedback`.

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

- [#781](https://github.com/thisnick/agent-wechat/pull/781) [`478a7e3`](https://github.com/thisnick/agent-wechat/commit/478a7e396e30dbd26922692bbfa4e8bf2a465efb) Thanks [@teest114514](https://github.com/teest114514)! - Parse shared contact cards across message types `42` (personal, Official Account, Photo Account), `66` (WeCom / OpenIM), and `67` (WeCom Customer Support) into structured `MessageSummary::ContactCard` payloads, including `@chatroom` / `@im.chatroom` prefix handling, verified Official Account metadata, WeCom organization labels (`openimdesc`), and quoted `42` / `66` cards.

- [#784](https://github.com/thisnick/agent-wechat/pull/784) [`f338dfa`](https://github.com/thisnick/agent-wechat/commit/f338dface9314c5ee2696a845238489afc8eb53a) Thanks [@teest114514](https://github.com/teest114514)! - Parse stored VoIP call records (type `50`) and read-only AppMsg subtypes (`24` notes, `33`/`36` Mini Programs, `63` Channels Live, `2000` WeChat Transfers with status/amount/memo, and `2001` Red Packets and group Split Bills) into structured `MessageSummary` payloads while omitting private transport IDs, payment tokens, and upgrade links.

## 3.3.0

### Minor Changes

- [#738](https://github.com/thisnick/agent-wechat/pull/738) [`d68e787`](https://github.com/thisnick/agent-wechat/commit/d68e78773c14f84c82ecee060abadd05bb4c433a) Thanks [@thisnick](https://github.com/thisnick)! - Add headless, automation-friendly `wx calls session` commands with synthetic audio/video sources, live FFT and video metrics, frame snapshots, WAV/video recording, and event/media wait predicates. Emit direct-call `call.peer_status` signaling updates on Calls Protocol v3, propagate direct voice call mute/unmute state over `SwitchAV`, and ignore unknown future post-handshake call server event types in Rust and TypeScript clients.

  Because `call.peer_status` is emitted on protocol v3 and older released clients disconnect on unknown event types, upgrade call clients (`wx`, desktop app, OpenClaw plugin, and `@agent-wechat/shared` SDK consumers) together with the daemon.

## 3.2.1

## 3.2.0

## 3.1.1

## 3.1.0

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

- [#661](https://github.com/thisnick/agent-wechat/pull/661) [`c38356d`](https://github.com/thisnick/agent-wechat/commit/c38356da36129e6dc5fc8323d1afc5c81575d00c) Thanks [@thisnick](https://github.com/thisnick)! - Fix video calling orientation, conference join/create reliability, local preview smoothness, incoming CLI/transcoded video recovery, and OpenClaw call-end media teardown:

  - Pre-rotate outgoing call video 90° CCW across native capture (`LocalVideoCapture`), browser WebCodecs H.264, and daemon TX transcoding while signaling wire `orientation = 1` (+90° CW) in both `EncFecHeader` and `workMode = 3` virtual-frame metadata packets (`pkg_seq = 0`, `hdr[12] = 0x07`, `hdr[15] = 0x00`, `VideoPktExtHeader` fields `1..=9` and `16` with `f2 = 0`), with desktop `SelfViewDecoder` undoing the rotation for upright local self-view so outgoing video displays upright on Android, iOS/iPadOS, Official Linux, and native clients.
  - Fix conference media mutex starvation by releasing the conference roster lock before media encoding/decoding and UDP reads, allow `connected()` to race ahead of `Admitted` without regressing state, accept initial `sequence = 0` and proto3-omitted zero values in `AVMemberList`, preserve conference `video_flags = 100`, add periodic UDP relay check-in retransmits and bounded `SubscribeVideo` retries, and hide the desktop self-view corner tile until the call is connected.
  - Reduce desktop camera preview and in-call self-view lag with event-driven drop-oldest MJPEG capture (`480x360 @ 24 fps`, `-fflags nobuffer -flags low_delay`), low-latency single-threaded `SelfViewDecoder` without `fps=10` rate-conversion buffering, and single-in-flight `createImageBitmap` canvas coalescing.
  - Prevent incoming transcoded video (`wx calls monitor` / JPEG clients) from stalling on `Waiting for video...` by caching codec parameter sets (`VPS`/`SPS`/`PPS`), requiring parameter sets before latching the keyframe gate, resetting exited or stalled FFmpeg transcoders, upgrading `wechat-calls` JPEG extraction to segment-aware marker scanning, tracking the peer's observed `stream_id` for `IRequest`, and sending bounded initial keyframe requests.
  - Avoid spurious `needs_review` escalation in OpenClaw `CallsService` when `media_closed` races slightly ahead of a concurrent `call.state(ended)` control event.

- [#670](https://github.com/thisnick/agent-wechat/pull/670) [`73d1129`](https://github.com/thisnick/agent-wechat/commit/73d1129afa194ad53165ae8e5e533d3cdf79cc3a) Thanks [@thisnick](https://github.com/thisnick)! - Validate the OpenClaw integration against OpenClaw 2026.11.7.

## 3.0.0-beta.6

## 3.0.0-beta.5

## 3.0.0-beta.4

### Patch Changes

- [#670](https://github.com/thisnick/agent-wechat/pull/670) [`73d1129`](https://github.com/thisnick/agent-wechat/commit/73d1129afa194ad53165ae8e5e533d3cdf79cc3a) Thanks [@thisnick](https://github.com/thisnick)! - Validate the OpenClaw integration against OpenClaw 2026.11.7.

## 3.0.0-beta.3

## 3.0.0-beta.2

## 3.0.0-beta.1

### Patch Changes

- [#653](https://github.com/thisnick/agent-wechat/pull/653) [`e70b27a`](https://github.com/thisnick/agent-wechat/commit/e70b27ae1286fcdae13a79cce1b54908e8acacf1) Thanks [@thisnick](https://github.com/thisnick)! - Expand oversized merged-forward chat history cards arriving as app message subtype `40` (`49:40`) in place, and show an explicit unavailable fallback when expansion cannot complete.

  - Add CGI `221` (`downloadappattach`) chunked download support to `wechat-protocol` (`AppAttachRequest`, `AppAttachChunk`, `download_app_attach_chunk`, `Service::AppAttachment`) and in-place subtype-`40` expansion updates to `wechat-profile` (`AppMessageExpansion`, `apply_app_message_expansion`).
  - Automatically download and expand incoming `49:40` messages in `wechat-core`, rewriting the official `Msg_*` row to its inner subtype (such as `49:19`) and emitting `message.updated` if a later retry succeeds after an initial failure.
  - Render unexpanded `49:40` forwarded cards with an explicit `[Chat History unavailable]` fallback instead of `body: null` across the daemon API, OpenClaw extension, and browser client UI, and allow quoting expanded `49:19` cards up to the 1 MiB forwarded-XML limit.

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

## 2.9.0

### Patch Changes

- [#612](https://github.com/thisnick/agent-wechat/pull/612) [`309f731`](https://github.com/thisnick/agent-wechat/commit/309f73192979ddf6f90eb870d34509b9cf617e59) Thanks [@thisnick](https://github.com/thisnick)! - When signing in to an existing account fails, or its phone prompt goes unanswered or is declined, without showing a QR code, the sign-in screen now offers **Sign in with a QR code instead** under **Try again**. It skips the saved sign-in and shows a QR code for the same account, so the account keeps its chats, like `wx auth login --force-qr`. Before, **Try again** only repeated the saved sign-in, and **Add WeChat account** created a new, empty account.

  A failed sign-in's result now names the step WeChat refused and the code it returned, in `service` and `serviceCode`, when WeChat returned one. The sign-in screen shows them on a **Details** line.

## 2.8.0

### Minor Changes

- [#602](https://github.com/thisnick/agent-wechat/pull/602) [`62df973`](https://github.com/thisnick/agent-wechat/commit/62df9734eb4fcfaf7b294a933b6d62eab879833a) Thanks [@thisnick](https://github.com/thisnick)! - You can now set or clear your private name for a contact (its remark): `wx contacts set CONTACT_ID --remark "Name"` or `--clear-remark`, or `PATCH contacts/CONTACT_ID` with `{"remark": "Name", "expectedVersion": "…"}` (`null` clears it). The name shows on your phone, and as the contact's `displayName`, a few seconds after WeChat accepts it; until then the contact reports `remarkPending: true`. Change privacy and the remark in separate requests. Friends whose privacy can't be edited yet report why in `privacyUnavailable`. The protocol crate adds `contact_remark_request`.

- [#602](https://github.com/thisnick/agent-wechat/pull/602) [`2bc3672`](https://github.com/thisnick/agent-wechat/commit/2bc3672db6f33bdc059b9a4b8ac7cc271d2b369b) Thanks [@thisnick](https://github.com/thisnick)! - Remove the separate contact privacy read route and `wx contacts privacy get`. Read `privacy` and `privacyVersion` from the contact instead (`wx contacts get`, `GET contacts/{id}`), which now include them. Pass `privacyVersion` as `expectedVersion` when changing privacy.

### Patch Changes

- [#558](https://github.com/thisnick/agent-wechat/pull/558) [`75bd2a4`](https://github.com/thisnick/agent-wechat/commit/75bd2a485105f74af8e1386e4290e9aa05f23481) Thanks [@Schatt3n](https://github.com/Schatt3n)! - Let message and contact reads use the account lock between chunks of incoming message replay. Interrupted replay resumes from the saved batch, and the profile checkpoint still waits for pending work to finish.

  A received recall hides the original message during catch-up. The recall event is sent when its command is replayed.

## 2.7.1

### Patch Changes

- [#583](https://github.com/thisnick/agent-wechat/pull/583) [`8e645ed`](https://github.com/thisnick/agent-wechat/commit/8e645ede3566fd6f4038b18bacac6955bed41c76) Thanks [@thisnick](https://github.com/thisnick)! - The owner-only `wechat_contacts` and `wechat_contact_request` tools now work for agents that run through a CLI backend such as Claude CLI. OpenClaw doesn't tell tools in those runs whether the chat is private, so the tools were never offered, even in the owner's own chat. When OpenClaw supplies no such answer, the plugin now checks the stored session itself: it must be the current direct chat, keyed by and replying to the owner. Groups, scheduled runs, sub-agents, other people's chats and the shared `main` direct-chat session still don't get the tools, and every call checks the session again before it acts and before it returns. When OpenClaw does supply an answer, that answer still decides.

- [#585](https://github.com/thisnick/agent-wechat/pull/585) [`77e8466`](https://github.com/thisnick/agent-wechat/commit/77e8466e956c05131caa45598611c46b4b1ca7f4) Thanks [@thisnick](https://github.com/thisnick)! - The OpenClaw plugin keeps its place with the event cursor instead of a copy of every message, and catches up on missed messages from the last 24 hours.

  - **No message copies.** `consumerStateDir` now holds the event cursor, the identities of messages still being handled, pending thread reads and each group's context boundary. Finished messages and recalls are no longer stored; the daemon commits each message once and applies recalls to the profile.
  - **Upgrading.** The first start converts the file an earlier release wrote. It keeps the cursor, pending reads and each group's context position, so nothing is replayed and the next mention sees the same context. Messages the earlier release still had queued are kept if they are live, incoming and sent in the last 24 hours, and at the first start they count toward the catch-up limit of 100 only if the current policy would answer them; a turn it left interrupted is logged and not repeated. The original file stays beside the new one with a `.v1-backup` suffix. An earlier release cannot read the converted file; restoring the backup makes it handle again the messages that arrived since the upgrade.
  - **Catching up.** After a restart the plugin answers messages that were sent and reached the daemon in the last 24 hours, at most the newest 100 that the current sender, group, mention and command policy would answer, counting messages already queued. Older or excess messages are skipped and logged. A new consumer directory, or a cursor the daemon no longer keeps, resumes at the start of the last 24 hours instead of replaying the event log or stopping. A large backlog no longer fills the queue and stops intake.
  - **Group context** for a mention is read from the chat's saved messages, back to the last message handed to the model in that group, with the same sender and recall checks. It can now include messages from before the plugin started, up to `messages.groupChat.historyLimit`; it still leaves out the account's own messages and commands.
  - A turn that was in progress when the Gateway stopped is logged at the next start and not repeated, as before.

## 2.7.0

### Minor Changes

- [#562](https://github.com/thisnick/agent-wechat/pull/562) [`8208b47`](https://github.com/thisnick/agent-wechat/commit/8208b474e2794561f74dafd9d58088c120adedb0) Thanks [@thisnick](https://github.com/thisnick)! - Add account-bound contact discovery and friend request history, sending, acceptance, local history deletion and contact removal through the Rust libraries, HTTP API and CLI. Add optional private-owner OpenClaw contact tools and unified contact, group and message search in the client UI.

## 2.6.0

### Minor Changes

- [#541](https://github.com/thisnick/agent-wechat/pull/541) [`49d3614`](https://github.com/thisnick/agent-wechat/commit/49d36143a1b7dd5e4f11330b6ef12e86eea40ca1) Thanks [@thisnick](https://github.com/thisnick)! - The desktop app's local hub now runs only while the app needs it. It runs while **This device** is selected and stops when you switch to another hub, unless the new **Settings → Keep this device’s hub running** option is on; turn that on if the `wx` command or another app used this device's hub while the window showed a remote hub. Quitting with ⌘Q, from the Dock or by logging out now stops the hub too; before, only **Quit AgentWechat** in the tray or menu bar did, and the other ways left the hub running and holding its port. If an earlier session left its hub running, the app says so instead of failing to open the selected hub, and offers **Stop leftover hub**, which checks that the hub uses this app's data and key before stopping it.

  `wx serve --exit-with-parent` stops the daemon gracefully once the process that started it exits, and `wx --json version` lists it as the `serve-exit-with-parent` capability. The desktop app starts its hub with it, so a crash or forced quit no longer leaves the hub behind. OpenClaw managed mode passes it too when the `wx` it finds reports that capability, so a Gateway that crashes or is killed no longer leaves its daemon holding the port; an older `wx` starts as before.

### Patch Changes

- [#545](https://github.com/thisnick/agent-wechat/pull/545) [`b2016e6`](https://github.com/thisnick/agent-wechat/commit/b2016e6ea1ce9810b202c7c689c30f7374bac001) Thanks [@thisnick](https://github.com/thisnick)! - Renaming a contact on the phone now updates their remark in profiles the daemon created (#483). The daemon no longer drops remarks that WeChat sends with a version marker: when a remark change arrives it looks the contact up again and saves the current remark, and `wx contacts refresh` saves it too. Remark changes now also arrive while the daemon is connected instead of only after it reconnects. To fill in remarks that are missing from before this update, run `wx contacts sync` or refresh the contact.

- [#542](https://github.com/thisnick/agent-wechat/pull/542) [`3060ac9`](https://github.com/thisnick/agent-wechat/commit/3060ac9753ac8438f3deaa9f6096d8b53b33fd9c) Thanks [@thisnick](https://github.com/thisnick)! - New profiles the daemon creates now keep their databases in WAL mode, as the official client does, and the daemon converts existing profiles it created from the rollback journal to WAL at startup. Reads on these profiles no longer wait behind sync writes (#537). Attached official profiles are never converted.

- [#544](https://github.com/thisnick/agent-wechat/pull/544) [`9be8fdc`](https://github.com/thisnick/agent-wechat/commit/9be8fdc17a975374e45937e0e02806c964601afd) Thanks [@huoxiaqujiuhao](https://github.com/huoxiaqujiuhao)! - Full-range videos (for example `yuvj420p`, or `yuv420p` tagged `color_range=pc`) can now be sent at normal quality on hosts with FFmpeg 7 or later. The playback copy is converted to limited range; before, it kept the source's full range and the daemon rejected its own copy with `media_processing_failed`.

- [#538](https://github.com/thisnick/agent-wechat/pull/538) [`d3e6c72`](https://github.com/thisnick/agent-wechat/commit/d3e6c72f5ab92ca580297d757cbafc57f3722650) Thanks [@thisnick](https://github.com/thisnick)! - Validate the OpenClaw integration against 2026.11.4. No plugin changes were needed; the pinned Gateway and model-handoff smokes pass unchanged.

- [#551](https://github.com/thisnick/agent-wechat/pull/551) [`a0e517d`](https://github.com/thisnick/agent-wechat/commit/a0e517db949cf28b03273f0cecfb0534fee5b3c7) Thanks [@thisnick](https://github.com/thisnick)! - The OpenClaw plugin no longer holds a received file or video in the gateway's memory. Files of any size and videos now stream from the daemon into OpenClaw's media store, checked against their size and SHA-256 as they are written; before, files up to 128 MiB and every video were read whole first. Images, voice notes and stickers are unchanged. Videos are still offered to the agent as media, and the 128 MiB video limit is unchanged.

- [#548](https://github.com/thisnick/agent-wechat/pull/548) [`74d4fcb`](https://github.com/thisnick/agent-wechat/commit/74d4fcb1c0eb63a1446e667fae3d86115a06cc1c) Thanks [@thisnick](https://github.com/thisnick)! - Sending, downloading and serving large files and original-quality videos no longer loads them into the daemon's memory (#529). A send reads its upload from a private temporary file and encrypts each CDN chunk as it goes; a download decrypts each piece into a temporary file; both write the official profile and the daemon's encrypted copy from that file. `GET /media/{id}/content` streams the file, and a `Range` request reads only its range once the whole file was checked. A 512 MiB send or download now stays within a small, fixed amount of memory instead of needing several hundred MB.

  `wechat-protocol` adds `PreparedFileUpload` with `CdnClient::upload_file_with_progress`, `upload_large_file_from_file_with_progress` and `upload_video_original_from_file_with_progress`, plus `download_to_with_progress`, `DownloadReceipt` and `DownloadedMedia::into_parts` for downloads into a writer. `wechat-profile` adds `MediaPayload`, `cache_file_projection_payload`, `cache_video_projection_payload`, `publish_cache_payload` and `ProfileReader::verified_hardlink_file`. Existing APIs are unchanged.

- [#544](https://github.com/thisnick/agent-wechat/pull/544) [`8af4eda`](https://github.com/thisnick/agent-wechat/commit/8af4eda9f78c729346117ba33ce3dcff9178017b) Thanks [@huoxiaqujiuhao](https://github.com/huoxiaqujiuhao)! - Videos with more than one audio track, or with embedded cover art, can now be sent at normal quality. The playback copy uses the first audio track and ignores the cover image; before, these sources failed with `media_processing_failed`. The original upload is unchanged.

- [#550](https://github.com/thisnick/agent-wechat/pull/550) [`34ad3ca`](https://github.com/thisnick/agent-wechat/commit/34ad3ca7177df31075855e6d0e50f11122792bd2) Thanks [@thisnick](https://github.com/thisnick)! - Videos recorded on an iPhone can now be sent. Their timed-metadata tracks no longer count toward the source's stream limit, so a recording with several of them no longer fails with `media_processing_failed`; the playback copy still uses one video and one audio stream and leaves the metadata out.

## 2.5.0

### Minor Changes

- [#525](https://github.com/thisnick/agent-wechat/pull/525) [`aca8954`](https://github.com/thisnick/agent-wechat/commit/aca8954edb2129f44142acea9b1e1990b5d7e4eb) Thanks [@thisnick](https://github.com/thisnick)! - Stickers are no longer limited to 240 pixels. Images and GIFs up to 1024 pixels, the largest sticker WeChat saves, keep their size and encoding, so larger stickers stay sharp on high-resolution screens. A larger file is refused unless you ask to shrink it: `fit` now shrinks to 1024 pixels, and the new `maxEdge` option (`--max-edge` in the CLI) shrinks the longest side to any size from 16 to 1024 pixels. Stickers made from video can set their size with `maxEdge` and their frame rate with the new `fps` option (`--fps`, 1–30); they default to 240 pixels at 10 fps as before. A trim now applies before the 200-frame and 10-second checks, so part of a longer GIF can be kept. Preparing a large animation no longer needs memory for every frame at once.

## 2.4.2

### Patch Changes

- [#515](https://github.com/thisnick/agent-wechat/pull/515) [`f9ce53a`](https://github.com/thisnick/agent-wechat/commit/f9ce53a3cfee711d7cfe51008b385bf56b116e7f) Thanks [@thisnick](https://github.com/thisnick)! - Received WeChat Channels cards now show the post's cover, publisher, description and length instead of WeChat's "please upgrade" notice, and the message body no longer contains that notice or its link. The post's video is listed as a `video` asset that downloads only on request: open it in the desktop app, run `wx messages media CHAT MESSAGE_ID --quality normal`, or have an OpenClaw agent call `wechat_media`. Each request fetches a fresh copy from WeChat, and the downloaded video is kept in the daemon's media files. OpenClaw agents get the post text and cover by default. Media tools in a sandboxed OpenClaw agent now say a downloaded file isn't reachable from the agent's shell instead of returning a path it can't open.

- [#508](https://github.com/thisnick/agent-wechat/pull/508) [`eb6b50f`](https://github.com/thisnick/agent-wechat/commit/eb6b50f70e279255bc74735b9479cb2c91dc76b2) Thanks [@thisnick](https://github.com/thisnick)! - Stop warning forever about OpenClaw messages held after an uncertain reply. The plugin never retries a message whose model dispatch or reply it can't confirm, because resending could reply twice. It used to keep each one, plus answered messages whose phone read receipt came back uncertain, as a permanent "needs review" warning in `openclaw channels status` and never pruned them. It now logs a warning when it holds a message, and prunes held messages with the rest of the finished ones.

- [#502](https://github.com/thisnick/agent-wechat/pull/502) [`d1a0f77`](https://github.com/thisnick/agent-wechat/commit/d1a0f772167a1c6c65fb275e15ae988456bbb605) Thanks [@thisnick](https://github.com/thisnick)! - Fix sending and saving stickers from OpenClaw. Sending a Saved sticker with the message tool's `sticker` action failed on every chat turn with "requires live host handoff authority", because the plugin required a dispatch hook that OpenClaw only passes on scheduled turns. It now calls that hook when it is present, as ordinary sends do. `wechat_stickers` `add` now accepts just the `messageId` of a received sticker and finds that message's original sticker; received messages never showed the model an `assetId`.

## 2.4.1

## 2.4.0

### Minor Changes

- [#481](https://github.com/thisnick/agent-wechat/pull/481) [`e9f2b12`](https://github.com/thisnick/agent-wechat/commit/e9f2b126cbf61869f8fe21214847742c4f276fa2) Thanks [@thisnick](https://github.com/thisnick)! - Add Saved sticker import, placement, removal, preparation and sends, plus official pack browsing, details, membership, media acquisition and one-pack GIF export. The composer gains a sticker tray, in-tray editing, import review and pack browsing. REST resources, generated contracts and account-bound Rust operations share durable jobs and official profile storage. OpenClaw manages Saved, sends existing references through the standard message action, delivers visual previews and transfers files through the host's execution-workspace bridge. Outbound media honors the host's remote file reader.

### Patch Changes

- [#473](https://github.com/thisnick/agent-wechat/pull/473) [`65734c4`](https://github.com/thisnick/agent-wechat/commit/65734c48a95b2be5df9930db4d3a72b576b9040c) Thanks [@thisnick](https://github.com/thisnick)! - Add `calls.voice.realtime.fastContext`, off by default, based on OpenClaw's phone plugin. When enabled, consultations on the verified owner's direct calls first search the agent's indexed memory and session context and answer from matching snippets without running the agent. The next consultation in the call runs the agent, so asking again gets past snippets that did not answer or a request that needs an action. Other callers and conferences always use the agent. Set `fallbackToConsult: true` to run the agent when nothing is found.

- [#477](https://github.com/thisnick/agent-wechat/pull/477) [`28290b3`](https://github.com/thisnick/agent-wechat/commit/28290b31140fd9bf027bb3237d995fc98be8220b) Thanks [@thisnick](https://github.com/thisnick)! - Images can now be sent at full resolution. Pass `--image-quality original` to `wx messages send --image`, or `"imageQuality": "original"` to `POST /sends`. A JPEG within the supported source limits is then sent unchanged as the image's original copy, and other formats are converted to JPEG once at full resolution. The CLI and HTTP API default to `standard`, offering only compressed standard and thumbnail copies without an Original download option. Existing saved upload receipts retain their previous original availability. OpenClaw image sends automatically request original quality and allow large image transfers and delayed local receipts to finish without resubmitting the send.

  JPEG images up to 8,192 pixels per edge and 64 million pixels can now also be downloaded and read back; previously images wider or taller than 4,096 pixels were rejected.

  Rust image sends now use one `NativeClient::send_image` method for both qualities, matching video sends. `UploadedImage.original` is now `Option<UploadedMedia>`: use `None` for standard and thumbnail only, or `Some(original)` to include an original. This is a breaking Rust API change included in this minor release; callers constructing the struct must wrap their original in `Some(...)` and handle its possible absence when reading it. The account-scoped method, request builder and local metadata helper use the same optional-original model.

- [#473](https://github.com/thisnick/agent-wechat/pull/473) [`39248aa`](https://github.com/thisnick/agent-wechat/commit/39248aae241126873446f62494f6123f37b0453e) Thanks [@thisnick](https://github.com/thisnick)! - Voice calls consult the OpenClaw agent less often. With the default `consultPolicy: "auto"`, the voice model now answers greetings, small talk and general-knowledge questions itself, and consults for current information, personal records or memory, tools and actions. Previously it was told to report facts only when verified, which led it to consult for almost every answer. `consultPolicy: "substantive"` now also applies to GPT-Live models, worded for their delegation instead of the consult tool.

## 2.3.2

## 2.3.1

### Patch Changes

- [#457](https://github.com/thisnick/agent-wechat/pull/457) [`2d6ae36`](https://github.com/thisnick/agent-wechat/commit/2d6ae364442f22324b8c991dbdb3b4548faa1378) Thanks [@thisnick](https://github.com/thisnick)! - Pass every received attachment (images, video, voice notes and files) to OpenClaw as an attached file instead of writing its local path into the message text. OpenClaw now lists each attachment for the agent and copies it into a sandboxed agent's workspace, so sandboxed agents can open files people send in WeChat. A downsized or WXGF model image is followed by its original, and a transcribed voice note is marked so OpenClaw does not transcribe it again.

## 2.3.0

### Patch Changes

- [#441](https://github.com/thisnick/agent-wechat/pull/441) [`1b4c215`](https://github.com/thisnick/agent-wechat/commit/1b4c2152d4fcfa302c6bebc48a473eab97064f0f) Thanks [@Lazily01](https://github.com/Lazily01)! - Expose the sender's supplied display name as optional `quote.senderName` in received quoted replies, including replies quoting OpenIM members. The name comes from the delivered reply payload.

  Desktop quoted replies show the supplied author name, with cached-name fallback for older replies.

## 2.2.1

### Patch Changes

- [#438](https://github.com/thisnick/agent-wechat/pull/438) [`1ffb614`](https://github.com/thisnick/agent-wechat/commit/1ffb614ccc0d6e5e42c77bd59dceba53b3334f2a) Thanks [@thisnick](https://github.com/thisnick)! - Validate the OpenClaw integration against 2026.11.2. On this host, `readPolicy: "on_model_dispatch"` confirms a message when OpenClaw reports the prepared model run for it, without `hooks.allowConversationAccess`; this confirms that the run started, not that a text-only model saw an image. The host's catalog dispatcher is now `dispatch_action` (formerly `tool_call`).

- [#435](https://github.com/thisnick/agent-wechat/pull/435) [`072f7fb`](https://github.com/thisnick/agent-wechat/commit/072f7fb529e26b1e3f87b4d5606c1198a7177f86) Thanks [@thisnick](https://github.com/thisnick)! - Send `.opus`, `.oga`, `.caf` and `.amr` audio as voice notes. OpenClaw text-to-speech replies, which are written as `.opus`, no longer fail with "Voice sending requires an explicit audio attachment", and a remote file served with a generic content type is classified by its name. The daemon now also converts CAF and AMR sources. An unsupported local voice source is now rejected before OpenClaw records the send as dispatched.

## 2.2.0

### Patch Changes

- [#431](https://github.com/thisnick/agent-wechat/pull/431) [`82938af`](https://github.com/thisnick/agent-wechat/commit/82938affc9db1faf110639dd0bc4f4fb272bc840) Thanks [@thisnick](https://github.com/thisnick)! - Resume only the original group update after refreshing group metadata, instead of retrying every blocked sync batch. Unsupported commands remain retained for local repair.

## 2.1.0

### Patch Changes

- [#420](https://github.com/thisnick/agent-wechat/pull/420) [`7cc33c9`](https://github.com/thisnick/agent-wechat/commit/7cc33c96adaa1998a69d453d88846bd8d8d6dc47) Thanks [@thisnick](https://github.com/thisnick)! - Every `wx` command argument and flag now has `--help` text, and every OpenClaw tool parameter has a description.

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

### Minor Changes

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`85d0bd8`](https://github.com/thisnick/agent-wechat/commit/85d0bd8bee0fada1d77d1bb7242079f33dfc0334) Thanks [@thisnick](https://github.com/thisnick)! - Add shared direct-call and conference conversation modes using public OpenClaw speech interfaces. Keep the existing realtime/Live pipeline as the default, and add transcription through the configured agent and OpenClaw TTS. Preserve caller/roster context, inviter permissions, separate consultation sessions, paced audio and interruption accounting. Fence stale provider-session results during recovery and keep recoverable provider diagnostics from ending a healthy call.

- [#405](https://github.com/thisnick/agent-wechat/pull/405) [`bc01559`](https://github.com/thisnick/agent-wechat/commit/bc01559767dc4f8e10bf202001f68e773e2d5152) Thanks [@thisnick](https://github.com/thisnick)! - Allow explicit `*` rules for incoming direct-call callers, conference inviters
  and conference groups. Exact group rules take precedence over the wildcard,
  including an auto-join opt-out. Wildcard group auto-join requires an inviter
  allowlist, with `['*']` available to accept any inviter.

  Keep outbound destinations, tool requesters and owner consultation grants under
  the existing exact authorization checks. Recheck wildcard rules and current
  invitation identity before joining, and retain actual group identities for
  conversation context and separate consultation sessions.

  Use the same group rule for call admission and consultation so a wildcard call
  can consult the configured agent. Declare the conference tool-policy hook in
  the plugin manifest for supported Gateway versions.

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`a3b12f0`](https://github.com/thisnick/agent-wechat/commit/a3b12f087be4b28444aac3de0b63ad5263b1d13e) Thanks [@thisnick](https://github.com/thisnick)! - Add configured voice conferences to the OpenClaw channel and `wechat_call` tool, with timed multi-track mixing, per-group auto-join permissions and optional inviter allowlists, account/group consultation sessions, and revocation checks. Keep conference consultation read-only unless both the group policy and OpenClaw's owner allowlist grant the group principal owner access.

- [#403](https://github.com/thisnick/agent-wechat/pull/403) [`635fbc9`](https://github.com/thisnick/agent-wechat/commit/635fbc912fe1890dd4779c414a080746815888b1) Thanks [@thisnick](https://github.com/thisnick)! - Video sends now accept sources up to 512 MiB, matching ordinary files, instead of 50 MiB. The CLI, HTTP API capabilities, desktop and web composer, and OpenClaw extension all use the new limit; OpenClaw still applies `channels.agent-wechat.mediaMaxMb`, which defaults to 50. Original-quality videos of 25 MiB and above upload in blocks through the same path as large files.

### Patch Changes

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`3145d7a`](https://github.com/thisnick/agent-wechat/commit/3145d7ab59ade6fbd8e779371950e8ab3a24fe19) Thanks [@thisnick](https://github.com/thisnick)! - Give the voice agent direct caller identity, conference invitation sender and current call participants. Greet once after media connects and announce later joins and departures using the existing OpenClaw voice SDK. Conference names use group-visible labels; display names do not grant permissions or identify speakers.

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`c016df9`](https://github.com/thisnick/agent-wechat/commit/c016df91eeadcfb18cad5bc5db8b4afe908d2d76) Thanks [@thisnick](https://github.com/thisnick)! - Use OpenClaw's shared voice profile context, including USER.md, for direct and conference calls. Give the voice model the connected contact, exact configured owner relationship and sole remote conference participant when attendance is known, without changing permissions. Keep recent call summaries and chat context, and avoid repeated voice-recognition disclaimers or duplicate profile injection in agent/TTS mode.

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`d95b6bd`](https://github.com/thisnick/agent-wechat/commit/d95b6bd236c26a30c5ad602a56b135354a8cdc91) Thanks [@thisnick](https://github.com/thisnick)! - Refresh call context when participant names resolve after the initial roster. Keep deferred updates pending, distinguish roster knowledge from speaker recognition, include current roster metadata in consultations, and log context submissions and name-lookup counts without names or identifiers.

- [#412](https://github.com/thisnick/agent-wechat/pull/412) [`89b8924`](https://github.com/thisnick/agent-wechat/commit/89b8924797f03939a04fe9aa7fa959a189b69f8a) Thanks [@thisnick](https://github.com/thisnick)! - Fix GPT-Live voice calls failing to connect on OpenClaw 2026.11.1. Pass a plain audio format to media workers while preserving the SDK's callback ownership, settings, and call permissions.

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`3aa61ba`](https://github.com/thisnick/agent-wechat/commit/3aa61bac037a0fdb3e4a8998437b45146ee11fdc) Thanks [@thisnick](https://github.com/thisnick)! - Report confirmed conference departures through participant updates and call rosters. Expose known participant signaling statuses and preserve unrecognized numeric codes in snapshots, events, SDK types and CLI displays. Keep microphone changes and invitation outcomes separate from membership. Acknowledge a voice consultation once, then wait for the result without triggering repeated progress speech; callers can still ask for status while the lookup runs.

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`8cea3a6`](https://github.com/thisnick/agent-wechat/commit/8cea3a6ef2010b12ea7e4b782533770b928e70fb) Thanks [@thisnick](https://github.com/thisnick)! - Allow a configured conference to use a different consultation policy when its authenticated inviter is an OpenClaw owner. Preserve the group as the principal, recheck grants before tools, prevent permission increases during a call, and separate conference recaps by permission level.

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`e2b857e`](https://github.com/thisnick/agent-wechat/commit/e2b857e75acb4448c8986c8c18bccb63a98a90d4) Thanks [@thisnick](https://github.com/thisnick)! - Allow owner-authorized voice consultations to use the calling tool without the separate chat-requester allowlist. Bind access to the current call, keep destination and group allowlists and host tool policy, reject stale or read-only consultations, and log actual hang-up requests and submissions.

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`9a23935`](https://github.com/thisnick/agent-wechat/commit/9a239353c6445e2bdeae0bb861170b85186c248e) Thanks [@thisnick](https://github.com/thisnick)! - Keep up to ten minutes of generated Realtime speech instead of silently cutting replies after eight seconds. Cancel and report playback position if the response budget is exhausted. Retain the three-second Live queue and add buffer/clear diagnostics without recording audio.

## 2.0.0-beta.1

### Minor Changes

- [#405](https://github.com/thisnick/agent-wechat/pull/405) [`bc01559`](https://github.com/thisnick/agent-wechat/commit/bc01559767dc4f8e10bf202001f68e773e2d5152) Thanks [@thisnick](https://github.com/thisnick)! - Allow explicit `*` rules for incoming direct-call callers, conference inviters
  and conference groups. Exact group rules take precedence over the wildcard,
  including an auto-join opt-out. Wildcard group auto-join requires an inviter
  allowlist, with `['*']` available to accept any inviter.

  Keep outbound destinations, tool requesters and owner consultation grants under
  the existing exact authorization checks. Recheck wildcard rules and current
  invitation identity before joining, and retain actual group identities for
  conversation context and separate consultation sessions.

  Use the same group rule for call admission and consultation so a wildcard call
  can consult the configured agent. Declare the conference tool-policy hook in
  the plugin manifest for supported Gateway versions.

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

### Minor Changes

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`85d0bd8`](https://github.com/thisnick/agent-wechat/commit/85d0bd8bee0fada1d77d1bb7242079f33dfc0334) Thanks [@thisnick](https://github.com/thisnick)! - Add shared direct-call and conference conversation modes using public OpenClaw speech interfaces. Keep the existing realtime/Live pipeline as the default, and add transcription through the configured agent and OpenClaw TTS. Preserve caller/roster context, inviter permissions, separate consultation sessions, paced audio and interruption accounting. Fence stale provider-session results during recovery and keep recoverable provider diagnostics from ending a healthy call.

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`a3b12f0`](https://github.com/thisnick/agent-wechat/commit/a3b12f087be4b28444aac3de0b63ad5263b1d13e) Thanks [@thisnick](https://github.com/thisnick)! - Add configured voice conferences to the OpenClaw channel and `wechat_call` tool, with timed multi-track mixing, per-group auto-join permissions and optional inviter allowlists, account/group consultation sessions, and revocation checks. Keep conference consultation read-only unless both the group policy and OpenClaw's owner allowlist grant the group principal owner access.

- [#403](https://github.com/thisnick/agent-wechat/pull/403) [`635fbc9`](https://github.com/thisnick/agent-wechat/commit/635fbc912fe1890dd4779c414a080746815888b1) Thanks [@thisnick](https://github.com/thisnick)! - Video sends now accept sources up to 512 MiB, matching ordinary files, instead of 50 MiB. The CLI, HTTP API capabilities, desktop and web composer, and OpenClaw extension all use the new limit; OpenClaw still applies `channels.agent-wechat.mediaMaxMb`, which defaults to 50. Original-quality videos of 25 MiB and above upload in blocks through the same path as large files.

### Patch Changes

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`3145d7a`](https://github.com/thisnick/agent-wechat/commit/3145d7ab59ade6fbd8e779371950e8ab3a24fe19) Thanks [@thisnick](https://github.com/thisnick)! - Give the voice agent direct caller identity, conference invitation sender and current call participants. Greet once after media connects and announce later joins and departures using the existing OpenClaw voice SDK. Conference names use group-visible labels; display names do not grant permissions or identify speakers.

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`c016df9`](https://github.com/thisnick/agent-wechat/commit/c016df91eeadcfb18cad5bc5db8b4afe908d2d76) Thanks [@thisnick](https://github.com/thisnick)! - Use OpenClaw's shared voice profile context, including USER.md, for direct and conference calls. Give the voice model the connected contact, exact configured owner relationship and sole remote conference participant when attendance is known, without changing permissions. Keep recent call summaries and chat context, and avoid repeated voice-recognition disclaimers or duplicate profile injection in agent/TTS mode.

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`d95b6bd`](https://github.com/thisnick/agent-wechat/commit/d95b6bd236c26a30c5ad602a56b135354a8cdc91) Thanks [@thisnick](https://github.com/thisnick)! - Refresh call context when participant names resolve after the initial roster. Keep deferred updates pending, distinguish roster knowledge from speaker recognition, include current roster metadata in consultations, and log context submissions and name-lookup counts without names or identifiers.

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`3aa61ba`](https://github.com/thisnick/agent-wechat/commit/3aa61bac037a0fdb3e4a8998437b45146ee11fdc) Thanks [@thisnick](https://github.com/thisnick)! - Report confirmed conference departures through participant updates and call rosters. Expose known participant signaling statuses and preserve unrecognized numeric codes in snapshots, events, SDK types and CLI displays. Keep microphone changes and invitation outcomes separate from membership. Acknowledge a voice consultation once, then wait for the result without triggering repeated progress speech; callers can still ask for status while the lookup runs.

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`8cea3a6`](https://github.com/thisnick/agent-wechat/commit/8cea3a6ef2010b12ea7e4b782533770b928e70fb) Thanks [@thisnick](https://github.com/thisnick)! - Allow a configured conference to use a different consultation policy when its authenticated inviter is an OpenClaw owner. Preserve the group as the principal, recheck grants before tools, prevent permission increases during a call, and separate conference recaps by permission level.

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`e2b857e`](https://github.com/thisnick/agent-wechat/commit/e2b857e75acb4448c8986c8c18bccb63a98a90d4) Thanks [@thisnick](https://github.com/thisnick)! - Allow owner-authorized voice consultations to use the calling tool without the separate chat-requester allowlist. Bind access to the current call, keep destination and group allowlists and host tool policy, reject stale or read-only consultations, and log actual hang-up requests and submissions.

- [#398](https://github.com/thisnick/agent-wechat/pull/398) [`9a23935`](https://github.com/thisnick/agent-wechat/commit/9a239353c6445e2bdeae0bb861170b85186c248e) Thanks [@thisnick](https://github.com/thisnick)! - Keep up to ten minutes of generated Realtime speech instead of silently cutting replies after eight seconds. Cancel and report playback position if the response budget is exhausted. Retain the three-second Live queue and add buffer/clear diagnostics without recording audio.

## 1.5.1

## 1.5.0

### Minor Changes

- [#391](https://github.com/thisnick/agent-wechat/pull/391) [`0c83e77`](https://github.com/thisnick/agent-wechat/commit/0c83e77cd5b0a1cf70edaa79c0b9d4e423b3f93a) Thanks [@thisnick](https://github.com/thisnick)! - WeChat voice calls now remember earlier calls with each contact. Consultations for a contact share one OpenClaw session (`calls.voice.sessionScope: "per-contact"`, the new default; `per-call` keeps the old behavior). After an answered call, the agent summarizes the transcript in that session (`consultation.summary`, on by default) and the summary is left as a note in your WeChat chat with the caller; calls placed with `wechat_call` also report it to the session that placed them. A call's first consultation gets the latest messages of that chat (`consultation.recentMessages`, 10 by default). Set `realtime.recentContext.enabled` to start each call with the last few summaries and the latest messages of the chat with the caller. Any agent with `wechat_call` allowed can now place calls for the owner (the call runs as `calls.voice.agentId`), and the summary goes back to the session that placed the call.

- [#389](https://github.com/thisnick/agent-wechat/pull/389) [`f5ec098`](https://github.com/thisnick/agent-wechat/commit/f5ec098aaa9665e7e2c96f0ab7c5af0c72326d9d) Thanks [@thisnick](https://github.com/thisnick)! - Support GPT-Live speech models for WeChat voice calls. Set `calls.voice.realtime.model` to `gpt-live-1-codex` to use the agent's ChatGPT sign-in, or to `gpt-live-1` with an OpenAI API key. GPT-Live listens while it talks, handles interruptions itself and delegates questions to the selected agent. Realtime models such as `gpt-realtime-2.1` keep working as before.

### Patch Changes

- [#386](https://github.com/thisnick/agent-wechat/pull/386) [`32a35c2`](https://github.com/thisnick/agent-wechat/commit/32a35c29cd0c888172c0943cf751eaec46b90423) Thanks [@thisnick](https://github.com/thisnick)! - Keep voice calls connected when a brief slowdown fills the caller audio queue. Forward recent caller audio and pace the OpenClaw voice reply so queued playback can stop promptly when the caller interrupts.

- [#386](https://github.com/thisnick/agent-wechat/pull/386) [`32a35c2`](https://github.com/thisnick/agent-wechat/commit/32a35c29cd0c888172c0943cf751eaec46b90423) Thanks [@thisnick](https://github.com/thisnick)! - Give WeChat voice calls the selected OpenClaw agent's identity and optional workspace persona. Use OpenClaw's consultation policies and give consultation its own session, with context from a bound session when available. An owner consultation policy grants normal agent tools only to verified WeChat owners.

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

### Patch Changes

- [#359](https://github.com/thisnick/agent-wechat/pull/359) [`b32fce8`](https://github.com/thisnick/agent-wechat/commit/b32fce8b7682807002622784166a10288bdade24) Thanks [@thisnick](https://github.com/thisnick)! - Validate the OpenClaw integration against 2026.10.9. No plugin changes were needed; the pinned Gateway and model-handoff smokes pass unchanged.

## 1.4.0-beta.6

## 1.4.0-beta.5

## 1.4.0-beta.4

## 1.4.0-beta.3

## 1.4.0-beta.2

## 1.4.0-beta.1

## 1.4.0-beta.0

### Minor Changes

- [#352](https://github.com/thisnick/agent-wechat/pull/352) [`498bd4e`](https://github.com/thisnick/agent-wechat/commit/498bd4e6f8a89e1f6bd9f435a1053fc2aae4c7bc) Thanks [@thisnick](https://github.com/thisnick)! - Add disabled-by-default direct voice calling: authenticated control/media WebSockets, single-call ownership, PCM SDK connections, CLI monitor/dial/answer controls, and an optional OpenClaw OpenAI audio bridge with separate calling allowlists. Add the opt-in native worker and internal call-media/audio libraries. Expose direct/conference kind and voice/video call type in call metadata, including same-account observer snapshots without ownership or audio access. Select call type when dialing and accept offers by identity/revision; remove redundant media flags and the unimplemented resume command. Advertise available calling capabilities only; missing flags mean unavailable. Use one `calls` API token scope for call state, control and owner-bound audio; messaging grants do not permit calls. Isolated live tests cover personal voice negotiation, duplex PCM and terminal handling. An accepted owner hangup completes known cleanup when it fences an unsent poll before the queued backend stop runs. Media security lifetime and physical device validation remain incomplete; the native worker is restricted to expiring isolated tests. Video and conference calling remain unavailable.

  Exchange raw PCM samples on media sockets with JSON stream setup; buffer, frame and pace client audio in the daemon instead of requiring CLI or OpenClaw clients to construct custom binary headers.

  Keep active direct voice calls connected across peer microphone mute and unmute updates without replacing their admitted media context.

  Report verified peer microphone mute/unmute as typed control events and current-call snapshots. Use WebSocket liveness for owner cleanup, attempt graceful call shutdown, and locally end abandoned sessions on restart while preserving uncertain network receipts.

  Configure voice and video permissions separately in OpenClaw. Group realtime speech settings, OpenAI SecretRef credentials and independent consultation model/timeouts under the voice configuration; keep unavailable video calls unclaimed.

### Patch Changes

- [#359](https://github.com/thisnick/agent-wechat/pull/359) [`b32fce8`](https://github.com/thisnick/agent-wechat/commit/b32fce8b7682807002622784166a10288bdade24) Thanks [@thisnick](https://github.com/thisnick)! - Validate the OpenClaw integration against 2026.10.9. No plugin changes were needed; the pinned Gateway and model-handoff smokes pass unchanged.

## 1.3.3

## 1.3.2

## 1.3.1

### Patch Changes

- [#345](https://github.com/thisnick/agent-wechat/pull/345) [`956459a`](https://github.com/thisnick/agent-wechat/commit/956459a75980a6099b1472bdceb1cdd72a4c1f47) Thanks [@thisnick](https://github.com/thisnick)! - Allow group mentions in quoted text replies, retaining the original mention names and quote reference across recovery. Add quotes for ordinary/shared stickers, music/video cards, shared contacts, static locations and forwarded-message summaries while keeping unsupported or recalled targets blocked.

## 1.3.1-beta.0

### Patch Changes

- [#345](https://github.com/thisnick/agent-wechat/pull/345) [`956459a`](https://github.com/thisnick/agent-wechat/commit/956459a75980a6099b1472bdceb1cdd72a4c1f47) Thanks [@thisnick](https://github.com/thisnick)! - Allow group mentions in quoted text replies, retaining the original mention names and quote reference across recovery. Add quotes for ordinary/shared stickers, music/video cards, shared contacts, static locations and forwarded-message summaries while keeping unsupported or recalled targets blocked.

## 1.3.0

### Minor Changes

- [#328](https://github.com/thisnick/agent-wechat/pull/328) [`28f8ea8`](https://github.com/thisnick/agent-wechat/commit/28f8ea85f08d2811b162dc84b228a3ab6c25f690) Thanks [@thisnick](https://github.com/thisnick)! - Receive and read static location pins from profile history as structured coordinates, place names and addresses, with a readable text body. Location cards provide a place search near the shared coordinates, a direct Google Maps pin and coordinate copying, without converting coordinates. Preserve the supplied map type and leave the coordinate system unknown. Show location-sharing notices (application subtype 17) as supplied text without joining live tracking. OpenClaw applies its existing sender, mention and recall rules. Retained static pins can recover into ordinary profile history; live-tracking controls remain separate and unsupported. Location thumbnails and official preview-cache compatibility are not implemented.

- [#340](https://github.com/thisnick/agent-wechat/pull/340) [`5aef80e`](https://github.com/thisnick/agent-wechat/commit/5aef80ef4c3b43ac655ff7c4900690b87dafeff6) Thanks [@thisnick](https://github.com/thisnick)! - Publish the Rust protocol and official-profile libraries, with their media and
  platform dependencies, as part of the native release. Add Rust library reference
  documentation, standalone package validation and checks for aligned dependency
  versions and safe publication recovery.

### Patch Changes

- [#332](https://github.com/thisnick/agent-wechat/pull/332) [`a064296`](https://github.com/thisnick/agent-wechat/commit/a064296263ddf11f0c26c30ef40d70f280bccdac) Thanks [@thisnick](https://github.com/thisnick)! - Restrict group-wide mentions to the group owner and administrators. Refresh the administrator list from WeChat into the official profile and expose administrator IDs and mention eligibility through group info. Check permission before queuing and submitting a new message, while retaining existing send receipts and idempotency.

  Show Everyone in the composer when the server permits it, preserve drafts after permission changes, and retain the existing behavior with older servers that omit the permission field.

- [`7527cfc`](https://github.com/thisnick/agent-wechat/commit/7527cfc455be74b258cba34f75f38523b59ba1c7) Thanks [@thisnick](https://github.com/thisnick)! - Declare the project MIT license in package metadata and include its text with npm packages, native release notices, desktop resources, and the native container. Preserve all existing third-party license notices.

- [#335](https://github.com/thisnick/agent-wechat/pull/335) [`e43e174`](https://github.com/thisnick/agent-wechat/commit/e43e1745f8beda37d560cb71eb2a8cdc46508c7a) Thanks [@thisnick](https://github.com/thisnick)! - Resolve OpenClaw message targets for native WeChat contacts whose IDs do not start with `wxid_`. Validate exact contact or direct-conversation identities and prevent display names or mutable aliases from redirecting sends.

- [#328](https://github.com/thisnick/agent-wechat/pull/328) [`28f8ea8`](https://github.com/thisnick/agent-wechat/commit/28f8ea85f08d2811b162dc84b228a3ab6c25f690) Thanks [@thisnick](https://github.com/thisnick)! - Show plain system notices, including location-sharing end notices, with their supplied text and without attributing the transport peer as their author. Desktop and web clients display them as centered notices without an avatar or sender name. Recall messages retain their separate author-evidence handling, and raw system XML is not exposed as message text.

- [#328](https://github.com/thisnick/agent-wechat/pull/328) [`28f8ea8`](https://github.com/thisnick/agent-wechat/commit/28f8ea85f08d2811b162dc84b228a3ab6c25f690) Thanks [@thisnick](https://github.com/thisnick)! - Correct the cancellation and codec-format fields in outgoing voice uploads so SILK notes declare format 4 in the transmitted request, including continuation and final ranges.

## 1.3.0-beta.1

## 1.3.0-beta.0

### Minor Changes

- [#328](https://github.com/thisnick/agent-wechat/pull/328) [`28f8ea8`](https://github.com/thisnick/agent-wechat/commit/28f8ea85f08d2811b162dc84b228a3ab6c25f690) Thanks [@thisnick](https://github.com/thisnick)! - Receive and read static location pins from profile history as structured coordinates, place names and addresses, with a readable text body. Location cards provide a place search near the shared coordinates, a direct Google Maps pin and coordinate copying, without converting coordinates. Preserve the supplied map type and leave the coordinate system unknown. Show location-sharing notices (application subtype 17) as supplied text without joining live tracking. OpenClaw applies its existing sender, mention and recall rules. Retained static pins can recover into ordinary profile history; live-tracking controls remain separate and unsupported. Location thumbnails and official preview-cache compatibility are not implemented.

### Patch Changes

- [#332](https://github.com/thisnick/agent-wechat/pull/332) [`a064296`](https://github.com/thisnick/agent-wechat/commit/a064296263ddf11f0c26c30ef40d70f280bccdac) Thanks [@thisnick](https://github.com/thisnick)! - Restrict group-wide mentions to the group owner and administrators. Refresh the administrator list from WeChat into the official profile and expose administrator IDs and mention eligibility through group info. Check permission before queuing and submitting a new message, while retaining existing send receipts and idempotency.

  Show Everyone in the composer when the server permits it, preserve drafts after permission changes, and retain the existing behavior with older servers that omit the permission field.

- [`7527cfc`](https://github.com/thisnick/agent-wechat/commit/7527cfc455be74b258cba34f75f38523b59ba1c7) Thanks [@thisnick](https://github.com/thisnick)! - Declare the project MIT license in package metadata and include its text with npm packages, native release notices, desktop resources, and the native container. Preserve all existing third-party license notices.

- [#335](https://github.com/thisnick/agent-wechat/pull/335) [`e43e174`](https://github.com/thisnick/agent-wechat/commit/e43e1745f8beda37d560cb71eb2a8cdc46508c7a) Thanks [@thisnick](https://github.com/thisnick)! - Resolve OpenClaw message targets for native WeChat contacts whose IDs do not start with `wxid_`. Validate exact contact or direct-conversation identities and prevent display names or mutable aliases from redirecting sends.

- [#328](https://github.com/thisnick/agent-wechat/pull/328) [`28f8ea8`](https://github.com/thisnick/agent-wechat/commit/28f8ea85f08d2811b162dc84b228a3ab6c25f690) Thanks [@thisnick](https://github.com/thisnick)! - Show plain system notices, including location-sharing end notices, with their supplied text and without attributing the transport peer as their author. Desktop and web clients display them as centered notices without an avatar or sender name. Recall messages retain their separate author-evidence handling, and raw system XML is not exposed as message text.

- [#328](https://github.com/thisnick/agent-wechat/pull/328) [`28f8ea8`](https://github.com/thisnick/agent-wechat/commit/28f8ea85f08d2811b162dc84b228a3ab6c25f690) Thanks [@thisnick](https://github.com/thisnick)! - Correct the cancellation and codec-format fields in outgoing voice uploads so SILK notes declare format 4 in the transmitted request, including continuation and final ranges.

## 1.2.0

## 1.1.0

### Minor Changes

- [#316](https://github.com/thisnick/agent-wechat/pull/316) [`8e007d7`](https://github.com/thisnick/agent-wechat/commit/8e007d70f04db207f9be34c913bceb759ca633fc) Thanks [@thisnick](https://github.com/thisnick)! - Add inline group mentions to the message composer, with member search, removable mentions and saved recipient identities. Keep attachment and mention actions in the bottom toolbar. Extend the native API to preserve inline positions using shared member names, and expose group mentions and quoted text replies through OpenClaw's existing message tool, including queued-send recovery.

### Patch Changes

- [#314](https://github.com/thisnick/agent-wechat/pull/314) [`34b0204`](https://github.com/thisnick/agent-wechat/commit/34b02044bd53357559a5d1fd125e9b3ef602399f) Thanks [@thisnick](https://github.com/thisnick)! - Send ordinary group-text mentions through repeated CLI --mention flags, --mention-all, and structured API/SDK options. Resolve visible names from the group profile and retain generated text/source metadata across send replay and official-format writeback. Recognize received all-members mentions and apply them to OpenClaw's group mention gate. Reject unsupported quote/media combinations and ambiguous member lists.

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

- [#232](https://github.com/thisnick/agent-wechat/pull/232) [`b281c4c`](https://github.com/thisnick/agent-wechat/commit/b281c4cbc9e0d874bfb852bddf9668b8159249b6) Thanks [@thisnick](https://github.com/thisnick)! - Add default stored message history, keyword search and exact message lookup tools, restricted to the trusted current WeChat conversation for every requester, including owners. These default tools cannot select another thread or enumerate chats. History reads do not mark messages read or download media.

  Add current-thread attachment retrieval using verified cached bytes or bounded, server-owned downloads. Return managed file paths and prepared image content, with cache-only and strict quality options and explicit pending, expired and unavailable outcomes.

  Restore original attachment paths and attachment metadata in direct and group inputs. Retain bounded sender-admitted group context across restarts until the next mention, with explicit pending states, verified media and one prepared image preview. Preserve original mention facts and distinguish historical context from the current trigger.

- [#255](https://github.com/thisnick/agent-wechat/pull/255) [`673c2c3`](https://github.com/thisnick/agent-wechat/commit/673c2c3c41e96d5d76b42682ab88b79348963a70) Thanks [@thisnick](https://github.com/thisnick)! - Add native ordinary-file transfers up to 512 MiB, including large-file routing, upload completion receipts, verified download readback, and persisted file-message reservations. Apply the file limit consistently in the daemon, CLI, SDK, and OpenClaw while retaining the existing image, video, and voice limits. Stream large file retrievals in the CLI and OpenClaw without base64 conversion. Keep ordinary-file transfers from blocking account heartbeats and incoming sync. An operator can request full verification of a completed upload on the original job only when message submission has never started. Interrupted or uncertain message reservations require review before another send.

  Keep the submitted OpenClaw job ID and idempotency key available when status polling times out or fails, without repeating the send.

- [#241](https://github.com/thisnick/agent-wechat/pull/241) [`6c16321`](https://github.com/thisnick/agent-wechat/commit/6c16321abd7a8554a291bac0b2f65e95a39e89db) Thanks [@thisnick](https://github.com/thisnick)! - Add the current-conversation `wechat_recall` tool for own sent messages using exact stored message and server IDs, stable idempotency keys and explicit confirmed, rejected, pending or uncertain operation receipts. Outbound delivery results now expose verified stored IDs, including per-note voice receipts, instead of send or job IDs.

  Wait briefly for accepted media jobs to publish their stored message receipts before verification, using only reads of the same job. Missing receipts and partial or uncertain outcomes never trigger another send.

  Consume durable native recall events independently of model work. Invalidate buffered originals, quotes, attachment references and pending handoff proofs, suppress late media/transcription and automatic replies, and retain tombstones across restart. History and media tools stop exposing recalled content. Existing runtime transcripts and host-retained attachment bytes follow their existing retention policy.

  Bind custody revisions, host turns and reply keys to the exact source target so reused local message IDs admit the new message without accepting late callbacks or cached media from the old one.

- [#237](https://github.com/thisnick/agent-wechat/pull/237) [`4f82fd9`](https://github.com/thisnick/agent-wechat/commit/4f82fd96ffa30e87258df178feffb127e7a05393) Thanks [@thisnick](https://github.com/thisnick)! - Add macOS ARM64 and native Windows x64/ARM64 release targets, portable private-file and daemon ownership handling, and ownership-bound graceful shutdown. Extend verified npm provisioning and OpenClaw managed hosting to these targets. Build candidate artifacts on native CI workers; live account and official-app profile compatibility require separate platform acceptance and are not established by the offline smoke tests.

  Apply the same private directory/file protections to WXGF decoder and media encoder scratch data, including owner-only Windows ACLs.

  Create scratch files and directories with an explicit current-user owner and private permissions from the start, including when Windows runs with an elevated administrator token.

- [#261](https://github.com/thisnick/agent-wechat/pull/261) [`e12e189`](https://github.com/thisnick/agent-wechat/commit/e12e1899910641730927fb8f5d603d2f3f2c61f5) Thanks [@thisnick](https://github.com/thisnick)! - Add native quoted text replies through the send API, TypeScript SDK and `wx messages send` quote flags. Resolve the original from saved history using its local message ID and exact server ID, retain encrypted reference material for idempotent sends, and write accepted replies into supported profiles.

  Resolve saved quote targets for voice, video, files, link cards and quoted replies in addition to text and images. Initial quote sending has static and synthetic coverage; live server acceptance and recipient rendering remain unverified.

- [#243](https://github.com/thisnick/agent-wechat/pull/243) [`d123c6e`](https://github.com/thisnick/agent-wechat/commit/d123c6e12829ed64ad74ceca971b38952d8ba012) Thanks [@thisnick](https://github.com/thisnick)! - Restore received link/music/video share titles, descriptions and URLs with optional verified thumbnail previews. Add a durable `share` send type, CLI `--share` payload and current-conversation `wechat_send_share` tool. Share submission and thumbnail interoperability still require verification with live official installs.

- [#255](https://github.com/thisnick/agent-wechat/pull/255) [`673c2c3`](https://github.com/thisnick/agent-wechat/commit/673c2c3c41e96d5d76b42682ab88b79348963a70) Thanks [@thisnick](https://github.com/thisnick)! - Add normal/original video sends for MP4 sources through 50 MiB. Prepare and verify a compressed playback copy before uploading; original mode also uploads and verifies the unchanged source. Save prepared bytes and separate upload identities for recovery, preserve uncertain send handling, and expose videoQuality through the HTTP API, SDK, CLI --video-quality and OpenClaw message channelData. Honor OpenClaw forceDocument/asDocument to send media as ordinary files.

### Patch Changes

- [#271](https://github.com/thisnick/agent-wechat/pull/271) [`083d90d`](https://github.com/thisnick/agent-wechat/commit/083d90d40d47b4589e2e65b13770b95e6fc3b626) Thanks [@thisnick](https://github.com/thisnick)! - Batch local recall checks for quoted originals when reading history pages. Reuse
  one page-scoped journal lookup and grouped profile queries instead of repeating
  database reads for every quote. Preserve embedded excerpts, recall suppression,
  conversation boundaries and fresh checks on subsequent requests.

- [#286](https://github.com/thisnick/agent-wechat/pull/286) [`2c2a02c`](https://github.com/thisnick/agent-wechat/commit/2c2a02c704a563dafcdb9c616ce22ec70e620d4b) Thanks [@thisnick](https://github.com/thisnick)! - Render compact link cards, images and stickers inside quotes using the received reply content. Include structured quoted article, music and video cards in the API, and support eligible shared-sticker originals and thumbnails through the validated media pipeline. Preserve reply-owned media, account isolation and recall restrictions without fetching stored originals to fill quotes. Keep older OpenClaw queued excerpts compatible with the new display fields while retaining checks on their original content. Show the reply text in desktop notifications for quoted replies instead of labeling them as attachments.

- [#294](https://github.com/thisnick/agent-wechat/pull/294) [`312ffc9`](https://github.com/thisnick/agent-wechat/commit/312ffc95c2a40fe32dee92c227decbf6e2b64c19) Thanks [@thisnick](https://github.com/thisnick)! - Speed up chat opening with reusable read-only database connections for daemon-owned profiles, batched attachment metadata and an immediate event-stream heartbeat. Keep offline inspection on source-preserving snapshots.

  Reuse authenticated conversation caches by last message ID with a five-minute history validation limit, retain hidden cached history across sign-out, catch up missed changes before restoring messages, and avoid redundant startup and foreground reloads. Cancel obsolete history requests when switching chats.

  Show contact photos and group member collages in the chat header on narrow screens, using the same avatar cache as the conversation list.

- [#252](https://github.com/thisnick/agent-wechat/pull/252) [`4591315`](https://github.com/thisnick/agent-wechat/commit/45913156c8baeb945d2db147067a499b24649018) Thanks [@thisnick](https://github.com/thisnick)! - Declare `wechat_send_share` in the plugin manifest's `contracts.tools`. OpenClaw drops tools a plugin registers without declaring them, so agents never saw the share tool and `openclaw plugins doctor` reported an error.

- [#268](https://github.com/thisnick/agent-wechat/pull/268) [`f31be38`](https://github.com/thisnick/agent-wechat/commit/f31be388fc17807657555a0130df72da85cc79e5) Thanks [@thisnick](https://github.com/thisnick)! - Reuse a history request's captured profile snapshot when checking quoted-message recalls, avoiding repeated full-profile copies and hashing. Capture unfiltered history membership without reading message bodies, then load and normalize only the delivered page. Preserve fresh reads between requests, content search and recall suppression.

- [#236](https://github.com/thisnick/agent-wechat/pull/236) [`16824e7`](https://github.com/thisnick/agent-wechat/commit/16824e7bad780b18519c7f017a9ae05511ee3857) Thanks [@thisnick](https://github.com/thisnick)! - Accept complete images with trailing source data while preserving downloaded bytes and integrity hashes. Use format-specific JPEG, PNG, GIF and WebP boundaries, decode static WebP images correctly, retain animated frames, and report fixed image-validation reasons instead of a generic media-processing failure.

  Read supported incoming WXGF containers through a bounded FFmpeg decoder, retaining original bytes in the server and official DAT cache. Provide separately encrypted, source-bound JPEG still previews for OpenClaw vision and quote retrieval. Source animation timing/transparency and sticker sending remain outside this change.

  Download incoming files advertising attachment encryption version 0 through the verified native CDN path, preserving strict advertised size/checksum validation. Report unsupported or malformed attachment metadata as specific media errors instead of `unsupported_profile`; PDFs remain byte-preserving file-path references in OpenClaw.

- [#230](https://github.com/thisnick/agent-wechat/pull/230) [`54c884c`](https://github.com/thisnick/agent-wechat/commit/54c884c70c3e41d9fa2dd0c99d74f1d16d41f415) Thanks [@thisnick](https://github.com/thisnick)! - Mark whole WeChat threads read after successful inbound handling by default, including commands handled without a model call. The new `native.readPolicy: "on_inbound"` does not require conversation access or model-input confirmation. Retain pending reads across restarts without replaying the message. Ignored messages, pending media and failed handling do not initiate a read. Explicit `never` and `on_model_dispatch` policies remain available.

- [#222](https://github.com/thisnick/agent-wechat/pull/222) [`dad905d`](https://github.com/thisnick/agent-wechat/commit/dad905dad01bc6b1c7237604244592be54e2c6a2) Thanks [@thisnick](https://github.com/thisnick)! - Validate supported official table columns by name instead of physical order. Previously, an unread table with `create_time` before `local_id` could let a new message reach history but fail the thread update, preventing OpenClaw from receiving its committed event. Preserve strict column attributes, keys and indexes, and recover retained messages without another network send or duplicate event.

- [#244](https://github.com/thisnick/agent-wechat/pull/244) [`c49f335`](https://github.com/thisnick/agent-wechat/commit/c49f335362a145b18fb10e876b5c240868af4c7f) Thanks [@thisnick](https://github.com/thisnick)! - Add experimental handling for the server-directed LAN challenge during desktop phone/QR login. Advertise local IPv4 addresses through the native login service and answer the phone's temporary TCP token exchange, with cancellation, expiry and one upload per attempt. Live challenge acceptance remains unverified.

- [#220](https://github.com/thisnick/agent-wechat/pull/220) [`afbeddc`](https://github.com/thisnick/agent-wechat/commit/afbeddcfe83f5812f28581c66a08821bbc5f28a1) Thanks [@thisnick](https://github.com/thisnick)! - Resolve continued native message pages from their retained message IDs instead of decoding the entire thread again for every page. Preserve stable membership, current edits, deletion tombstones and account/query checks. Allow a bounded thirty-minute history view so large downloads can finish without the former five-minute cursor expiry.

- [#270](https://github.com/thisnick/agent-wechat/pull/270) [`621298c`](https://github.com/thisnick/agent-wechat/commit/621298c4143d87d554153587f14452acbb785589) Thanks [@thisnick](https://github.com/thisnick)! - Register wechat_login explicitly for native account login from any OpenClaw channel. Return the daemon's QR as a direct image, reuse pending login operations, and support bounded start/wait polling, status, disconnect, logout and explicitly confirmed credential forgetting. Preserve invocation cancellation and account/configuration boundaries.

- [#270](https://github.com/thisnick/agent-wechat/pull/270) [`621298c`](https://github.com/thisnick/agent-wechat/commit/621298c4143d87d554153587f14452acbb785589) Thanks [@thisnick](https://github.com/thisnick)! - Use only the quoted content embedded in replies delivered by WeChat's server protocol. Include parsed quote text, link-card fields, image availability and sender metadata in normal message responses without substituting a stored original. Remove `GET /messages/{id}/quote`, the SDK's `quotedMessage` method and the separate quote-resolution response types; read quotes through the normal message endpoint and message lists. Keep local recall checks and quoted-author admission. Retrieve images using quote-owned metadata; preserve comments and unavailable status for other quoted media. Sending quoted replies continues through the normal send endpoint with the stored target's message ID and server ID.

- [#234](https://github.com/thisnick/agent-wechat/pull/234) [`a59b59d`](https://github.com/thisnick/agent-wechat/commit/a59b59d0a0dd465d5991daa72f47a5f9ed9431fc) Thanks [@thisnick](https://github.com/thisnick)! - Support text and image quotes with parent-bound same-chat original lookup, bounded embedded-content fallback when the original is absent, and verified quoted-image delivery to OpenClaw. Preserve comments and explicit pending/expired status, keep image source identity, enforce quoted-author admission for default tools, and restore bounded forwarded chat bundle rendering from the stable release.

- [#217](https://github.com/thisnick/agent-wechat/pull/217) [`cc5a217`](https://github.com/thisnick/agent-wechat/commit/cc5a2175ad7fd5ae972f2126aaa1e2498575faf9) Thanks [@thisnick](https://github.com/thisnick)! - Keep generated release notes outside the build checkout so native release manifests correctly identify clean source. Reject dirty architecture fragments before publishing release assets, rather than waiting for the npm and image publication gates.

- [#223](https://github.com/thisnick/agent-wechat/pull/223) [`700f2c1`](https://github.com/thisnick/agent-wechat/commit/700f2c132eecd0fe16a80b5fee10efd1d2c3fdb9) Thanks [@thisnick](https://github.com/thisnick)! - Make whole-thread marking the only public read operation. Remove message-selection flags and request fields, keep expected-version checks, and mark a thread after confirmed OpenClaw model handoff unless reads are disabled. Add durable native cross-device read notifications that retain uncertain outcomes without automatic resubmission. Apply recognized incoming unread-clear controls while retaining unsupported session-exit behavior.

- [#228](https://github.com/thisnick/agent-wechat/pull/228) [`b4c9e8a`](https://github.com/thisnick/agent-wechat/commit/b4c9e8a1886abdf773d9cefff45474646fcef9d7) Thanks [@thisnick](https://github.com/thisnick)! - Receive incoming work over an authenticated persistent WeChat connection and sync immediately on native push notifications. Preserve server-directed heartbeats and transport keepalives, reconnect with bounded backoff, and fall back to heartbeat polling when the persistent connection is unavailable. Expose the active incoming transport in account status and retain durable sync, account isolation and logout fences.

  Bound stalled HTTP event streams so OpenClaw can reconnect and replay its durable cursor after a network interruption, including connections that remain open without receiving keepalives.

- [#248](https://github.com/thisnick/agent-wechat/pull/248) [`112ad51`](https://github.com/thisnick/agent-wechat/commit/112ad51a96491a060495bac661a77783ec16597c) Thanks [@thisnick](https://github.com/thisnick)! - Send outgoing voice as notes of up to 60 seconds, WeChat's single-message limit, instead of 10-second notes. Longer audio splits into the fewest equal-length notes and keeps per-note IDs, partial results and `needs_review` on uncertainty. Notes above 32 KiB of SILK (about 15 seconds) are uploaded as consecutive offset ranges of one voice message; that upload path has offline fixtures only and still requires live verification.

- [#280](https://github.com/thisnick/agent-wechat/pull/280) [`063f072`](https://github.com/thisnick/agent-wechat/commit/063f0726bef6f37252b21c5716bd1b31d2344a8a) Thanks [@thisnick](https://github.com/thisnick)! - Validate the OpenClaw integration against 2026.10.7. Source development and CI now use Node 24.22.1 or newer; the standalone CLI's Node requirement is unchanged.

- [#296](https://github.com/thisnick/agent-wechat/pull/296) [`6edded4`](https://github.com/thisnick/agent-wechat/commit/6edded4e950883a502eac4cd5d18b05f2bd0b435) Thanks [@thisnick](https://github.com/thisnick)! - Keep group history that an earlier release saved with an unsupported quote. When a later daemon can read that quoted message, the OpenClaw channel no longer treats it as changed and holds new mentions in the group for review.

- [#262](https://github.com/thisnick/agent-wechat/pull/262) [`c1147ed`](https://github.com/thisnick/agent-wechat/commit/c1147edca08fc2cdb126ac591a54b67b75077f37) Thanks [@thisnick](https://github.com/thisnick)! - Match official recall rows and notices, derive API sender and direction from existing message and receipt evidence without new author columns, and remove recalled entries from supported official message search indexes. Keep unknown authors unset and leave unsupported index layouts pending for repair.

- [#282](https://github.com/thisnick/agent-wechat/pull/282) [`3f55bd1`](https://github.com/thisnick/agent-wechat/commit/3f55bd14ff6522467a05c87535635ded52a95e21) Thanks [@thisnick](https://github.com/thisnick)! - Expose saved direct-chat and group notification preferences as nullable `muted` values on thread lists and detail, using batched local reads per page. Receive phone contact changes through the independent contact sync stream, retain unsupported controls, and preserve official cursor publication and restart fences. Profile exports also wait for the contact checkpoint receipt. Ignore unmapped contact notices without selectors so they cannot interrupt message catch-up.

  Add native desktop notifications for new incoming messages in known unmuted chats, including when the window is hidden. Suppress history, outgoing messages, duplicates, stale mute state and the currently focused conversation. Add a settings toggle and click-to-open navigation.

  Support direct-chat mute/unmute through the existing thread notification API and CLI alongside group controls. Add signed desktop update discovery, channel settings, verified downloads, graceful install/restart, and final-artifact update manifests in the release workflow.

- [#253](https://github.com/thisnick/agent-wechat/pull/253) [`e259b46`](https://github.com/thisnick/agent-wechat/commit/e259b462a7dc7e6511a2680cb76c84b066229bb1) Thanks [@thisnick](https://github.com/thisnick)! - Correct metadata for voice notes uploaded in multiple requests by including the client-ID buffer only in the first request. Notes continue to support up to 60 seconds.

## 1.0.0-beta.20

## 1.0.0-beta.19

### Patch Changes

- [#296](https://github.com/thisnick/agent-wechat/pull/296) [`6edded4`](https://github.com/thisnick/agent-wechat/commit/6edded4e950883a502eac4cd5d18b05f2bd0b435) Thanks [@thisnick](https://github.com/thisnick)! - Keep group history that an earlier release saved with an unsupported quote. When a later daemon can read that quoted message, the OpenClaw channel no longer treats it as changed and holds new mentions in the group for review.

## 1.0.0-beta.18

### Patch Changes

- [#294](https://github.com/thisnick/agent-wechat/pull/294) [`312ffc9`](https://github.com/thisnick/agent-wechat/commit/312ffc95c2a40fe32dee92c227decbf6e2b64c19) Thanks [@thisnick](https://github.com/thisnick)! - Speed up chat opening with reusable read-only database connections for daemon-owned profiles, batched attachment metadata and an immediate event-stream heartbeat. Keep offline inspection on source-preserving snapshots.

  Reuse authenticated conversation caches by last message ID with a five-minute history validation limit, retain hidden cached history across sign-out, catch up missed changes before restoring messages, and avoid redundant startup and foreground reloads. Cancel obsolete history requests when switching chats.

  Show contact photos and group member collages in the chat header on narrow screens, using the same avatar cache as the conversation list.

## 1.0.0-beta.17

### Patch Changes

- [#286](https://github.com/thisnick/agent-wechat/pull/286) [`2c2a02c`](https://github.com/thisnick/agent-wechat/commit/2c2a02c704a563dafcdb9c616ce22ec70e620d4b) Thanks [@thisnick](https://github.com/thisnick)! - Render compact link cards, images and stickers inside quotes using the received reply content. Include structured quoted article, music and video cards in the API, and support eligible shared-sticker originals and thumbnails through the validated media pipeline. Preserve reply-owned media, account isolation and recall restrictions without fetching stored originals to fill quotes. Keep older OpenClaw queued excerpts compatible with the new display fields while retaining checks on their original content. Show the reply text in desktop notifications for quoted replies instead of labeling them as attachments.

## 1.0.0-beta.16

### Patch Changes

- [#282](https://github.com/thisnick/agent-wechat/pull/282) [`3f55bd1`](https://github.com/thisnick/agent-wechat/commit/3f55bd14ff6522467a05c87535635ded52a95e21) Thanks [@thisnick](https://github.com/thisnick)! - Expose saved direct-chat and group notification preferences as nullable `muted` values on thread lists and detail, using batched local reads per page. Receive phone contact changes through the independent contact sync stream, retain unsupported controls, and preserve official cursor publication and restart fences. Profile exports also wait for the contact checkpoint receipt. Ignore unmapped contact notices without selectors so they cannot interrupt message catch-up.

  Add native desktop notifications for new incoming messages in known unmuted chats, including when the window is hidden. Suppress history, outgoing messages, duplicates, stale mute state and the currently focused conversation. Add a settings toggle and click-to-open navigation.

  Support direct-chat mute/unmute through the existing thread notification API and CLI alongside group controls. Add signed desktop update discovery, channel settings, verified downloads, graceful install/restart, and final-artifact update manifests in the release workflow.

## 1.0.0-beta.15

### Patch Changes

- [#280](https://github.com/thisnick/agent-wechat/pull/280) [`063f072`](https://github.com/thisnick/agent-wechat/commit/063f0726bef6f37252b21c5716bd1b31d2344a8a) Thanks [@thisnick](https://github.com/thisnick)! - Validate the OpenClaw integration against 2026.10.7. Source development and CI now use Node 24.22.1 or newer; the standalone CLI's Node requirement is unchanged.

## 1.0.0-beta.14

### Minor Changes

- [#279](https://github.com/thisnick/agent-wechat/pull/279) [`e31e6c4`](https://github.com/thisnick/agent-wechat/commit/e31e6c47a1c49bd1884403bc7acc1854c07bb43f) Thanks [@thisnick](https://github.com/thisnick)! - Add the AgentWechat desktop app for macOS, Windows and Ubuntu x64/ARM64, with a bundled local hub and CLI, system-keyring credentials, optional HTTPS network access and native file saving. Integrate signed Windows installers and notarized macOS packages into the prerelease release flow. Keep the standalone CLI independent, with protected credential files and a confirmed profile-removal command that retains local files.

  Add a browser chat client with account and group management, quoted replies, confirmed recalls, shared-link cards, searchable history, message previews and group avatars. Support photo/video viewing, zoom and swipe navigation, voice playback, original downloads, visible-avatar refresh, version-checked unread clearing and event-stream updates. Remember recent chats, drafts and verified media on the device without resending uncertain operations.

  Download received thumbnails and voice notes on the hub, and apply a per-account 50 MB default limit to automatic image, video, file and sticker downloads. Expose the policy through Settings, the API and CLI. Batch thread summaries from existing profile data without upstream requests or a separate stored preview model. Improve native profile initialization, group-operation locking and Windows credential/profile handling, with isolated simulator coverage for client workflows.

## 1.0.0-beta.13

### Patch Changes

- [#271](https://github.com/thisnick/agent-wechat/pull/271) [`083d90d`](https://github.com/thisnick/agent-wechat/commit/083d90d40d47b4589e2e65b13770b95e6fc3b626) Thanks [@thisnick](https://github.com/thisnick)! - Batch local recall checks for quoted originals when reading history pages. Reuse
  one page-scoped journal lookup and grouped profile queries instead of repeating
  database reads for every quote. Preserve embedded excerpts, recall suppression,
  conversation boundaries and fresh checks on subsequent requests.

- [#268](https://github.com/thisnick/agent-wechat/pull/268) [`f31be38`](https://github.com/thisnick/agent-wechat/commit/f31be388fc17807657555a0130df72da85cc79e5) Thanks [@thisnick](https://github.com/thisnick)! - Reuse a history request's captured profile snapshot when checking quoted-message recalls, avoiding repeated full-profile copies and hashing. Capture unfiltered history membership without reading message bodies, then load and normalize only the delivered page. Preserve fresh reads between requests, content search and recall suppression.

- [#270](https://github.com/thisnick/agent-wechat/pull/270) [`621298c`](https://github.com/thisnick/agent-wechat/commit/621298c4143d87d554153587f14452acbb785589) Thanks [@thisnick](https://github.com/thisnick)! - Register wechat_login explicitly for native account login from any OpenClaw channel. Return the daemon's QR as a direct image, reuse pending login operations, and support bounded start/wait polling, status, disconnect, logout and explicitly confirmed credential forgetting. Preserve invocation cancellation and account/configuration boundaries.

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

- [#262](https://github.com/thisnick/agent-wechat/pull/262) [`c1147ed`](https://github.com/thisnick/agent-wechat/commit/c1147edca08fc2cdb126ac591a54b67b75077f37) Thanks [@thisnick](https://github.com/thisnick)! - Match official recall rows and notices, derive API sender and direction from existing message and receipt evidence without new author columns, and remove recalled entries from supported official message search indexes. Keep unknown authors unset and leave unsupported index layouts pending for repair.

## 1.0.0-beta.11

### Patch Changes

- [#252](https://github.com/thisnick/agent-wechat/pull/252) [`4591315`](https://github.com/thisnick/agent-wechat/commit/45913156c8baeb945d2db147067a499b24649018) Thanks [@thisnick](https://github.com/thisnick)! - Declare `wechat_send_share` in the plugin manifest's `contracts.tools`. OpenClaw drops tools a plugin registers without declaring them, so agents never saw the share tool and `openclaw plugins doctor` reported an error.

- [#253](https://github.com/thisnick/agent-wechat/pull/253) [`e259b46`](https://github.com/thisnick/agent-wechat/commit/e259b462a7dc7e6511a2680cb76c84b066229bb1) Thanks [@thisnick](https://github.com/thisnick)! - Correct metadata for voice notes uploaded in multiple requests by including the client-ID buffer only in the first request. Notes continue to support up to 60 seconds.

## 1.0.0-beta.10

### Patch Changes

- [#248](https://github.com/thisnick/agent-wechat/pull/248) [`112ad51`](https://github.com/thisnick/agent-wechat/commit/112ad51a96491a060495bac661a77783ec16597c) Thanks [@thisnick](https://github.com/thisnick)! - Send outgoing voice as notes of up to 60 seconds, WeChat's single-message limit, instead of 10-second notes. Longer audio splits into the fewest equal-length notes and keeps per-note IDs, partial results and `needs_review` on uncertainty. Notes above 32 KiB of SILK (about 15 seconds) are uploaded as consecutive offset ranges of one voice message; that upload path has offline fixtures only and still requires live verification.

## 1.0.0-beta.9

### Minor Changes

- [#241](https://github.com/thisnick/agent-wechat/pull/241) [`6c16321`](https://github.com/thisnick/agent-wechat/commit/6c16321abd7a8554a291bac0b2f65e95a39e89db) Thanks [@thisnick](https://github.com/thisnick)! - Add the current-conversation `wechat_recall` tool for own sent messages using exact stored message and server IDs, stable idempotency keys and explicit confirmed, rejected, pending or uncertain operation receipts. Outbound delivery results now expose verified stored IDs, including per-note voice receipts, instead of send or job IDs.

  Wait briefly for accepted media jobs to publish their stored message receipts before verification, using only reads of the same job. Missing receipts and partial or uncertain outcomes never trigger another send.

  Consume durable native recall events independently of model work. Invalidate buffered originals, quotes, attachment references and pending handoff proofs, suppress late media/transcription and automatic replies, and retain tombstones across restart. History and media tools stop exposing recalled content. Existing runtime transcripts and host-retained attachment bytes follow their existing retention policy.

  Bind custody revisions, host turns and reply keys to the exact source target so reused local message IDs admit the new message without accepting late callbacks or cached media from the old one.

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

- [#232](https://github.com/thisnick/agent-wechat/pull/232) [`b281c4c`](https://github.com/thisnick/agent-wechat/commit/b281c4cbc9e0d874bfb852bddf9668b8159249b6) Thanks [@thisnick](https://github.com/thisnick)! - Add default stored message history, keyword search and exact message lookup tools, restricted to the trusted current WeChat conversation for every requester, including owners. These default tools cannot select another thread or enumerate chats. History reads do not mark messages read or download media.

  Add current-thread attachment retrieval using verified cached bytes or bounded, server-owned downloads. Return managed file paths and prepared image content, with cache-only and strict quality options and explicit pending, expired and unavailable outcomes.

  Restore original attachment paths and attachment metadata in direct and group inputs. Retain bounded sender-admitted group context across restarts until the next mention, with explicit pending states, verified media and one prepared image preview. Preserve original mention facts and distinguish historical context from the current trigger.

## 1.0.0-beta.5

### Patch Changes

- [#230](https://github.com/thisnick/agent-wechat/pull/230) [`54c884c`](https://github.com/thisnick/agent-wechat/commit/54c884c70c3e41d9fa2dd0c99d74f1d16d41f415) Thanks [@thisnick](https://github.com/thisnick)! - Mark whole WeChat threads read after successful inbound handling by default, including commands handled without a model call. The new `native.readPolicy: "on_inbound"` does not require conversation access or model-input confirmation. Retain pending reads across restarts without replaying the message. Ignored messages, pending media and failed handling do not initiate a read. Explicit `never` and `on_model_dispatch` policies remain available.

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

### Minor Changes

- [#211](https://github.com/thisnick/agent-wechat/pull/211) [`e743310`](https://github.com/thisnick/agent-wechat/commit/e743310cd08df14d6595ac1b3481f65a2194c118) Thanks [@thisnick](https://github.com/thisnick)! - Decide WeChat access with OpenClaw's channel ingress policy instead of a local copy of it. DM and group sender gates, per-group overrides, control-command authorization and @mention gating now come from core, so `accessGroup:<name>` entries work in `allowFrom`, `groupAllowFrom` and per-group `allowFrom`. Existing configs keep their behavior, with two exceptions:

  - The pairing store no longer admits group senders or authorizes commands. WeChat has no pairing flow, so the store is normally empty.
  - `dmPolicy: "open"` without `"*"` in `allowFrom` still admits everyone, but now logs a reminder to add `"*"`.

## 0.15.6

### Patch Changes

- [#208](https://github.com/thisnick/agent-wechat/pull/208) [`82a1cd9`](https://github.com/thisnick/agent-wechat/commit/82a1cd9d6f7690a976ae5531d6dab31600d5731f) Thanks [@thisnick](https://github.com/thisnick)! - Load on OpenClaw 2026.10.2, which removed the `channel-message`, `channel-reply-pipeline`, `config-runtime` and `command-auth` SDK subpaths. Outbound and reply-pipeline helpers now come from `channel-outbound`, group-policy helpers from `runtime-group-policy`, and sender command authorization is resolved in the plugin with the same rules as before. Still works on 2026.9.x.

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

### Minor Changes

- [#190](https://github.com/thisnick/agent-wechat/pull/190) [`1f3c5eb`](https://github.com/thisnick/agent-wechat/commit/1f3c5eb549d2b18c25f4916f1bf939c05a22245d) Thanks [@thisnick](https://github.com/thisnick)! - Trigger missing video downloads through WeChat's native queue, return only complete message-matching MP4 data for full-quality requests, keep raw video metadata out of OpenClaw pending messages, and allow base64-wrapped uploads up to the explicit 128 MiB media limit.

## 0.13.0

### Minor Changes

- [#187](https://github.com/thisnick/agent-wechat/pull/187) [`93cdb04`](https://github.com/thisnick/agent-wechat/commit/93cdb0482629b90f48ade6aa7dc111586f8117c8) Thanks [@thisnick](https://github.com/thisnick)! - Return the requested image quality without silently substituting a thumbnail. The CLI requests full resolution by default; use --thumbnail for the cached preview. HTTP clients that omit quality retain the legacy thumbnail-first behavior.

  Validate cached file attachments against their message's size and content hash before returning them, and reject titles containing filesystem paths.

- [#187](https://github.com/thisnick/agent-wechat/pull/187) [`641367c`](https://github.com/thisnick/agent-wechat/commit/641367c3e586ea7529d7d9d23f3698a673bcfdef) Thanks [@thisnick](https://github.com/thisnick)! - Request missing files and full images through WeChat's native queue from the media endpoint on supported AMD64 and ARM64 builds, preserving sender identity for groups, self-sent messages, and File Transfer. Reuse a process-scoped helper, suppress duplicate submissions, and return data only after cache validation. Preserve legacy image selection for clients that omit quality; OpenClaw requests full images explicitly. Voice and video retain cached retrieval without native triggering.

- [#187](https://github.com/thisnick/agent-wechat/pull/187) [`dbf508d`](https://github.com/thisnick/agent-wechat/commit/dbf508de6426be2635722aa464e661a3a921b96e) Thanks [@thisnick](https://github.com/thisnick)! - Persist inbound WeChat attachments in OpenClaw-managed local storage with a configurable per-file size limit. Include every file path in agent-visible context, retry unavailable catch-up attachments, retain only the latest image in the single visual-media slot, paginate chat/message polling, and preserve group catch-up cursors across gateway restarts.

## 0.12.2

### Patch Changes

- [#185](https://github.com/thisnick/agent-wechat/pull/185) [`d583f94`](https://github.com/thisnick/agent-wechat/commit/d583f9490e65264faf08244cf916cb98ed6818fd) Thanks [@thisnick](https://github.com/thisnick)! - Fix frozen container rendering by running Xvfb and x11vnc as the WeChat user, while preserving read-only VNC. Store proxy configuration in a private runtime directory so proxied containers can restart reliably.

  Verify that chat selection opens the requested chat before reporting success, resolve reordered chats at click time, and keep repeated ARM chat selection from closing the active chat.

  Support both Send and Send(S) buttons and the nested message composer layout in newer WeChat builds.

## 0.12.1

### Patch Changes

- [#183](https://github.com/thisnick/agent-wechat/pull/183) [`1eafaf8`](https://github.com/thisnick/agent-wechat/commit/1eafaf8c830034f9047de3c910dd0fa370a16591) Thanks [@thisnick](https://github.com/thisnick)! - Support database and image access plus chat selection on WeChat Linux 4.1.13.23 for x86_64 (build ce28c347) and ARM64 (build e9f1cd04), including masked database credentials and the ARM build's ordered session-map layout.

## 0.12.0

### Minor Changes

- [#162](https://github.com/thisnick/agent-wechat/pull/162) [`ee25d8f`](https://github.com/thisnick/agent-wechat/commit/ee25d8ff5b22272956c14dc0ab7169fae919aab1) Thanks [@thisnick](https://github.com/thisnick)! - Update for openclaw 2026.5+ compatibility:

  - Add `channelConfigs` metadata to `openclaw.plugin.json` so the gateway can validate config and load setup surfaces before the plugin runtime imports (silences the "channel plugin manifest declares wechat without channelConfigs metadata" warning).
  - Replace deprecated `runtime.config.loadConfig()` calls with `runtime.config.current()`.
  - Add a `message` adapter via `createChannelMessageAdapterFromOutbound` from `openclaw/plugin-sdk/channel-message`. The legacy `outbound` adapter is kept for older openclaw versions.
  - Bump the `openclaw` peer dependency floor to `^2026.5.12`.

  The deprecated `outbound` adapter and `dispatchReplyWithBufferedBlockDispatcher` ingest flow continue to work via openclaw's compat shims; a follow-up release will migrate the monitor's dispatch path to `core.channel.turn.runPrepared(...)`.

- [#174](https://github.com/thisnick/agent-wechat/pull/174) [`2cdd77b`](https://github.com/thisnick/agent-wechat/commit/2cdd77b6ec040b4745c647c3dab1c6d8079309cc) Thanks [@thisnick](https://github.com/thisnick)! - Rename the OpenClaw plugin/channel id from `wechat` to `agent-wechat` and restore compatibility with OpenClaw 2026.8.x.

  OpenClaw's bundled official plugin catalog now reserves `wechat` (and `weixin`) as aliases of Tencent's `@tencent-weixin/openclaw-weixin` plugin, and the catalog is compiled into the openclaw JS bundle — so the id `wechat` gets hijacked: `plugins install` writes `plugins.entries.openclaw-weixin`, and `channels add --channel wechat` tries to install the Tencent plugin instead of this one. Patching `dist/channel-catalog.json` no longer helps.

  Changes:

  - Plugin id and channel id are now `agent-wechat`; config lives under `channels.agent-wechat`.
  - Dropped the `weixin` alias (catalog-reserved).
  - Imports moved from the removed bare `openclaw/plugin-sdk` export to `openclaw/plugin-sdk/core` (works on hosts >=2026.5.12, required on 2026.8.x).
  - `channelConfigs` metadata added to `package.json#openclaw` so 2026.8.x setup surfaces get the config schema.
  - `wechat:`-prefixed targets and allowlist entries are still accepted.

  Migration: rename the `channels.wechat` key to `channels.agent-wechat` and `plugins.entries.wechat` (or a stray `plugins.entries.openclaw-weixin`) to `plugins.entries.agent-wechat` in `openclaw.json`, then restart the gateway. Session/routing keys change with the channel id, so active conversation sessions reset.

## 0.11.15

### Patch Changes

- [#150](https://github.com/thisnick/agent-wechat/pull/150) [`80621fe`](https://github.com/thisnick/agent-wechat/commit/80621fec95a51b815785f92fa28403092caa0abd) Thanks [@thisnick](https://github.com/thisnick)! - fix(ci): pin npm to 11.12.1 for OIDC trusted publishing in release workflow

## 0.11.14

### Patch Changes

- [#148](https://github.com/thisnick/agent-wechat/pull/148) [`52056d9`](https://github.com/thisnick/agent-wechat/commit/52056d9b91243adcd890bf351af4a4a0e6c27604) Thanks [@thisnick](https://github.com/thisnick)! - Remove dead onboarding adapter that was deprecated in v0.11.10 but never deleted

## 0.11.13

## 0.11.12

### Patch Changes

- [#141](https://github.com/thisnick/agent-wechat/pull/141) [`5bd2938`](https://github.com/thisnick/agent-wechat/commit/5bd2938bda04def5d38b9e32146c3c5b26d45baf) Thanks [@thisnick](https://github.com/thisnick)! - Return "pending" instead of "unsupported" when voice data is not yet available in the database, so the extension retries instead of giving up.

## 0.11.11

### Patch Changes

- [#139](https://github.com/thisnick/agent-wechat/pull/139) [`c10d6ab`](https://github.com/thisnick/agent-wechat/commit/c10d6abc1dd96b1c4c6ef1b65968a62d6e0ace08) Thanks [@thisnick](https://github.com/thisnick)! - Add build profiles for new WeChat builds (3eda8254 aarch64, eba86b80 x86_64) with updated chat selection offsets and image XOR masks. Detach Frida hook after selectSession returns to restore function prologue.

## 0.11.10

### Patch Changes

- [#137](https://github.com/thisnick/agent-wechat/pull/137) [`9cb14d9`](https://github.com/thisnick/agent-wechat/commit/9cb14d9d0c153045805011b480b1fad780b9865c) Thanks [@thisnick](https://github.com/thisnick)! - Update openclaw dependency and fix breaking changes from plugin SDK refactor. Imports moved to dedicated subpaths (`channel-targets`, `config-runtime`, `command-auth`, `account-id`, `channel-reply-pipeline`). Removed deprecated `onboarding` adapter.

## 0.11.9

## 0.11.8

## 0.11.7

## 0.11.6

## 0.11.5

## 0.11.4

## 0.11.3

## 0.11.2

## 0.11.1

## 0.11.0

## 0.10.2

## 0.10.1

## 0.10.0

## 0.9.5

## 0.9.4

### Patch Changes

- [#84](https://github.com/thisnick/agent-wechat/pull/84) [`f76123f`](https://github.com/thisnick/agent-wechat/commit/f76123f2dd49d9fe6e64bbed8107f3a476480dd5) Thanks [@thisnick](https://github.com/thisnick)! - Stop retrying media poll when server returns unsupported type, and add video (type 43) to media types

## 0.9.3

### Patch Changes

- [#82](https://github.com/thisnick/agent-wechat/pull/82) [`06df0ad`](https://github.com/thisnick/agent-wechat/commit/06df0ad6a1b93989f09a26bee438695fd15e2232) Thanks [@thisnick](https://github.com/thisnick)! - Remove WAL checkpoint background task

## 0.9.2

### Patch Changes

- [#80](https://github.com/thisnick/agent-wechat/pull/80) [`ed43536`](https://github.com/thisnick/agent-wechat/commit/ed43536f1feaa28e0c276627dc4fdfda22870e75) Thanks [@thisnick](https://github.com/thisnick)! - Fix window activation targeting wrong window (e.g. "What's New" popup instead of main WeChat window)

## 0.9.1

### Patch Changes

- [#78](https://github.com/thisnick/agent-wechat/pull/78) [`5540a7f`](https://github.com/thisnick/agent-wechat/commit/5540a7f11283b5491d4f07e931fda13b7120be69) Thanks [@thisnick](https://github.com/thisnick)! - Update openclaw dependency to >=2026.3.2 and adapt readAllowFromStore call to new object-parameter signature

## 0.9.0

## 0.8.5

### Patch Changes

- [#72](https://github.com/thisnick/agent-wechat/pull/72) [`6be485a`](https://github.com/thisnick/agent-wechat/commit/6be485a7d7554d7e72e9e789ac011708eaa8f289) Thanks [@thisnick](https://github.com/thisnick)! - Fix @agent /command regex to support multi-word agent display names by using WeChat's hair space (U+2005) as the mention boundary instead of splitting on all whitespace

## 0.8.4

## 0.8.3

## 0.8.2

### Patch Changes

- [#66](https://github.com/thisnick/agent-wechat/pull/66) [`d730a10`](https://github.com/thisnick/agent-wechat/commit/d730a100a22a92d68bfa629a7f2c632befe3265c) Thanks [@thisnick](https://github.com/thisnick)! - Restore reliable group command handling for mention-prefixed commands such as `@agent /compact`.

  - Normalize WeChat command bodies so leading group mention tokens are stripped before command detection/authorization.
  - Use command-aware detection (`isControlCommandMessage`) in monitor gating paths.
  - Add a WeChat mention adapter so downstream command parsing also sees normalized command text.
  - Add tests covering mention-prefixed command normalization behavior.

## 0.8.1

### Patch Changes

- [#65](https://github.com/thisnick/agent-wechat/pull/65) [`e695cb5`](https://github.com/thisnick/agent-wechat/commit/e695cb5a1de0e747bd85037c29eb77ec484bcf1a) Thanks [@thisnick](https://github.com/thisnick)! - Harden WeChat inbound policy and command handling to align with OpenClaw channel security patterns.

  - Add centralized access-control logic for DM/group policy resolution and inbound decisions.
  - Normalize WeChat IDs/allowlists (including wildcard support) before authorization checks.
  - Compute and pass `CommandAuthorized` in inbound context and block unauthorized group control commands.
  - Apply mention gating with authorized command bypass behavior and fix segment-level mention handling.
  - Disable NO_REPLY command-window batching by isolating command-bearing messages into per-message dispatch.
  - Add group override support (`enabled`, `groupPolicy`, `allowFrom`) and align onboarding/docs semantics for `groupAllowFrom`.
  - Add unit tests for policy resolution, authorization, and mention/command gating behavior.

## 0.8.0

## 0.7.10

### Patch Changes

- [#56](https://github.com/thisnick/agent-wechat/pull/56) [`59e6061`](https://github.com/thisnick/agent-wechat/commit/59e6061e6836b683e734e80b7f9df82aca40d050) Thanks [@thisnick](https://github.com/thisnick)! - Revert READ_ONLY + busy_timeout DB reads back to immutable=1 with WAL checkpoint task. The READ_ONLY approach from #53 did not work as expected.

## 0.7.9

### Patch Changes

- [#53](https://github.com/thisnick/agent-wechat/pull/53) [`68a9a4e`](https://github.com/thisnick/agent-wechat/commit/68a9a4ea3871a7a4ee951ed29841fb5431924949) Thanks [@thisnick](https://github.com/thisnick)! - Fix stale WeChat DB reads by replacing immutable=1 with READ_ONLY + busy_timeout. WeChat DBs likely use DELETE journal mode where immutable=1 skips change-detection entirely. Also adds journal_mode logging to confirm the actual mode.

## 0.7.8

### Patch Changes

- [#51](https://github.com/thisnick/agent-wechat/pull/51) [`2d035a7`](https://github.com/thisnick/agent-wechat/commit/2d035a78544cee2b949a64cadaeee32ab0314400) Thanks [@thisnick](https://github.com/thisnick)! - Add periodic WAL checkpoint for fresh WeChat DB reads. A background task runs PASSIVE checkpoint every 3s, flushing WAL to the main DB file so immutable=1 reads see up-to-date data.

## 0.7.7

### Patch Changes

- [`f637558`](https://github.com/thisnick/agent-wechat/commit/f6375585be4939f6ed43c610910d585bee35a287) Thanks [@thisnick](https://github.com/thisnick)! - Rewrite README with improved setup flow, prerequisites, and limitations

## 0.7.6

### Patch Changes

- [#44](https://github.com/thisnick/agent-wechat/pull/44) [`feb823c`](https://github.com/thisnick/agent-wechat/commit/feb823c5add5bd5f08e451fa6dbfdff37b2d6e40) Thanks [@thisnick](https://github.com/thisnick)! - Re-extract DB credentials when new message databases appear after login

## 0.7.5

### Patch Changes

- [`109bb0f`](https://github.com/thisnick/agent-wechat/commit/109bb0f088c0291bea4adcdfd7f25347dc52d59b) Thanks [@thisnick](https://github.com/thisnick)! - Document hosted instance support and token configuration in README

## 0.7.4

## 0.7.3

## 0.7.2

## 0.7.1

## 0.7.0

## 0.6.0

## 0.5.0

### Minor Changes

- [`9b1e871`](https://github.com/thisnick/agent-wechat/commit/9b1e871d8666216fa295c44400e1108eeb34a4ef) Thanks [@thisnick](https://github.com/thisnick)! - Buffer non-mentioned group messages and inject as history context when a mention arrives. Only the latest media attachment is preserved to avoid flooding the agent.

## 0.4.1

### Patch Changes

- [#29](https://github.com/thisnick/agent-wechat/pull/29) [`5e53df8`](https://github.com/thisnick/agent-wechat/commit/5e53df8eadd9b37d7812b00bc9c96303dffb52a0) Thanks [@thisnick](https://github.com/thisnick)! - Remove unreliable shell-out for heartbeat wake; auth notifications use passive system events instead.

## 0.4.0

### Minor Changes

- [#27](https://github.com/thisnick/agent-wechat/pull/27) [`8b07604`](https://github.com/thisnick/agent-wechat/commit/8b076041933b892d3361398646ddf1deb2268fc5) Thanks [@thisnick](https://github.com/thisnick)! - Proactive auth notifications: agent is notified immediately when WeChat auth is lost and can attempt re-login using cached credentials. Aligned all types with latest openclaw plugin SDK.

## 0.3.1

### Patch Changes

- [`0b45fba`](https://github.com/thisnick/agent-wechat/commit/0b45fba481778f5f7791b9787621270e1a9d1a23) Thanks [@thisnick](https://github.com/thisnick)! - Fix group message mention gating not working

  The monitor was not checking `msg.isMentioned` before dispatching group messages, so all group messages were processed regardless of `requireMention` config. Now:

  - Skips group messages that require mention but weren't mentioned
  - Sets `WasMentioned` in the inbound context for framework-level mention awareness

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
