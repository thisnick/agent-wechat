---
"@agent-wechat/cli": patch
"@agent-wechat/rust-crates": patch
---

Moments: Channels posts and live streams are stored and read as the official Linux client does.

- A live stream (type 34) the server sends as `<finderLive>` is now stored under that name, with its live status, verification icon and cover sizes, so its card is no longer lost. Posts stored before this release keep no card until the server sends them again. One sent as `<finderLiveInvite>` keeps only the children the official client writes for an invite. A `<finderLive>` cover given in `<media>` replaces the direct one, as in the official client. The live stream card reads either name.
- A post is a Channels post (`kind: channels`) only when its type says so (28, or 36 for a long video): a `<finderFeed>` element no longer makes a photo, text, link or other post a Channels post. For types 28 and 34 the source is `<finderFeed>`'s author when the post has one, else the live stream's.
- A shared link the server sends as `<url>` instead of `<contentUrl>` is now stored, as `<contentUrl>`.
- `<finderLiveInvite>`, `<musicInfo>` and `<chatbothistory>` with no children are stored as `<tag/>`, as the official client writes them.

Going back to an earlier version loses the card of live streams stored as `<finderLive>`, which earlier versions do not read.

In `wechat-profile`, `MomentPost::finder_feed` is now set for posts of types 28 and 36 only, also when the post has no `<finderFeed>`, and never for other types.
