---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": minor
---

Fix CDN multi-range downloads (including nested forwarded chat-history videos) failing after the first 64 KiB chunk when `substituteftype` or `rsppicformat` uses the zero sentinel (`0`) on subsequent ranges, classify exhausted empty/unparseable CDN replies and retryable transport errors as retryable `transport_unavailable`, and persist typed, privacy-safe `result.cdnDownloadFailure` diagnostics on failed media jobs. In `wechat-protocol`, add `media::CdnDownloadFailure`, `media::CdnDownloadFailureCause`, and `media::is_unreadable_cdn_reply`.
