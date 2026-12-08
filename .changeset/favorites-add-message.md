---
"@agent-wechat/cli": minor
---

Add chat messages to Favorites. `wx favorites add MESSAGE_ID` and `POST /v1/accounts/{account}/favorites` with `{"messageId": ...}` (admin scope) save a text, link or location message the way the official client does, and return the favorite with whether WeChat applied the add. Adding a message that is already a favorite moves that favorite to the top. A lost reply is checked with one Favorites sync before answering; adding again sends the same request with the same client ID unless the favorite has arrived by then, and adds of one account run one at a time. Favorites synced from WeChat now also record the message they were saved from (their source ID); favorites earlier builds stored without it get it from their stored XML the next time a message is added, so adding one of them again moves it instead of saving it twice.
