---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
"@agent-wechat/rust-crates": minor
---

Announce Moments notices on the account event stream (#1139). When the Moments sync saves a like, comment, reply or mention in the profile, the stream carries a `moment_notice.committed` event whose `data` is the notice exactly as `GET /v1/accounts/{account}/moment-notices` returns it, with the same `id`. When a deleted comment takes a notice off the list, a `moment_notice.removed` event carries its `id`, `momentId` and `commentId`. Both are appended after the `sns.db` write commits, once per notice (keyed by the notice's content, not its row ID), so they resume with the usual cursor and `Last-Event-ID`, and applying a staged Moments reply again after a restart adds a missing event without repeating one. The SDK adds the `MomentNoticeRemoved` type. `wechat-profile` adds `ProfileReader::moment_sync_notices` and `MomentSyncNotices`, which read back the notices a Moments sync write stored or deleted; `apply_moments_sync` is unchanged.
