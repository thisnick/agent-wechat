---
"@agent-wechat/client-ui": minor
"@agent-wechat/desktop": minor
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
"@agent-wechat/rust-crates": minor
---

Add Favorites media preview/download and rich note editing, Moments Channels video playback with HTTP Range streaming, progressive image loading, unified media downloads, and matching `wx moments` CLI commands.

- **Favorites media & rich notes (`client-ui`):** Show sidebar thumbnails, photo previews and lightbox, inline video/Sight playback, file downloads, sanitized `WeNoteHtmlFile` rendering, `#1202` rich note creation/editing (`note.blocks`), and clean handling of `image_size_limit` (>25 MB).
- **Moments Channels & HTTP Range streaming (`wechat-protocol`, `wechat-core`, `wechat-api`, `shared`, `desktop`, `client-ui`):** Stream Moments Channels videos (including videos larger than 512 MiB) and cached Moments videos with HTTP `Range` (`206 Partial Content`), add `POST /v1/accounts/{account}/media-tickets` short-lived stream tickets, add Tauri desktop `wxmedia` Range streaming and streaming save-dialog support for media/Moments paths, and render Moments Channels posts with the shared chat `ChannelsVideoCard` and `ChannelsLiveCard`.
- **Progressive loading & unified downloads (`client-ui`):** Show shared minimal shimmer/spinner loading indicators, thumbnail-to-full progressive image loading, retryable failed states, and a unified download action across Chat, Favorites, and Moments (including `MediaLightbox` and post overflow `"Download"` / `"Download all"`).
- **CLI (`wx`):** Add `wx moments notices read`, add `wx moments download <ID>... [--output] [--format zip|dir] [--thumb] [--dry-run]` reusing the shared download bundler and exit codes, and stream `wx moments media` directly to disk (including Channels videos and covers).
