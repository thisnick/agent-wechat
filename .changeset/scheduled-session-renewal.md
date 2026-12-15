---
"@agent-wechat/cli": minor
"@agent-wechat/desktop": minor
---

Renew each connected account's WeChat session every 24 hours with its saved login, instead of only after WeChat rejects the session. A renewal waits while a call (a ringing one included), a send, a media job, another change or another request to WeChat is under way. If WeChat doesn't accept one, the account stays signed in and the daemon tries again after 10 minutes, doubling the wait up to 6 hours. Set `sessionRenewalSeconds` in `config.toml` to change the interval (at least 300), or to `0` to turn scheduled renewal off. Thanks to @HypoxanthineOvO for the first version (#1280).
