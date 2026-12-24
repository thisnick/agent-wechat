---
"@agent-wechat/cli": minor
"@agent-wechat/desktop": minor
"@agent-wechat/rust-crates": minor
"@agent-wechat/shared": minor
"@agent-wechat/client-ui": minor
---

Mark a chat unread with `wx chats unread`, `PUT /threads/{thread}/unread-mark` or `markUnread()` in the TypeScript SDK. The mark is saved in the WeChat profile and sent to your other devices, and a mark made on another device arrives here. Chats now report `markedUnread` and `badgeCount`, and marking a chat read also removes the mark. Opening a chat on your phone now also marks it read here when the phone's notice doesn't name its last message; before, such a notice was skipped. `wechat-protocol` adds `NativeClient::notify_session_mark` and `parse_remote_thread_unread`; `wechat-profile` adds `apply_thread_unread_mark`. Thanks to @teest114514.
