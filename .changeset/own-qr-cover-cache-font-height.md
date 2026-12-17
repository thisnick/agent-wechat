---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": patch
---

Fix three personal-profile and settings polish issues:

- Render personal QR codes locally from WeChat's `Style = 994` URL for both `classic` (monochrome black-on-white) and `colorful` (high-contrast diagonal foreground gradient, adapting to the cached avatar's dominant colors with a WeChat green-to-cyan fallback), instead of requesting legacy server-styled `Style = 0` for Classic and drawing plain B&W for Colorful.
- Cache the account's Moments cover photo on both the daemon (`own-cover-cache` sealed runtime entry keyed by source URL, invalidated on cover upload/change/clear, with `If-None-Match` -> `304 Not Modified` on `GET /v1/accounts/{account}/profile/cover`) and the client UI (`OwnCoverCache` in memory and `BrowserCache` IndexedDB across views and reloads).
- Reserve the "Restore to default" button height on `.font-size-head` / `.font-size-meta` so the Chat Font Size settings card no longer changes height when switching between Default and non-default levels.
