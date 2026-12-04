---
"@agent-wechat/cli": patch
---

Say why a sync batch is still held (#915). `wx store recover-projection`, and the `projection` part of a `wx sync` result, now include `heldBatches`: the batches that run tried and left held, up to 20, each with its `batchId`, `stream` (`message` or `contact`), `blockedCommandCount`, `truncated`, and up to 50 `commands` with the same fields a `projection.blocked` event carries (`commandId`, `reason`, and `errorCode` when the error is an identifier-shaped code). Before, the reason was reported only once, in a `projection.blocked` event, and was lost once the event log trimmed it.

`wx store recover-projection` retries batches blocked earlier, so it lists those too; `wx sync` lists only batches it blocked itself. When `pendingBatches` is larger than the list, some held batches were not tried or not listed; run `wx store recover-projection` again. A `projection.blocked` event for the contact stream now includes `errorCode` too.
