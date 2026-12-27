# Connected browser preview

`pnpm client:dev` starts the shared React client, its own real Rust hub and the
local synthetic upstream. No production endpoint, CLI configuration or official
profile is read. This is a development preview, not a packaged desktop client.

## Start

Install the pinned development prerequisites from `AGENTS.md`, then run:

```sh
pnpm install --frozen-lockfile
pnpm client:dev
```

The command builds `wx-dev` with the optimized test profile and prints a local
browser URL. Add an account, select **Simulate scan**, then **Simulate phone
approval**. The UI polls the real login operation and opens chats automatically.
A normal QR sign-in likewise requires only the phone's approval. The hub renews
unscanned codes automatically using its bounded refresh policy. The view reads
the login operation's QR generation and expiry timestamp, then fetches the new
PNG when that generation changes. The simulator PNG encodes a valid synthetic
`agentwechat-simulator:login:…` payload, never an official login URL.

The simulator gives each QR 120 seconds. The native protocol currently sets a
local 240-second QR expiry; this is not an expiry timestamp decoded from the
service response. The UI uses the hub's `expiresAt` for **Code refresh in …** and
requests up to three automatic renewals within a nine-minute login operation.
After scanning, the phone approval challenge keeps its own deadline. **Simulate
code expiry**, under **Simulator test controls**, exercises renewal early; normal
expiry requires no button press.

Reopening the same account after a page reload resumes its saved login operation,
including a QR already scanned on the phone. The tab stores only the login
request key and operation ID, scoped to the hub's server ID and account. A lost
login response retries the same key. A temporary lookup error does not start a
second login; an ended challenge can start a new attempt.

Open the URL in two browser tabs and choose the same account. Use **Simulator
controls** to inject incoming text, phone-originated self-sends, incoming image/file/video/voice or an animated sticker, an unavailable image, a rejection, or a lost send acknowledgment. Controls change synthetic
upstream state; messages pass through the actual hub sync/store/event pipeline.
No automatic fake replies are generated.

Text send requests use one stable key each. Queued, rejected and `needs_review`
receipts remain distinct. **Check status** reads the receipt and never resends.
Accepted history is fetched from the hub. The event stream resumes from the last
processed cursor; expired cursors rebuild views before continuing. Account and
conversation generations fence late requests.

**Find in conversation** searches that conversation's stored history on the hub,
including messages outside the browser's loaded page. **Load more matches**
continues the same query using the hub's cursor. Clearing the query restores the
chat; switching accounts or conversations discards any late search response.

Hover or focus a conversation to reveal **Pin/Unpin** and **Mute/Unmute** buttons.
Unread badges stay visible; a short hover panel shows chat information from the
loaded inventory. On touch screens, both actions stay visible. Right-click also
opens a menu. Pin and mute switches are available in Conversation details.
Pinned chats stay together at the top. Pinning updates the icon, switch and
section immediately while saving, then
uses the hub’s confirmed order. Rejected or uncertain changes return to the last
confirmed state and retain their recovery receipt. Both controls share one
pending operation; pinning
an unopened chat does not open it or clear its unread badge. Unknown pin state
can be refreshed. **Check status** recovers an uncertain change without resending
it, including after a reload. The hub must advertise pinning for that chat type,
and the connection key must have account management permission. File Transfer
and other unsupported built-in chats cannot be pinned.

The hub access key stays in memory. IndexedDB retains recent history, contacts,
verified media bytes, avatars, drafts and pending-operation receipts. Each record
is scoped to the hub address, its persistent server ID and the account. IDs and
cursors stay strings, including 64-bit server IDs. A change to a
draft or receipt is also noted in the tab's `sessionStorage` until IndexedDB has
it, so that a reload keeps it. Pending sends are checked by receipt after a
reload and are never automatically resent. Small preferences,
the last account, conversation and scroll anchor use local storage.

Returning to a valid web session opens the last signed-in account and conversation
automatically. Authentication is checked with the hub before restoring its cache.
Sign-out hides cached history and keeps it on this device for the same account's
next sign-in. Profile removal and **Clear temporary data** remove fetched data.
After event catch-up, conversations with an unchanged last message ID can reuse
their cached history. Changed or unavailable IDs cause a fresh history read.
Credentials are not copied into either browser store. **Settings → On this device**
shows usage and clears fetched data while preserving drafts and pending receipts.
Opening a cached conversation rechecks its history after five minutes, even when
the event stream is connected. Only a successful latest-history fetch renews that
time; event replay, opening the conversation and loading older pages do not.
Visible attachments share batched metadata reads, and bringing a connected app
back into focus does not reload every conversation.
If storage is unavailable, the client keeps working with memory and tab storage. The bootstrap secret
is saved privately inside the simulator workspace so a named preview can restart
without invalidating its preview link.

