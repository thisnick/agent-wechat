---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

An idle signed-in account reads its local database less often (#979). Each pass of the account's worker no longer looks up the account in the registry once more before every sidecar read, the daemon keeps a copy of its registered accounts in memory and checks or looks up an account there instead of querying the registry, a sidecar connection already in use is not asked for its schema version again on every read, and one check of the saved login against the profile reads the login, the profile's location and the key file once each: an idle pass now runs 43 database statements instead of 217. Accounts added to or removed from `registry.sqlite` by hand while the daemon runs are not seen until it restarts; editing that file while the daemon runs is not supported.
