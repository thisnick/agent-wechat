---
"@agent-wechat/cli": patch
---

`wx` polling and follow loops (`--wait` on sends, media jobs, downloads and account operations, `wx login`, `wx daemon logs --follow`, `wx favorites download`, `wx calls monitor --json`, and call sessions) now keep one registered Ctrl-C listener for the whole loop instead of recreating it per wait step. A Ctrl-C arriving while a response or line is being handled is no longer missed, and a Ctrl-C handler registration failure is now reported as an error instead of looking like an interruption.
