---
"@agent-wechat/cli": patch
---

If WeChat accepted a sticker but the daemon was interrupted before adding it to the chat, the daemon now adds it by itself at the next sign-in or start, without sending it again. It can do so for 7 days: newer sends with an unknown outcome no longer end that early, and sticker jobs that failed after WeChat accepted them are no longer kept for longer.
