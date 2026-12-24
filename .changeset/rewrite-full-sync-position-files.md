---
"@agent-wechat/agent-wechat": patch
"@agent-wechat/rust-crates": minor
---

Fix accounts that stopped saving their sync position to the profile, and stopped their background housekeeping, once a profile file reached 4 MiB after many thousands of saves. The daemon now rewrites the file with only its current values when the old ones no longer fit; an account already at the limit recovers on its own after the update. A failed save no longer stops the rest of the housekeeping or shows the connection as unavailable, and `wx store export` refuses while a rewrite is unfinished. `wechat-profile` adds `AccountPosition`, `read_account_position`, `stage_account_position`, `stage_account_position_rewrite`, `account_position_needs_rewrite`, `mmkv_rewrite_unfinished` and `StagedMmkv::is_rewrite`.
