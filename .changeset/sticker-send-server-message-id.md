---
"@agent-wechat/cli": patch
---

Populate top-level `MediaJob.serverMessageId` (and `job.updated` event `serverMessageId`) for accepted `sticker_send` jobs so it matches `result.serverMessageId` and regular media `send` jobs (thanks @AllocatorXy).
