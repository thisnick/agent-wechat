---
"@agent-wechat/desktop": patch
"@agent-wechat/client-ui": patch
"@agent-wechat/cli": patch
"@agent-wechat/rust-crates": patch
---

Improve macOS desktop video streaming playback smoothness, audio/video sync, and cold-start latency across chat, Moments, and Favorites:

- Replace the desktop custom `wxmedia://` scheme handler with an authenticated loopback HTTP/1.1 streaming proxy (`http://127.0.0.1:<port>/<token>/...`), keeping macOS `WKWebView`/`AVFoundation` on its native streaming HTTP pipeline without 4 MiB slice buffering or custom-scheme atom-walk storms, and cancelling upstream transfers immediately on seek or close.
- Deduplicate concurrent cold video probes (singleflight) and cache ephemeral `ChannelsTicket` values in memory across sequential Channels resolutions, clearing them on logout or account stop.
- Pipeline AES-128-ECB CDN (`/download`, `/downloadbig`, `/downloadstorage`, `/downloadstoragev4`) and Mars `cmd = 10005` Moments range reads across up to 4 concurrent slices, and stream direct-HTTPS Moments video ranges via `send_streaming_async`.