Ctrl+C stops only the children created by this command and removes disposable
state. To keep a named synthetic workspace:

```sh
pnpm client:dev --data-dir /path/to/new-simulator-data
pnpm client:dev --seed
```

`--seed` signs in a synthetic account and pre-populates direct and group chats, photos, a video, Favorites and Moments for interactive previewing.

For tests, `WX_DEV_BINARY` selects an already built `wx-dev`. `CLIENT_UI_PORT`
selects the local Vite port. `CLIENT_UI_ORIGIN` can declare an HTTPS reverse-proxy
origin. It changes the preview's allowed host/origin and browser connection;
it does not connect to another hub. Keep any proxy inside a trusted network.
The launcher refuses a hub whose identity does not say `simulator`.

To connect the preview to an existing native daemon, select it deliberately with
the separate launcher:

```bash
pnpm --filter @agent-wechat/client-ui connect \
  --server http://127.0.0.1:6174 \
  --account ACCOUNT_ID \
  --token-file /absolute/private/browser-token \
  --state-dir /absolute/private/browser-preview
```

Use an owner-only file containing the existing daemon connection key. The key stays
in the launcher; the browser uses the private preview key. The launcher checks the
native daemon identity before listening. `--account` optionally checks that a
starting account exists; it does not restrict profile management. Account creation,
sign-in, sign-out and confirmed removal use the normal account API. The daemon's
existing token checks still apply; no frontend role or special management mode is
introduced. Token and daemon-management routes remain blocked by the proxy.

The launcher accepts `CLIENT_UI_PORT` and HTTPS `CLIENT_UI_ORIGIN`. Keep the printed
fragment link private. Closing the launcher leaves the external daemon running.
`node packages/client-ui/scripts/smoke/connect.mjs` checks the proxy with a local HTTP fixture.

For several hubs, use `--connections-file /absolute/private/connections.json`
instead of `--server` and `--token-file`. Keep this JSON file owner-only:

```json
[
  { "id": "local", "name": "Local hub", "server": "http://127.0.0.1:6174", "tokenFile": "/private/local-key" },
  { "id": "test", "name": "Test hub", "server": "http://127.0.0.1:6176", "tokenFile": "/private/test-key" }
]
```

An optional `endpoint` gives the hub's public origin for display and browser
storage; requests still use its configured internal `server`. The connection
screen offers each named hub, and remembers the last successful choice. A hub
being offline does not prevent opening another. Each hub has a separate proxy
route and daemon key; the private preview key grants access to all configured
hubs. Browser requests stay on the preview origin. No CORS changes are needed on
the hubs. Keep this local connection file and all keys outside the repository.

**Manage accounts** opens the chooser, where each profile has a settings button.
Signed-out profiles can sign in or be removed. Removal requires typing the profile's
current name and sends its canonical ID as confirmation. The backend rejects active
work and signed-in profiles, unregisters the profile, and retains all local files and
recovery records. Removed IDs and profile paths stay reserved; this is not a delete
of the stored WeChat data or a one-click restore feature.

The simulator launcher advances its clock once per second, so QR expiry
and renewal occur naturally. The standalone simulator retains its controlled
virtual clock for repeatable regression tests.

## Authentication and limits

The printed URL carries a random preview bootstrap secret in its fragment. The
browser removes it immediately and exchanges it for an HttpOnly, SameSite cookie
for development endpoints. This cookie lasts 30 days and is renewed when the
connection is restored; manually entering the preview access key establishes the
same cookie. Host/origin checks and that secret/cookie protect
bootstrap and simulator controls. The separate simulator control token remains
in the launcher. The fragment secret and access keys must not be checked in.

Vite serves development assets and proxies the existing API. There is no second
business backend. A production static host, bundled desktop hub, agent settings
and Tauri packaging remain follow-ups. The connection form uses the existing
bearer SDK and requires HTTPS or loopback HTTP; cross-origin remote hubs also
need an approved browser CORS arrangement. Prefer the same-origin proxy above
when connecting this preview to an explicitly selected native daemon.

## Attachments and stickers

Focusing or clicking the message composer clears the selected thread’s unread count
(or its unread mark) against its displayed read-state version. Concurrent focus and reply actions share
one request. A conflict is retried once if the chat's unread count, unread mark and newest
message are still the same; it never clears a newer arrival automatically.

