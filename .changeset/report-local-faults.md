---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Report a problem on this computer as what it is instead of as a lost connection or a failed sign-in. When the hub runs out of open files or can't read or write its data, a failed sign-in now ends with `too_many_open_files` or `local_storage_failed` instead of `login_failed`, `account.connection` events have the new state `local_error` with that code, and `account.push` gives it as its reason. Starting a sign-in can answer 503 with the same codes.
