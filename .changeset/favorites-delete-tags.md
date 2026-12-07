---
"@agent-wechat/cli": minor
---

Remove favorites and organize their tags. `wx favorites remove`, `wx favorites set --add-tag/--remove-tag`, `wx favorites tags rename` and `wx favorites tags remove`, and the routes `DELETE` and `PATCH /v1/accounts/{account}/favorites/{id}` and `PATCH` and `DELETE /v1/accounts/{account}/favorite-tags/{id}` (admin scope), send the change to WeChat once and report, per favorite or tag, whether WeChat applied it. Tagging with a new name creates the tag. A lost reply is reported as `favorite_change_uncertain` and is not retried; the next sync shows the result.
