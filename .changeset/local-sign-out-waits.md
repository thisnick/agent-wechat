---
"@agent-wechat/cli": patch
---

`wx auth logout --local` now waits up to 20 seconds for work that was already running before it reports the sign-out. Before, it could answer while the daemon was still saving to the account's local profile. If that work takes longer, you are signed out all the same, and the result says so with `"workStillRunning": true`. A Moments update that was being applied no longer goes on writing to the profile after a sign-out; it is applied after the next sign-in.