Replies show the sender and embedded excerpt from `message.quote` above the comment.
Rendering text or link quotes makes no quote-resolution request and never substitutes
a stored original's content. Image quotes show a small standard preview using the
parent reply's media identity. Recalled or unavailable quotes keep a short status
label. Forwarded history renders normalized text. Unknown message types
show an unsupported-content label instead of entering the media flow.

Images and stickers show their content without a file header or status text.
Timestamps beside the bubble and message actions above its right edge appear on
hover or keyboard focus. Sent messages have no sender label; received messages
keep the sender name. Timestamps sit to the left of sent bubbles and to the right
of received bubbles. Touch devices
keep the actions accessible. The menu offers copying text or opening a photo;
own messages also offer **Recall** with a distinct message-removal icon. It opens a
confirmation dialog showing the selected message; Cancel and Escape send no request.
Recall keeps its admission key and operation
receipt across reloads. Unknown outcomes offer a status check instead of starting
another attempt. The hub decides whether the exact message can be recalled.
Recalled bubbles use the API's derived original sender and direction for placement.
Missing sender or direction produces a neutral notice with no avatar. The text comes
from `recall.replacementText`, falling back to **Message recalled**; the UI does not
infer a recall initiator from the original author, a control sender, or notice text.
The sidebar uses the same notice. The merged native recall implementation owns
author recovery, notice storage and search cleanup; the browser adds no author ledger.
The **Reply** action selects a supported message for the text composer. Its preview
can jump to the original or be dismissed without losing the draft. Text and quote
selections are scoped to each account and chat. Sending passes only the stored
message ID and exact server ID to the native quoted-text API. Pending and uncertain
sends retain that reference; checking status does not submit another send. A known
recalled or changed source blocks sending until the quote is removed or replaced.
Attachments require cancelling the selected text reply. The simulator exercises the
same daemon admission, projection, event stream and embedded quote contracts; official endpoint
acceptance and recipient rendering remain separate final checks.

The daemon automatically downloads image/video thumbnails and received voice
notes. Other advertised image, video, file and sticker variants follow the
account's automatic-download limit (50 MB by default). Unknown-size and larger
versions remain manual. **Settings → Automatic downloads** updates the hub's
account registry through the same API used by `wx accounts settings`; it does not
change the official profile or the browser's separate temporary-storage budget.
Incoming images show a thumbnail while a permitted standard version downloads,
then use standard quality once verified. Clicking a photo or video opens a
shared viewer with previous/next controls, a thumbnail strip, and **Show message**.
Images zoom and pan between the fixed navigation arrows and above the thumbnail tray. Animated zoom, drag panning, wheel and pinch gestures use
`react-zoom-pan-pinch`; **Reset zoom** returns to the centered fit view. A single image
click toggles zoom; dragging pans without toggling. Enter or Space on the image canvas
also toggles zoom, and `+`, `-`, and `0` zoom in, out, and reset. Reduced-motion preferences
disable zoom animation and pan inertia. Videos have native playback controls. Video thumbnails
load separately from playback, so browsing the strip does not fetch full videos.
Earlier photos and videos load through the conversation's history cursor as needed. The
viewer keeps **Download** available beside **Get original** and its transfer progress.
**Get original** uses a cloud-download icon, then a spinner and **Getting original…**.
Its progress has a **Cancel** text action; the close icon closes the viewer.
Once the original is cached, **Download** saves that original to this device. Quality
and size appear only when the download control is hovered or focused, as
“Compressed” or “Original.” When no original source is provided, only standard can
be downloaded; the download tooltip explains this. Transfer progress
and cancellation appear while it runs. The conversation keeps displaying standard
quality even after an original is downloaded. The carousel first shows standard,
then replaces it with a verified cached original after its bytes load and decode.
A failed upgrade leaves the standard visible. Opening the carousel does not
request an original from WeChat. An unavailable image shows an icon.

On touch screens, swipe left or right at fit size to move between items. Zoomed
images keep their pan and pinch gestures; video controls retain their native touch
behavior.

Shared links use an attachment card with a thumbnail when the message advertises
one. Thumbnail downloads use the same verified media flow and device storage as
chat images; cards without a thumbnail show a link icon.

