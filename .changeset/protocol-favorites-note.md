---
"@agent-wechat/rust-crates": minor
---

`wechat-protocol` adds `favorites::FavoriteNoteItem`, which builds the official client's `<favitem type="18">` XML for a note of plain text, with `favorite_note_html` (the note's body file), `favorite_note_abstract` (its text data item), `favorite_note_source_id`, `favorite_note_device_id`, `favorite_note_body_digest` and the editor's limits (`NOTE_TEXT_LIMIT`, `NOTE_LINE_LIMIT`, `NOTE_ABSTRACT_LIMIT`, `NOTE_BODY_HTML_ID`). `wechat-profile` adds `apply_favorite_unsent_removed`, which removes the row of a favorite whose add surely did not reach the server.
