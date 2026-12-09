---
"@agent-wechat/rust-crates": minor
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
---

Moments share cards (shared links, articles, songs, video links, notes, Mini Programs and LiteApps) offer only their cover's thumbnail, as the official client shows them. Asking for a full photo that isn't already saved answers `moment_media_full_not_offered` (404) without contacting WeChat, instead of a failed download; WeChat's image server refuses those addresses. Each listed media item has a new `full` field that says whether its full photo or video is offered. Official Account photo posts still download their full photos. A thumbnail request for a photo with no thumbnail address now downloads its full photo, as the official client does; for a share card, WeChat's image server may refuse it. `wechat-profile` adds `MomentMediaFiles` and `ProfileReader::moment_media_files`.
