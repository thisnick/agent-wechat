---
"@agent-wechat/cli": minor
"@agent-wechat/desktop": minor
"@agent-wechat/rust-crates": minor
---

Save and expose WeChat message safety checks (`secmsg`) on messages (thanks @lazyalex616).

- Save WeChat's `<sysmsg type="secmsg">` safety check results on the target message in `packed_info_data` field 8 using the official Linux client's signed `int32`/string proto2 layout, mirror them into `message_resource.db` `MessageResourceInfo.packed_info` field 1 (matching the official client's file/media manager reads), and drop the saved check when a message is recalled.
- Hold checks that arrive before their message in a bounded in-memory queue (matching the official Linux and Android clients, with no extra sidecar retention or per-message store reads) and apply them when the message row is saved.
- Expose the saved check on `NativeMessage.security` (`MessageSecurityCheck`), announce visible updates with `message.updated` (`change: "security_checked"`), export `NATIVE_MESSAGE_CHANGE.SECURITY_CHECKED` from `@agent-wechat/shared`, and show active safety check badges and details in `wx messages list` and `wx messages get`.
- Export `MessageSecurity`, `Message::saved_security`, and `apply_message_security` from `wechat-profile`.
