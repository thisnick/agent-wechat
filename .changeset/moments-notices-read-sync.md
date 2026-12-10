---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
"@agent-wechat/rust-crates": minor
---

Sync Moments notice read state across devices.

- **HTTP API & SDK:** Add `POST /v1/accounts/{account}/moment-notices/read` (`read-state` scope, no `Idempotency-Key`) and `NativeWeChatClient.markMomentNoticesRead()` to mark unread rows read in `sns/sns.db` (`SnsMessage_tmp3.is_unread = 0`), emit a `moment_notice.read` consumer event (`origin: "local" | "remote"`, `upTo`, `updated`), and send WeChat's `StatusNotify` (CGI 251) opcode 7 `MomentsUnreadMsgStatus` notification with the latest notice's `create_time`.
- **Incoming cross-device sync:** Handle incoming `AddMsg` type 51 (`StatusNotify` opcode 7, `MomentsUnreadMsgStatus`) during NewSync, clearing unread notices up to the reported cutoff (or all unread notices when empty or `0`) in `sns/sns.db` and emitting `moment_notice.read` once per receipt.
- **Rust crates:** Add `MomentNoticesReadNotification`, `NativeClient::notify_moment_notices_read`, `AsyncAccountRequest::notify_moment_notices_read`, `read_control::RemoteMomentNoticesRead`, and `read_control::parse_remote_moment_notices_read` to `wechat-protocol`, and `MomentNoticesRead` and `apply_moment_notices_read` to `wechat-profile`.
