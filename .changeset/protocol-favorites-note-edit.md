---
"@agent-wechat/rust-crates": minor
---

`wechat-protocol` adds `NativeClient::favorites_edit` (CGI 426 with the replace-object index, as the official client saves an edited note) with `favorites::FavoriteEditReply` and `EDIT_VERSION_CONFLICT`, `favorites::parse_favorite_note` with `FavoriteStoredNote` (including `title`, `body_data_id`, `body_full_md5` and `matches_edit`), `favorites::FavoriteNoteEdit` which builds an edited note's XML with carried-over tags without changing `FavoriteNoteItem`, and conflict-copy builders `favorites::FavoriteNoteConflictCopy`, `FavoriteNoteEdit::conflict_copy`, `CONFLICT_NOTE_TITLE_PREFIX`, `favorite_note_conflict_title` and `is_favorite_note_conflict_title`. `wechat-profile` adds `apply_favorite_edited`, `FavoriteEdited`, and `ProfileReader::favorite_rows_matching`.
