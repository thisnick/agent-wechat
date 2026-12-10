---
"@agent-wechat/rust-crates": minor
---

`wechat-protocol` adds rich Favorites note builders and parsers for pictures, videos and files: `favorites::NOTE_MEDIA_LIMIT`, `favorites::NOTE_FILE_SIZE_LIMIT`, `favorites::FavoriteNoteMediaKind`, `favorites::FavoriteNoteMediaItem`, `favorites::FavoriteNotePart`, `favorites::FavoriteRichNoteItem`, `favorites::FavoriteRichNoteEdit`, `favorites::FavoriteRichNoteConflictCopy`, `favorites::favorite_note_size_desc`, `favorites::favorite_note_parts_html`, `favorites::favorite_note_parts_abstract`, `favorites::next_favorite_note_html_id`, and `FavoriteStoredNote` fields/methods (`body_format`, `media`, `unsupported_media_items`, `is_editable`, `edit_parts`, `edit_text_keeping_media`) for roundtripping carried-over media with `<dataitemsource/>`.
