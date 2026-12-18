---
"@agent-wechat/rust-crates": minor
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
"@agent-wechat/desktop": minor
---

Expose Moments feed update wakeups (`SnsTopItem_1`) across the event stream, HTTP API, SDK, CLI, and client UI.

- **SSE events:** `moment_feed.updated` fires once per newly observed unread friend post ID (`latestMomentId`, `author`, `authorName`, `createdAt`) when Moments sync (`CmdId 45`) updates `SnsTopItem_1`, deduplicated so server re-delivery of the same top post on later notice syncs does not re-emit. Because WeChat delivers ordinary friend posts on periodic heartbeat/sync and coalesces bursts to the latest post, consumers should fetch page 1 via `GET /moments` on wakeup. `moment_feed.read` fires when the feed indicator is marked read locally or from another device (`MomentsTimelineStatus`, AddMsg type 51 opcode 9).
- **HTTP API, SDK & CLI:** Added `GET /v1/accounts/{a}/moments/status` (local `sns.db` read returning `feed` indicator and `unreadNoticeCount` without querying WeChat) and `POST /v1/accounts/{a}/moments/read` (`read-state` scope, idempotent, no `Idempotency-Key`), with SDK methods `momentsStatus()` and `markMomentsRead()`, and CLI commands `wx moments status` and `wx moments read [--up-to]`.
- **Client UI:** Added the Moments left-rail dot (shown when unread friend posts exist with 0 unread notices; numeric notice badge retains precedence), `Feed` tab dot, and a non-disruptive in-feed wakeup pill ("New posts · Latest from … · Refresh") that refreshes page 1 and marks the feed read on click, clearing immediately on remote `moment_feed.read`.
- **Published Rust crates:** `wechat-protocol` adds `RemoteMomentFeedRead` and `parse_remote_moment_feed_read` (`MomentsTimelineStatus`, opcode 9). `wechat-profile` adds `MomentFeedIndicatorRecord`, `MomentFeedRead`, `ProfileReader::moment_feed_indicator`, `ProfileReader::unread_moment_notice_count`, and `apply_moment_feed_read`.
