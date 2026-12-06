---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
---

Rename `wx jobs` to `wx media-jobs` and `wx operations` to `wx account-operations`, so each name says which IDs it takes. The daemon now serves the same routes at `/v1/accounts/{account}/media-jobs/{id}` (with `cancel`, `retry` and `retry-completed-upload`) and `/v1/accounts/{account}/account-operations/{id}` (with `qr`). The old command names and the old `/jobs` and `/operations` paths keep working, with no planned removal. The CLI and the TypeScript SDK, and so the desktop app, the client UI and OpenClaw, now call the new paths; with a daemon from before the rename they fall back to the old paths. Giving a job ID (`job_…`) to `wx account-operations`, or another ID to `wx media-jobs`, now fails with a pointer to the right command. `wx account-operations retry` and `wx auth attempts retry` are removed, because an operation is never retried: run the original command again with the same idempotency key. `wx messages voice` help now lists `retry`, which it already accepted.
