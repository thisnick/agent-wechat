---
"@agent-wechat/rust-crates": minor
---

`wechat-protocol` changes Favorites: `NativeClient::favorites_delete` (up to `favorites::DELETE_LIMIT` items), `favorites_bind_tags` (add and remove item tags, creating tags by name), `favorites_rename_tags` and `favorites_delete_tags`, each returning a `FavoriteChangeReply` with the server's result per item or tag and the tags it returned. `wechat-profile` adds `apply_favorite_deletions`, which removes confirmed deleted items and their tag links, and `apply_favorite_tags`, which stores tags a tag request returned without moving the tag sync cursor.
