---
"@agent-wechat/rust-crates": patch
---

`wechat-profile` does less key-derivation work. A new database's page key is derived once and given to SQLCipher with its salt, instead of being derived a second time inside SQLCipher. A key the process has already derived for the same password and salt is reused, so creating a missing database, confirming the account password and admitting a profile no longer repeat the 256,000-round derivation for every database. The files written and the keys recorded are unchanged.
