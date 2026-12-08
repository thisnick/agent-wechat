---
"@agent-wechat/rust-crates": minor
---

`wechat-protocol` adds `favorites::FavoriteTextItem`, which builds the official client's `<favitem>` XML, source type and source ID (the MD5 of the text) for a piece of text added to Favorites on its own, and the `FavoriteSourceType::Note` source type (6). `wechat-profile`'s `apply_favorite_new_item` now leaves `fromusr_id` and `realchatname_id` at 0 and adds no `Name2Id` rows, as the official client does for a new row.
