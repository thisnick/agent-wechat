---
"@agent-wechat/cli": patch
---

Stickers in a combined chat history now show in the official WeChat client instead of as blank squares. Each sticker item now carries the official `<emojiitem>` (the sticker's MD5, type, size, and its URLs and key when known) instead of file-style CDN fields, and shared stickers (app message subtype 8) can be combined too.