A link to an Official Account article (`mp.weixin.qq.com`) has a **Read** action under
its card. It opens the article in a dialog: the hub fetches the page and returns Markdown
(`messageArticle`), and the client draws that Markdown with its own small reader
(`src/article-markdown.ts`). The client never loads the page and never inserts HTML from
it. Links open outside the app. Pictures are loaded by address without a referrer, and one
that fails leaves a link to it. Closing the dialog stops a read in flight. The simulator
serves one synthetic article (`receive_media` kinds `article_link`, `article_link_removed`
and `article_link_refused`; `web_link` is a link to another site).

Chat messages, the main viewer and its strip share one preview cache. Requests for the same account, asset, quality and source hash are deduplicated.
Idle previews are retained within a 64 MiB / 128-entry budget; visible previews stay
pinned until their consumers close. Reopening a chat or viewer reuses retained blob
URLs immediately. Recalls invalidate the message's preview entries, and sign-out or
disconnect clears the relevant account or connection. Verified preview bytes also survive reloads in IndexedDB, within a 256 MiB
least-recently-used budget shared with avatars. The client reads fresh asset metadata
from the hub before reusing bytes for the same account, message, quality and content
hash. Blob URLs and temporary content URLs are not persisted.

Files show their filename and an always-visible download control. **Get original**
makes the original available for download, then **Download** saves it to the device. Generic
files, including PDFs, do not render an image placeholder or an inline PDF viewer.

Clicking a quote finds its server ID in the same account and conversation, loading
older history pages only when needed, then scrolls to its source. This navigation
does not change the displayed embedded excerpt. Missing or recalled originals retain their state. Searches can
jump back into the conversation without losing its loaded history.

The wx daemon downloads new voice notes on receipt, independently of the browser.
Visible voice notes load those bytes into browser playback controls; older notes
still have a lazy download fallback. Files and
videos use the same compact download action and transfer jobs. Unsupported,
pending and expired assets retain their actual state; raw XML is never an
attachment. The conversation and viewer share transfer state, so opening a viewer
does not start another transfer.

One shared avatar component tracks visibility in lists, group mosaics, details
and messages. Missing visible avatars are fetched immediately; cached visible
avatars refresh after one hour since their last successful hub read. Reloading
restores the previous timestamp rather than restarting that hour.
Offscreen avatars do not refresh. Multiple views share each request, and queued
refreshes are skipped if the last visible view disappears. Group rows show at most
four member avatars and request only those faces. Refreshes pause while chat-open
read state is being admitted. Avatar reads and media discovery
start at the viewport so offscreen history does not flood the hub.

Eligible incoming stickers load automatically when their message is displayed.
The browser renders the checked original image, including GIF animation. The
simulator provides an account-scoped two-frame GIF through its local adapter;
it never fetches the synthetic sticker URL. Native sticker downloads keep their
restricted source, integrity, size and frame checks. Sticker sending, packs,
favorites and an outgoing sticker picker are not implemented.

**Attach file** opens a review with the recipient and attachment type. The browser preview
accepts sources up to 25 MiB; the native backend has separate per-kind limits. Choose file, image, video or voice; voice preparation
and splitting happen in the existing Rust job pipeline. The client retains only
source IDs, filenames and job receipts across reload, never file bytes. While a
message is being sent, its bubble shows the picked photo or video with a ring and a
cancel button beside it; after a reload a placeholder stands in for the picture. A
failed, partial or uncertain send says so under the bubble. **Check status** only
reads the same receipt; uncertain sends are never retried automatically.

The simulator now supplies checked PNG, text, MP4 and SILK fixtures, and accepts
outgoing media through its decoded local transport. Production preparation,
readback, idempotency, cancellation, logout fences and official-format history
writes still run in the real hub. These checks do not establish live WeChat
acceptance or recipient playback.

## Opening a conversation

Recent chat history stays cached across switches and reloads: up to 20 chats and
5,000 messages in the working set, evicting the least recently used chats. Cached
sidebars appear while the client checks fresh thread data. On return, it catches
up missed events before displaying cached message bodies and validates the first
history page against the current source generation. Source changes, expired event
cursors and a reset event journal discard old fetched history while retaining
verified media and avatars. Fresh authorized media metadata must still match
before those saved bytes can be displayed. Recalls remove cached
media and redact cached quote excerpts. Excessive catch-up falls back to fresh pages.

Within a continuous event stream, read cached chats reopen without another history
request. Returning to a foreground tab also refreshes the selected chat and thread
badges. Scroll positions restore when their message is still in the retained pages;
restoring a position does not fetch additional history. Draft text and quote
references survive reloads; quote references are revalidated before use.

