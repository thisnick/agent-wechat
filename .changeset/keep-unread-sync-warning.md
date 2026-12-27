---
"@agent-wechat/client-ui": patch
"@agent-wechat/desktop": patch
---

Keep the "Marked unread here, but could not notify other devices." warning when an update for the same chat arrives while it is being marked unread, and keep Retry available when retrying fails. Both could disappear while other devices still showed the chat as read.
