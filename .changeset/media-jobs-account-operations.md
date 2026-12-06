---
"@agent-wechat/cli": minor
---

Rename `wx jobs` to `wx media-jobs` and `wx operations` to `wx account-operations`, so each name says which IDs it takes. The daemon now serves the same routes at `/v1/accounts/{account}/media-jobs/{id}` (with `cancel`, `retry` and `retry-completed-upload`) and `/v1/accounts/{account}/account-operations/{id}` (with `qr`). The old command names and the old `/jobs` and `/operations` paths keep working, with no planned removal; the CLI and the TypeScript SDK still call the old paths so they keep working with older daemons. Giving a job ID (`job_…`) to `wx account-operations`, or another ID to `wx media-jobs`, now fails with a pointer to the right command. `wx account-operations retry` and `wx auth attempts retry` are removed, because an operation is never retried: run the original command again with the same idempotency key. `wx messages voice` help now lists `retry`, which it already accepted.
