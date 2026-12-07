---
"@agent-wechat/cli": patch
---

Stickers in a combined chat history now show in the official WeChat client instead of as blank squares. Each sticker item, including shared stickers (app message subtype 8), now carries the official `<emojiitem>` (the sticker's MD5, type, size, and its URLs and key when known) instead of file-style CDN fields. A sticker without a valid MD5 can no longer be combined (`unsupported_combine_message_type`); the official item always has one.
