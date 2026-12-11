---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": patch
---

Fix Channels video HTTP Range streaming for Moments and Favorites so macOS WKWebView and range-capable players play Channels videos reliably.

- Probe and cache the verified 128 KiB decoded prefix and authoritative CDN object length before answering `HEAD` or `GET`, keeping `Content-Length`, `Content-Type`, and `ETag` consistent between `HEAD` and `GET` even when detail metadata advertises a larger pre-transcode `file_size`.
- Return `206 Partial Content` with an accurate `Content-Range` for every satisfiable `Range` request (including open-ended `bytes=0-`, `< 4 MiB` capped desktop slices, and upstream `200 OK` fallbacks) across both `/moments/{id}/media/{index}/content` and `/favorites/{id}/channels/content`.
- Rewrite non-zero `Range` reads inside the encrypted 128 KiB prefix (`0 < start < 131_072`) to start at byte `0` upstream in `wechat_protocol::media::stream_channels_video_range_async` and serve prefix reads from the cached decoded prefix in `wechat-core`, avoiding corrupted prefix bytes returned by the Channels CDN for non-zero prefix offsets.
