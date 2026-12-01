---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": patch
---

Fix Saved sticker sync (`scope=saved` / `scope=all`) failing on multi-page lists when the service paginates using an opaque continuation token without a numeric index, and report specific Saved/pack/profile failure codes and safe diagnostics on media jobs instead of collapsing them to `media_processing_failed` (#813).
