---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
---

Add the `moment.published` consumer SSE event so clients listening on `/v1/accounts/{account}/events/stream` know when the account owner publishes a Moments post, while keeping `SnsTopItem_1`, `GET /v1/accounts/{account}/moments/status`, and `moment_feed.updated` strictly friend-only.

- **Local publish:** When `POST /v1/accounts/{account}/moments` is accepted, the daemon atomically transitions the `moment_post` operation to `done` and emits `moment.published` with `origin: "local"` and `operationId`.
- **Moments sync:** Self-authored posts observed in Moments sync (`CmdId 45`) emit `moment.published` with `origin: "remote"` (omitting `operationId`), skipping album cover updates (`contentStyle == 7`) and posts with a local deletion receipt. Both paths share the `event:moment-published:{momentId}` once-only receipt so a local publish followed by a sync echo or replay emits at most once.
- **SDK & docs:** Export `MomentPublishedEvent` and `MomentPublishedOrigin` in `@agent-wechat/shared` (`knownEvent` / `isEventKind` narrow on `"moment.published"`) and clarify friend-only vs self-published Moments event semantics in the English docs.
