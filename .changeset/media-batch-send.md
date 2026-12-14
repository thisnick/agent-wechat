---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
"@agent-wechat/rust-crates": minor
---

Send 2 to 99 images and videos in one go, one after another in order, and optionally have WeChat show them together as one set. `wx messages send` takes repeated `--image` and `--video` flags and `--as-set`; the HTTP API takes a `media_batch` send (`client.sendMediaBatch` in the TypeScript SDK), returns one `send_batch` job, keeps sending past a failed item and ends `partial`, and its retry sends again only the items that can be retried. `wechat-protocol` adds `MediaGroup`, `send_image_with_group` and `send_video_with_group`. Thanks to @muzi-xiaoren for the original image grouping work (#1258).
