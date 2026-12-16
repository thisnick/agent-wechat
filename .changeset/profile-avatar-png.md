---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": minor
"@agent-wechat/shared": patch
---

Preserve PNG avatars within the 10 MiB upload limit (stripping source metadata and falling back to JPEG if PNG output exceeds 10 MiB) and raise the prepared avatar edge limit to 2560 pixels across `wechat-media` and the desktop crop dialog without enlarging smaller crops. Lower CGI 157 avatar upload chunks to 192 KiB with mid-stream transport fallback to 60 KiB / 8 KiB (excluding server rejections), automatically retry once as a 1440 px JPEG if WeChat rejects a PNG or >1440 px upload with `ret = -2`, project validated server-returned PNG or JPEG avatars (within 2 MiB, with bounded JPEG fallback) into `head_image.db`, preserve explicit binary `Content-Type` headers in `@agent-wechat/shared`, and keep Moments covers on the existing JPEG path. Thanks @muzi-xiaoren!
