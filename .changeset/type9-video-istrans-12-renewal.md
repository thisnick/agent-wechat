---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": patch
---

Accept `istrans=12` and `istrans=13` transitions for eligible small, non-strict normal type-9 video downloads across both sequential CDN transfers and HTTP range streaming, and accept delayed type-9 selection on range 1 after an unmarked range 0 on forwarded items in sequential downloads (with HTTP range streaming returning `RangeUnsupported` so playback falls back to the full MD5-verified sequential download), while keeping all `substituteftype=9`, `videoformat=1`, `ver=0`, control, and full-plaintext `rawfilemd5` integrity checks intact. Allow explicit video download requests for standalone messages and forwarded chat-history items to renew prior locally or transiently failed download jobs under a fresh job key while preserving earlier failed job records, respecting cancelled, expired, unsupported, permanent local-verdict, and upstream service-rejected jobs, and keeping automatic background downloads non-renewing. Thanks @terry2265899!
