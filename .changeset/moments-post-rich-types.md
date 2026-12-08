---
"@agent-wechat/rust-crates": minor
"@agent-wechat/cli": minor
---

Moments: publish links, official-account articles, Channels videos and live streams, music, and other official `TimelineObject` content styles (`POST /v1/accounts/{account}/moments` and `wx moments post`).

`wechat-protocol` adds `moments_post` with `<TimelineObject>` XML builders and `SnsPostRequest` / `SnsPostResponse` (CGI 209 `/cgi-bin/micromsg-bin/mmsnspost`) codecs, wired into `NativeClient::moments_post`, `wechat-core` (`Core::post_moment`), `wechat-api`, and `wx moments post`.
