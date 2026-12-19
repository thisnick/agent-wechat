---
"@agent-wechat/cli": patch
"@agent-wechat/rust-crates": patch
---

Populate top-level `MediaJob.serverMessageId` (and `media_job.updated` event `serverMessageId`) for accepted `sticker_send` jobs so it matches `result.serverMessageId` and regular media `send` jobs.
