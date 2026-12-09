---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
---

Keep more diagnostic and background events out of the account event log. `GET /v1/accounts/{account}/events` and `/events/stream` no longer carry `account.control_observed`, `media.auto-download`, `contacts.sync`, `contacts.openim_sync`, `contacts.openim_job`, `contacts.lookup`, `credentials.projected`, `media.writeback_examined`, `profile.recovery-pending`, `profile.wal-conversion` or `profile.wal-conversion-skipped`, and these kinds are removed from `EventKind` and `NATIVE_DIAGNOSTIC_EVENT_KINDS`. `operation.updated` is no longer appended for background `metadata` refresh operations; `GET /v1/accounts/{account}/account-operations/{id}` still returns them, and `metadata.changed` still announces saved changes. `account.push` (`connected` and `reconnecting`), `projection.blocked` and `group.refresh_blocked` stay in the event log. Operators can read the counts for the removed diagnostic work from the development hub's `/wx-dev/counts` (`sync` list).
