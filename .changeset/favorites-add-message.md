---
"@agent-wechat/cli": minor
---

Add chat messages to Favorites. `wx favorites add MESSAGE_ID` and `POST /v1/accounts/{account}/favorites` with `{"messageId": ...}` (admin scope) save a text, link or location message the way the official client does, and return the favorite with whether WeChat applied the add. Adding a message that is already a favorite moves that favorite to the top. A lost reply is checked with one Favorites sync before answering, and adding again repeats the same request, which WeChat recognises. Favorites synced from WeChat now also record the message they were saved from (their source ID), which earlier builds left empty.
