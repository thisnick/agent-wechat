---
"@agent-wechat/desktop": patch
---

Use macOS notification callbacks in unbundled desktop builds. Message and incoming-call alerts no longer hold a thread or poll Notification Center while waiting for a click.
