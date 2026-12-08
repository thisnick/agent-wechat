---
"@agent-wechat/rust-crates": minor
---

`wechat-protocol` adds Favorites adds: `NativeClient::favorites_add` (CGI 401) with `favorites::FavoriteAddRequest` and `FavoriteAddReply`, `favorites_touch` (CGI 426 with the update-time index) with `FavoriteTouchReply`, and `favorites::FavoriteChatItem`, which builds the official client's `<favitem>` XML, source type and source ID for a text, link or location message, plus `favorite_data_id`. `wechat-profile` adds `apply_favorite_new_item`, `apply_favorite_upload_started` and `apply_favorite_upload_result`, which store an added favorite in the official client's stages, and `ProfileReader::favorite_source_rows`, which finds the rows of a source ID. Item details now read the source ID from the `sourceid` attribute of `<source>`, where the official client writes it.
