---
"@agent-wechat/cli": patch
---

A sticker that WeChat accepts while the account is being signed out now keeps its message ID. After the next sign-in, `wx media-jobs repair-writeback` adds it to the chat without sending it again.
