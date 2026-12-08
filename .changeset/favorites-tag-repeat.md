---
"@agent-wechat/cli": patch
---

Renaming a favorites tag to the name it already has no longer deletes it: WeChat deletes a tag renamed to its own name, so `wx favorites tags rename` and `PATCH /v1/accounts/{account}/favorite-tags/{id}` now report such a rename as applied without sending it, as the official client does. A tag created by `wx favorites set --add-tag` is now reported as applied with its new ID instead of `unconfirmed`.