The client marks unread history as read after it successfully loads the selected
chat. It fetches a fresh read version before loading; a conflict reloads both
version and history once before trying again. It never retries against unseen
messages by swapping in a newer version alone. Repeated conflicts report an error.
Failed loads and responses from a previously selected chat do not clear badges.
Text replies, quoted replies, and attachment sends also acknowledge the loaded chat's
current read version. That acknowledgment runs separately from sending; read failures
never resubmit a reply. A conflict refreshes the badge and keeps newer arrivals unread.
Cross-device read synchronization is handled by the hub.

Message events refresh the changed message and thread only. Read-state events
refresh that thread's badge, including remote reads, and group updates refresh
the affected group. Avatar metadata events do not reload contact inventories.
Contact/capability loading and group details do not block the initial history.
The first page contains 40 messages; older pages contain 100. The current hub
pagination builds a complete conversation snapshot before slicing a page, so
cold opens still include that server-side cost.

The conversation uses the headless shadcn Message Scroller. Opening a chat starts
at the bottom and follows images and other content as they load. Scrolling away
releases that follow; **Latest messages** resumes it. Loading older messages keeps
the visible message in place. Search uses a separate view.

Group avatars first use cached hub bytes. Opening a group lazily requests missing
avatars for visible message senders and the header collage; opening its member
list does the same for visible rows. These requests use the existing per-person
avatar refresh operation, with deduplication and at most four refreshes at once.
The client does not download the entire roster on group open. Missing or unavailable
photos keep initials.

## New chats and groups

The conversation list uses `lastMessage` and `avatarMembers` from the threads API.
Chats are sorted newest message first. Incoming and accepted outgoing updates
reorder the list through the event stream; equal or missing times retain their
existing relative order.
Direct chats show one avatar. Groups show a collage of up to four saved members.
With no saved members, visible groups load the room's avatar when available and
otherwise show a group icon. The second line previews the latest
saved message, prefixes outgoing text with “You” and names incoming group senders.
Media gets a short label. Empty and unavailable local history have distinct states.
These summaries are read from the current profile snapshot after pagination; they
do not add stored tables, start network refreshes or fetch attachments.

**New conversation** opens a contact picker for a direct message. **New group**
lets you optionally enter a name and select 2–40 other contacts. Your own contact
and File Transfer are excluded. The UI uses the hub's `groupMutations`
capabilities and existing admin-scoped group API.

**Conversation details** shows saved group information and all saved member pages.
Use it to rename a group, edit your own display name, add/remove members,
mute/unmute notifications, clear an announcement or leave. Leaving asks for
confirmation, preserves cached history and disables new sends after membership
is confirmed ended. WeChat checks permissions and returns
member results separately. General announcement editing, ownership transfer and
invitations beyond the merged ordinary-group API are not offered.

Each change keeps a stable key and operation receipt, scoped to the server,
account and group. Reload and **Check status** only read that receipt/key. Unknown
or `needs_review` outcomes are retained and never resubmitted automatically.
Partial member results and unconfirmed members remain visible. Cancellation is
available only before the backend's first submission step.

**Refresh group** requests current group details and members, then reloads the
saved view. `group.updated` events also refresh it. Other-device updates are
partial, so automatic delivery of every phone edit is not promised. Unknown
membership stays unknown and edits require confirmed current membership.

The development preview implements these requests in the local simulator through
the same Core admission, one-attempt operation journal, codec validation and
profile projection as the native backend. Only local fixture replies are
substituted. No official endpoint has been used to validate this UI. Synthetic
notices make new mock groups visible as conversations; system notices do not
start OpenClaw agent turns.

## Accounts and conversation details

Settings can rename the selected account and sign it out, with confirmation and
same-operation status recovery after a lost response or reload. Sign-out keeps
history on the hub. A signed-out or `auth_required` event returns the browser to
account selection and stops the account's stream, uploads and media requests.
Returning to the browser also checks account authentication. Fetched browser
caches are cleared; drafts and pending operation receipts remain available after
sign-in, without automatically resending. Sign-in starts when you select the
account, tries saved credentials first, and falls back to QR when the hub cannot
use saved sign-in. WeChat may require confirmation on your phone. An existing
pending sign-in resumes the same operation.

| Sign-in situation | Browser behavior |
| --- | --- |
| New account or no usable device trust | Show the QR code supplied by the hub |
| Working session | Resume and open chats |
| Signed out with accepted saved device trust | Sign in without a QR code |
| WeChat requires phone approval | Wait for confirmation, then open chats |

Phone approval can follow either QR or saved-device sign-in. The hub checks saved
credentials with WeChat; retaining them does not guarantee that they remain valid.

