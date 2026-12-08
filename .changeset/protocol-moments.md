---
"@agent-wechat/rust-crates": minor
"@agent-wechat/cli": minor
---

Read Moments. `GET /v1/accounts/{account}/moments` lists the feed, or one person's album with `?author=`, newest first, and `?refresh=true` (`wx moments list --refresh`) reads an older page from WeChat again instead of from the profile; `GET .../moments/{id}` reads one post with its likes and comments, and `GET .../moments/{id}/media/{index}/content` returns a photo, video or thumbnail. The CLI has `wx moments list`, `wx moments get` and `wx moments media`. Pages and posts are read from WeChat into the profile's official `sns/sns.db`, and photos and videos into its Moments cache, in the official Linux client's formats, then served from there; a profile without `sns.db` gets one. An album that WeChat ends early, such as one its author limits, ends where WeChat says, and the page's `notice` carries WeChat's footer text. Liking, commenting and posting are not supported yet.

`wechat-protocol` adds a `moments` module with the post protobufs, the feed, album and single-post requests and replies, `NativeClient` methods for them, and the Moments CDN download. `wechat-profile` adds the `sns` functions that store and read Moments in `sns.db` and the media cache. `wechat-media` adds the `isaac64` keystream.
