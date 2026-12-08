---
"@agent-wechat/cli": minor
"@agent-wechat/rust-crates": minor
---

Moments: read more shared cards. A post's `kind` and `share.kind` can now be `music` (types 4 and 42), `ting_listen` (47), `ting_category` (48), `channels_live` (34), `mini_program` (30), `lite_app` (41) or `note` (26). The kind comes from the post's type alone, as the official Linux client classifies posts, and a card is shown only when its identifying field is stored (a Ting ID, a live stream ID, a Mini Program or LiteApp ID, or a title). `share` gains optional `subtitle`, `album`, `audioUrl`, `lowAudioUrl`, `coverUrl`, `appId` and `itemId`, read from the elements the official client stores. Addresses are given only when they are http or https, and `coverUrl` is only a cover the card itself names, never a post photo. Other types are unchanged: links, articles and Channels posts read as before, and types such as 5, 32, 33 and 35 stay `other`.

`wechat-profile` adds `MomentCard`, `MomentCardKind` and `ProfileReader::moment_cards`, which read these cards from stored posts. `MomentPost` is unchanged.
