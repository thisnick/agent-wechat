---
"@agent-wechat/rust-crates": minor
---

`wechat-protocol` adds `NativeClient::favorites_edit` (CGI 426 with the replace-object index, as the official client saves an edited note) with `favorites::FavoriteEditReply` and `EDIT_VERSION_CONFLICT`, and `favorites::parse_favorite_note` with `FavoriteStoredNote`, which reads a stored note and builds its edit. `FavoriteNoteItem` gains `tags` and `tag_ids`, written as the note's tag lists. `wechat-profile` adds `apply_favorite_edited` and `FavoriteEdited`, which store an edit the server confirmed.
