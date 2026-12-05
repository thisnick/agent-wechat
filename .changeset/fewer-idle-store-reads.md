---
"@agent-wechat/cli": patch
---

An idle signed-in account reads its local database less often (#979). Each pass of the account's worker no longer looks up the account in the registry once more before every sidecar read, and a lookup of one account reads one row instead of listing all of them: an idle pass now runs 172 database statements instead of 217.
