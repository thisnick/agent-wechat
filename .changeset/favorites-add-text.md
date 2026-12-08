---
"@agent-wechat/cli": minor
---

`wx favorites add --text TEXT` and `POST /v1/accounts/{account}/favorites` with `{"text": ...}` save a piece of text that isn't in any chat as a text favorite of its own, the way the official client saves text to Favorites. Adding the same text again moves its favorite to the top instead of saving it twice. Empty text, text containing a NUL character, and text over 512 KiB are refused with `invalid_favorite_text`.
