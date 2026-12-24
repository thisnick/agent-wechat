---
"@agent-wechat/cli": patch
---

Prevent background media send projection and writeback repair from overwriting concurrent retry or cancel transitions on a media job. Projection updates now write only projection fields in a single transaction, discard stale writes when the job's lifecycle or timestamp changed, clear stale projection marks on retry, and recheck settled state after acquiring the account lock.
