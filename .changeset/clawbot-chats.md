---
"@agent-wechat/rust-crates": minor
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
"@agent-wechat/client-ui": minor
"@agent-wechat/desktop": minor
"@agent-wechat/agent-wechat": patch
---

Show WeChat ClawBot chats (`*@weclaw`) and send them text, images, videos, files and voice notes. Texts, images, videos and files can be forwarded to them one by one, and the chats can be read, marked unread, pinned and muted. Desktop notifications cover them too and show the text of the message. Other kinds of message are refused with `clawbot_send_unsupported`, and OpenClaw agents never answer a ClawBot. In every chat, sending a text over 64 KiB now says that it is too long.

`wechat-protocol` adds `byp_sync`, `byp_send` and `byp_contact`, the ClawBot methods of `NativeClient`, `Service::ClawBot` and the `MediaQuality::Voice` variant. Code that matches every variant of `MediaQuality` needs an arm for it.
