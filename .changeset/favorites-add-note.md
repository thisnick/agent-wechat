---
"@agent-wechat/cli": minor
---

`wx favorites add --note TEXT` and `POST /v1/accounts/{account}/favorites` with `{"note": {"text": ...}}` make a note of plain text in Favorites, the way WeChat's note editor makes one: each line becomes a paragraph, empty lines are kept, and the note's body is uploaded to Favorites before the note is added. Each add makes a new note, even with the same text. Text with no line of text (empty or only line breaks), a NUL character, is over 100,000 characters or has a line over 10,000 characters is refused with `invalid_favorite_text`. The SDK's `addFavorite` takes `{ note: { text } }`.
