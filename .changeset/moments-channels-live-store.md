---
"@agent-wechat/cli": patch
"@agent-wechat/rust-crates": patch
---

Moments: Channels posts and live streams are stored and read as the official Linux client does. A live stream (type 34) the server sends as `<finderLive>` is now stored under that name, with its live status, verification icon and cover sizes, so its card is no longer lost; one sent as `<finderLiveInvite>` keeps only the children the official client writes for an invite. The live stream card reads either name. A post is a Channels post (`kind: channels`) only when its type says so (28, or 36 for a long video): a `<finderFeed>` element no longer makes a photo, text, link or other post a Channels post.

In `wechat-profile`, `MomentPost::finder_feed` is now set for posts of types 28 and 36 only, also when the post has no `<finderFeed>`.
