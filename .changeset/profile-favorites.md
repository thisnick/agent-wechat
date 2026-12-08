---
"@agent-wechat/rust-crates": minor
---

`wechat-profile` reads and writes the official Favorites database, `favorite/favorite.db`. New profiles include it, `apply_initialize_favorites` adds it to an existing profile that lacks it, `apply_favorite_tag_page`, `apply_favorite_item_page` and `apply_favorite_details` store Favorites sync results the way the official client does (including the edit count as `version`, and leaving items the server marks deleted to the item stream), and `ProfileReader` lists favorites, tags, the sync cursors and, paged by row, the items still waiting for details. An item that names a tag not stored yet keeps its details but stays waiting, as in the official client. `apply_favorite_search_reindex` makes the official client rebuild its Favorites search index after stored content was replaced.
