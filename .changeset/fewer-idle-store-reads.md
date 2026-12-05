---
"@agent-wechat/cli": patch
---

An idle signed-in account reads its local database less often (#979). Each pass of the account's worker no longer looks up the account in the registry once more before every sidecar read, a lookup of one account reads one row instead of listing all of them, and a sidecar connection already in use is not asked for its schema version again on every read: an idle pass now runs 127 database statements instead of 217.