Conversation details show the internal conversation ID with a hover label,
group settings, and members. Read acknowledgments and visible avatar refreshes run
automatically. Cached avatars replace initials; absent avatars keep initials.
Group details load all roster pages.

| Area             | Current browser behavior                                                                                      |
| ---------------- | ------------------------------------------------------------------------------------------------------------- |
| Hub and accounts | Simulator bootstrap, bearer connection, account creation/switching, rename and logout                         |
| Sign-in          | QR PNG, countdown, automatic renewal, phone approval and automatic chat entry                                 |
| Conversations    | Contacts, thread filters, paginated history/search, full group roster, read-state, avatars and group controls |
| Messaging        | Text and attachment composer, progress, receipt status, uncertainty, self-sends and SSE replay                |
| Media            | Image/video/voice previews, downloads, incoming animated stickers and outgoing file/image/video/voice jobs    |
| Settings         | Appearance and account controls; agent configuration and desktop settings remain follow-ups                   |
| Distribution     | Browser development preview; production hosting and Tauri packaging remain follow-ups                         |

## Translations

UI text lives in `locales/en.json`, keyed by the file the text first appeared in
(keys first used in `main.tsx` start with `main.`). A key keeps its name when its code
moves to another file, so translations stay valid. Other languages are `locales/<tag>.json` with the same keys; a key a
translation lacks shows the English text.

- Show text with `t("area.key", { name })` from `src/i18n.ts`, with `{{name}}` in
  the catalog. For counts, add `key_one` and `key_other` and pass `count`.
- For a sentence containing an element, use `richText("area.key", { name: <strong>…</strong> })`
  rather than joining fragments, so a translator can reorder the sentence.
- Add new English text to `en.json` only; translations follow separately.
- The desktop app's tray and notification text is under `desktopShell` and is read
  by `packages/desktop/src-tauri/src/i18n.rs`. Notifications of cards also use the
  chat list's `messageSummary` and `threadPreview` text.
- To add a language, add `locales/<tag>.json` and list the tag in `languages` in
  `src/i18n.ts` and `CATALOGS` in `src-tauri/src/i18n.rs`.

`pnpm i18n check` (run in CI) fails on keys used in code but missing from English,
unused English keys, and translations that would render wrongly. Missing translations
never fail it.

## Visual review scenes

`scenes/` holds scripted scenes of the UI for visual review: a signed-out account's
QR code, the account and chat lists, a direct and a group chat, the photo viewer,
conversation details, contacts, the new chat dialog, settings and the hub picker.
Each scene runs against its own simulator hub with a fixed account, a simulator
clock that never advances on its own, a fixed browser clock, locale and time zone,
frozen animations and no network beyond loopback. The standard world (the usual
chats, `standardWorld`) is built once per Playwright worker and saved; each scene that
uses it, the first included, gets a copy on a restarted hub once its account has
reconnected, so it sees the same state whichever scene ran first. The UI is built once
per run in development mode and served to every worker. Screenshots are named
`<scene>@<viewport>`; `desktop` is 1280x800, `narrow` is 390x844 and
`compact` is a 320x700 touch viewport. Each scene is captured in English at every
viewport it lists. At desktop size (or its first viewport if it has no desktop one) it
then switches to every translation in place and is captured again as
`<scene>@<viewport>@<language>`, for example `chat-list@desktop@zh-CN`; layout at the
smaller sizes is reviewed in English.

```sh
pnpm --filter @agent-wechat/client-ui scenes                  # run every scene
pnpm --filter @agent-wechat/client-ui scenes --grep chat-list
pnpm --filter @agent-wechat/client-ui scenes --workers=4      # default: 1.5 per CPU, at most 12
```

The run prints its duration and leaves the PNGs in `packages/client-ui/.scenes/screenshots/`
(gitignored). Nothing is uploaded outside CI. The first run builds the simulator
(`wx-dev`, or set `WX_DEV_BINARY`) and the SDK, and needs Playwright's Chromium for the
pinned `@playwright/test`: `npx playwright install chromium`. A copy already in
`~/.cache/ms-playwright` is used when its revision matches. Install `fonts-noto-cjk` and
`fonts-noto-color-emoji` to render text as CI does.

