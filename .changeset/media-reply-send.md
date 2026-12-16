---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
"@agent-wechat/rust-crates": minor
---

Send a photo, video, media batch or sticker as a reply to an earlier saved message. `wx messages send` accepts `--quote-message-id` and `--quote-server-id` with `--image` and `--video` (including multi-item batches and `--as-set`, where only the first item carries the reply reference), and `wx stickers send` accepts the same quote flags. The HTTP `POST /v1/accounts/{account}/sends` route and TypeScript SDK accept an optional `quote` on `image`, `video`, `media_batch` and `sticker` sends (requiring both `read` and `send` scope), and refuse `quote` on files, voice notes and other unsupported kinds with `unsupported_quote_send_kind`. `wechat-protocol` adds `MediaQuote`, `MediaSendOptions`, `send_image_with_options`, `send_video_with_options` and `send_sticker_chunk_with_quote_raw`.
