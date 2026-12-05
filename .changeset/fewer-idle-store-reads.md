---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

An idle signed-in account reads its local database less often (#979). Each pass of the account's worker no longer looks up the account in the registry once more before every sidecar read, a lookup of one account reads one row instead of listing all of them, a sidecar connection already in use is not asked for its schema version again on every read, and one check of the saved login against the profile reads the login, the profile's location and the key file once each: an idle pass now runs 94 database statements instead of 217.