In CI, `.github/workflows/ui-screenshots.yml` captures the scenes in four jobs at once
(`--shard`), compares a pull request's screenshots with those of the `main` commit it
is built on, and posts what changed in one PR comment: each changed screenshot's changed area, zoomed, as before, after and the
changed pixels, plus a link to GitHub's image diff. The "Visual approval" status passes
when nothing changed or once the owner adds the `visual-approved` label; a push that
changes the screenshots removes the label. Each push to `main` stores its screenshots
under `refs/ui-baselines/<commit>`, with a README that shows them by scene. To compare
two local runs, copy `.scenes/screenshots` aside before the second and run
`node scripts/compare-screenshots.mjs <before> .scenes/screenshots .scenes/review`. To add a
scene, add it to `scenes/scenes.mjs`; `scenes/check.mjs` checks its name, route,
viewports and one-sentence description in the unit tests and before each run. Wait for
what the screen needs by role and text, never by sleeping, and mask what is random (the
QR code, the hub address). The tests fail when a route has no scene.

The page settles before a scene's actions and again before the screenshot: warmed
avatars, photos, stickers and videos shown, no hub request in flight, two frames painted. A photo
or sticker placeholder in view means "not yet", so a scene shows only photos and stickers
that load. A click or
hover scrolls its target into view only when it isn't visible yet, so acting on a page
that is still loading leaves it in a different place from run to run. Something the UI
waits for without a request in flight, such as a debounced lookup, marks itself
`aria-busy` until it is done; the screenshot waits for that too, and a scene that acts
after typing a search waits for it before clicking. Seed what a screen
shows before it opens (`warmAvatars`, `warmPhotos`, `autoDownloaded`) instead of racing
the hub to it.

Animated GIFs show their first frame. A GIF that loads after the page settled would
show whichever frame was playing, so the scene fails instead, naming the image.
Videos are paused before capture with settled native controls, and file-backed videos
are rewound to their initial frame (`srcObject` streams such as call self-views stay
paused on their current frame; autoplay video scenes verify real decoding and playback
first with `expectVideoStarted`). A visible video still playing, ended, seeking, or
unready after capture fails the scene by name.

Chromium redraws whole raster tiles (`--disable-partial-raster` in
`scenes/playwright.config.mjs`). When it redrew only the changed rectangle, rounded
corners and circles crossing that rectangle's edge were anti-aliased slightly
differently depending on which changes shared a redraw: the screenshot helper swapping
each GIF for its first frame, or a drag preview passing fractional pointer positions.

A scene that checks behavior (a retry, a sync, a second way to open the same card) and
ends on a screen another scene already captures takes no screenshot: give it
`coveredBy: "<scene>"`, naming the scene whose screenshot shows that screen at every
viewport it uses. "That screen" means the same layout and components; values the
scene's own checks assert, such as a switch state or a name, may differ. It still runs
its setup, actions and checks. Don't use it for a scene whose point is how a state
looks, such as a label that appears only for some contacts.

The UI screenshots comment lists possible duplicates: a new or changed screenshot
that looks like another scene's at the same viewport and language, at most 1% of
its pixels apart. A pair that was already that close on `main` isn't listed again,
and each baseline's README lists every close pair. It's a warning, not a failed
check.

## Videos of the UI

`journeys/` holds short scripted walkthroughs that are recorded as videos for review:
one `<name>.journey.mjs` per video. A journey runs against a fresh simulator hub
like a scene, but keeps animations, shows the pointer and a label for every action,
and can make the simulator act while recording, for example deliver a message. Only
the `reply-in-chat` example is kept as a starting point; a journey written for a pull
request is deleted once its video is posted.

1. Copy `journeys/reply-in-chat.journey.mjs` to `journeys/<name>.journey.mjs` and edit it.
2. Record it:

   ```sh
   pnpm --filter @agent-wechat/client-ui videos <name>    # no name records every journey
   ```

   ```text
   reply-in-chat (14.8s): Mei's new message arrives in an open chat and the account replies to it.
     video   …/packages/client-ui/.videos/out/reply-in-chat.mp4 (0.5 MB)
     preview …/packages/client-ui/.videos/out/reply-in-chat.gif (3.1 MB, 960px at 10 fps)
     frames  …/packages/client-ui/.videos/out/reply-in-chat-frames.png
   ```

3. Look at the `-frames.png` contact sheet, twelve evenly spaced frames stamped with
   their time, to check the video shows what it should without playing it.
4. Commit the journey. On a pull request, the journeys job in
   `.github/workflows/ui-screenshots.yml` records every journey the PR adds or
   changes, with the simulator the scenes use, and the UI videos job posts them in
   one comment: the GIF plays inline and links to the MP4.
5. Once the comment shows the video, delete the journey file in a new commit. Journeys
   made for one pull request are not kept; the comment keeps the video, and later
   recordings in the same pull request are added to it.

