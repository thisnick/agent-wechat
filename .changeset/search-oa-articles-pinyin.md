---
"@agent-wechat/agent-wechat": minor
"@agent-wechat/cli": minor
---

Add local text search over saved Official Account articles (`GET /v1/accounts/{account}/official-accounts/feed?search=...` and `wx official-accounts feed --search`), preserving each matched article's original `index` in multi-article pushes and reporting `scanComplete` with deterministic push-count scan pagination. Add Chinese pinyin (full pinyin, initials, and remark pinyin) and full-width text matching plus `search` / `query` parameter aliases on followed Official Account listings (`GET /v1/accounts/{account}/official-accounts` and `wx official-accounts list --search`).
