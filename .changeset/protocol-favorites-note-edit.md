---
"@agent-wechat/rust-crates": minor
---

`wechat-protocol` adds `NativeClient::favorites_edit` (CGI 426 with the replace-object index, as the official client saves an edited note) with `favorites::FavoriteEditReply` and `EDIT_VERSION_CONFLICT`, `favorites::parse_favorite_note` with `FavoriteStoredNote` (including `body_data_id`, `body_full_md5` and `matches_edit`), and `favorites::FavoriteNoteEdit` which builds an edited note's XML with carried-over tags without changing `FavoriteNoteItem`. `wechat-profile` adds `apply_favorite_edited` and `FavoriteEdited`, which store an edit the server confirmed.
