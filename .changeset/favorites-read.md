---
"@agent-wechat/cli": minor
---

Read your WeChat Favorites. The daemon syncs Favorites and their tags into the account's profile after it connects, whenever WeChat reports a change, and in the background when you list them. `wx favorites list`, `wx favorites get` and `wx favorites tags list`, and the routes `GET /v1/accounts/{account}/favorites`, `/favorites/{id}` and `/favorite-tags`, show them with their type, text, source, tags and attachment descriptions. Favorites can't be changed and attachments can't be downloaded yet.
