---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Interrupted large-file uploads now continue automatically after a daemon restart or crash using the same reservation, so recipients see one completed file instead of an unfinished notice. Automatic continuation stops after 3 hours, after 3 attempts, or if the prepared file is missing or changed (`needs_review`), while refused reservations stay `failed` without reserving again. Cancelling or signing out marks a queued upload `cancelled` and a running one `needs_review`, and manual retries are unaffected by the 3-hour window.
