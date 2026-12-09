---
"@agent-wechat/cli": minor
---

Keep diagnostic events out of the account event log. `GET /v1/accounts/{account}/events` and `/events/stream` no longer carry `account.push` events with `state: "notified"` (one per push notice), `sync.received` (one per sync batch) or `sync.committed` (one per profile checkpoint). Each pushed message used to add up to three of these around its `message.committed`, which shortened the replay window of the newest 10,000 events. `account.push` with `state: "connected"` or `"reconnecting"` is unchanged. The development hub's work counts (`wx-dev hub`, `GET /wx-dev/counts`) report the same work in a new `sync` list: `pushNotice`, `syncBatch` and `profileCheckpoint`.
