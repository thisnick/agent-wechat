---
"@agent-wechat/cli": patch
---

Renew a lapsed session instead of signing out. When WeChat rejects the session with `-13`, the daemon now asks once for a new session with the saved credentials before it signs out locally. WeChat refuses the renewal after another device has taken the account over, and the daemon then signs out as before; it still never starts a login on its own. The `account.connection` sign-out event gains a `renewal` field with the outcome and WeChat's code, and a successful renewal is recorded as `account.connection` with `state: "renewed"`.
