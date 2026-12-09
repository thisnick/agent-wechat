---
"@agent-wechat/cli": patch
---

Reading Favorites (`GET /v1/accounts/{account}/favorites`, `/favorites/{id}`, `/favorite-tags`, and `wx favorites list|get|tags list`) no longer fails with `409 profile_unavailable` while the daemon is writing the profile, for example while it processes incoming messages (#1137). These reads now use the same read path as messages: a pinned snapshot of the profile the daemon owns, instead of a copy of the whole profile that failed when any file changed during the copy. When a profile read still finds the profile changing while it reads, which can happen with a profile the daemon doesn't own, it now returns `503 profile_busy`, which is safe to retry, instead of `profile_unavailable`.
