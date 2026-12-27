---
"@agent-wechat/client-ui": patch
"@agent-wechat/desktop": patch
---

Show a single neutral update notice instead of repeated error cards and dead-end retry buttons when a feature's collection route is missing on an older agent-wechat hub (plain HTTP 404). Official Accounts, personal Status on the Me screen, Message Reminders, and OmniSearch now explain which hub version is needed and recover cleanly when refreshed after an upgrade, while keeping existing error banners and Retry for network failures, 5xx errors, coded 404s, and missing individual items.