A journey exports these fields:

| Field | Purpose |
| --- | --- |
| `description` | One sentence, shown in the PR comment |
| `viewport` | `desktop` (default), `narrow` or `compact`, as for scenes |
| `setup(sim)` | Seeds the simulator with the seeder from `scenes/seed.mjs`; `standardWorld` from `scenes/scenes.mjs` gives the usual chats |
| `route`, `target(world)` | The route the page opens and its parameters |
| `prepare({ page, world })` | Optional: sets up the page before it opens, for example request routes |
| `ready({ page, expect })` | Waits for the first frame worth showing; recording starts after it |
| `run({ page, expect, sim, world, video })` | The recorded walkthrough |

In `run`, `video.chapter(title, description)` shows a title card,
`video.caption(text)` a subtitle (`null` removes it), `video.type(locator, text)`
types one key at a time and `video.pause(ms)` holds a finished state for viewers.
Wait for the UI with `expect` first; a pause is never for synchronisation.

The first run builds the simulator and the SDK, like the scenes, and needs `ffmpeg`
and `ffprobe` on `PATH`. Set `WX_DEV_BINARY` to reuse a built `wx-dev`. Without a
system FFmpeg, `node scripts/ci/media-runtime.mjs DIR` downloads the desktop's pinned
static builds into `DIR` (add it to `PATH`); CI uses those. Their FFmpeg has no
`drawtext`, so contact sheets made with it have no time stamps.

> **Good to know**
>
> - Messages the account sends get the hub's real date, while the simulator stamps
>   its own messages with its fixed 2023 clock. A sent message therefore sorts after
>   everything the simulator delivers, below a date divider: have the simulator speak
>   first, then reply.
> - Recording runs in real time. Keep a journey under about 30 seconds: the preview
>   is shrunk to stay under 5 MB, because GitHub may not display larger images inline.
> - GitHub plays inline video only from files uploaded in its web editor, so the
>   comment shows the GIF; the MP4 link downloads the file.
> - A journey that fails in CI doesn't fail the screenshots: the comment names it,
>   and the run keeps its Playwright report as the `ui-videos-report` artifact.
> - Videos are published only for branches of this repository. A fork's pull
>   request keeps them in the workflow run's `ui-videos` artifact. Each PR's files
>   stay under `refs/ui-videos/pr-<number>`, a Git ref that is not a branch, so plain
>   clones don't fetch it. The weekly Prune hidden refs workflow
>   (`.github/workflows/prune-refs.yml`) deletes it 30 days after the PR closes, and
>   the comment's videos stop showing then. A PR reopened after that shows only the
>   videos recorded since.

## Verification

```sh
pnpm --filter @agent-wechat/client-ui test
pnpm --filter @agent-wechat/shared test
pnpm build
pnpm typecheck
pnpm native:simulator:smoke
pnpm client:smoke
```

The model tests cover late account/thread responses, paginated history and
inventories, canonical content events, send/commit races, stable uncertain sends,
first-frame connection status and cursor recovery. Browser validation uses the
real Rust hub and simulator. Synthetic results do not establish official-client
compatibility or live WeChat acceptance.

The extended client journey runs in a non-root, read-only container with external
networking disabled. It includes incoming media integrity/ranges/account isolation,
animated GIF frames, outgoing preparation and readback, rejection and lost replies,
receipt recovery, account aliases, versioned read-state, cached avatars and logout.
Pinned Rust format/Clippy, native tests and generated contracts are required for
changes to the decoded transport. Automated journeys use the Rust simulator and
do not contact a live endpoint.

Linux x64 validation including thread summaries: 527 Rust tests
passed across 20 executables in a non-root, read-only container with external
networking disabled. Rust doc tests, pinned format/Clippy and generated contracts
passed. The client passed 43 model tests, the SDK 41 and OpenClaw 239; workspace
build/typecheck passed. Both complete simulator journeys passed.

The group journey checks create/rename, own display name, mute/unmute, add/remove,
announcement clearing, refresh and three-step leave with retained history. It also
checks partial member acceptance, service rejection, a lost admission response,
a lost upstream acknowledgment, same-key status recovery and account isolation.
The explicit-connect launcher additionally passes local HTTP fixture checks for
bootstrap authorization, origin checks, account-only proxying, blocked owner
routes and leaving the external daemon running. A read-only Linux x64 native
browser check confirmed account admission, saved threads, message previews,
cached avatars and group details. Browser mutation flows on a live account and
desktop packaging remain unverified.
