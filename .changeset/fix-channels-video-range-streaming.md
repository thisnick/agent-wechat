---
"@agent-wechat/cli": patch
"@agent-wechat/client-ui": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": minor
---

Stream both Channels and regular (non-Channels) videos on demand over HTTP Range across Chat messages, Moments, and Favorites, with consistent `HEAD`/`GET` metadata and `206 Partial Content` responses for macOS `WKWebView` and range-capable players.

- `wechat-protocol` adds pure-Rust async byte-range readers: block-aligned AES-128-ECB + PKCS#7 range probing and streaming for chat (`/download`, `/downloadbig`), Favorites (`/downloadstorage`, `/downloadstoragev4`), and WeCom (`tp_media`) videos (`media::CdnRangeProbe`, `media::RangeUnsupported`, `media::CdnClient::{probe_media_range_async, stream_media_range_async, probe_favorite_range_async, stream_favorite_range_async}`, `media::{probe_tp_media_range_async, stream_tp_media_range_async}`), plus prefix-cached ISAAC-64 range probing and streaming for regular Moments videos (`moments::SnsVideoRangeProbe`, `moments::{probe_sns_video_range_cdn, stream_sns_video_range_cdn, probe_sns_video_range_https, stream_sns_video_range_https}`).
- Unify Channels and regular video range planning across `/v1/accounts/{a}/media/{id}/content`, `/v1/accounts/{a}/moments/{id}/media/{index}/content`, and `/v1/accounts/{a}/favorites/{id}/channels/content` so `HEAD` and `GET` always report the same authoritative length, `Content-Type`, and `ETag`, every satisfiable `Range` request (including open-ended `bytes=0-` and non-faststart EOF `moov` seeks) returns `206 Partial Content`, and non-zero reads inside encrypted 128 KiB prefixes are served from the bounded in-memory decrypted prefix cache.
- Keep verified cached files served directly from disk, never write unverified partial bytes to official profile paths or the sidecar store during streaming, clear ephemeral probe/prefix caches on logout/stop/disconnect, and fall back to a complete verified download when a carrier rejects out-of-order ranges.
- Update the client UI so Chat regular videos, Chat Channels cards, and Favorites videos stream immediately through `StreamingVideo` without waiting for a full transfer job, while explicit Download actions continue to save complete files cleanly.
