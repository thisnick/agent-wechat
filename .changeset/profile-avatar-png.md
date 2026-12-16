---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": minor
"@agent-wechat/shared": patch
---

Preserve PNG avatars within the 10 MiB upload limit (stripping source metadata and falling back to JPEG if PNG output exceeds 10 MiB) and raise the prepared avatar edge limit to 2560 pixels across `wechat-media` and the desktop crop dialog without enlarging smaller crops. Project the server-returned JPEG (or a bounded local JPEG fallback) into `head_image.db`, preserve explicit binary `Content-Type` headers in `@agent-wechat/shared`, and keep Moments covers on the existing JPEG path. Thanks @muzi-xiaoren!
