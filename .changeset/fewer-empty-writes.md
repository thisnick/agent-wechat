---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Start-up recovery, hourly clean-up and media listings no longer take the local database's write lock when they have nothing to change (#988). Recovering interrupted sends, media jobs and calls, retrying held sync batches, removing a saved note and each step of sidecar retention now check for matching rows first, and listing media refreshes an attachment's idle clock only when it is a day old. The received-media worker no longer takes the account lock every second: it first checks, without the lock, that an automatic download is queued and that the account is connected and can start transfers, so an idle or disconnected account's worker takes no lock.
