---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Automatically continue interrupted large-file uploads across graceful daemon stops and crashes using their saved upload reservation, instead of leaving recipients with an unfinished upload notice. Continuation stops after 3 hours, after 3 attempts across restarts, when the prepared source is missing or changed, on cancellation or sign-out, or when WeChat rejects the saved reservation; jobs in `reserving` or `submitting` and all other uncertain sends remain in `needs_review` and are never resent automatically.
