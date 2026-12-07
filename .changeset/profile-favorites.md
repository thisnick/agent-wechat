---
"@agent-wechat/rust-crates": minor
---

`wechat-profile` reads and writes the official Favorites database, `favorite/favorite.db`. New profiles include it, `apply_initialize_favorites` adds it to an existing profile that lacks it, `apply_favorite_tag_page`, `apply_favorite_item_page` and `apply_favorite_details` store Favorites sync results the way the official client does, and `ProfileReader` lists favorites, tags, the sync cursors and the items still waiting for details.
