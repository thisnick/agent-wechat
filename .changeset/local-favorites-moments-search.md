---
"@agent-wechat/agent-wechat": minor
"@agent-wechat/cli": minor
"@agent-wechat/rust-crates": minor
---

Add strictly local-only text search for saved Favorites and Moments (`GET /v1/accounts/{account}/favorites?search=...`, `GET /v1/accounts/{account}/moments?search=...`, `wx favorites list --search`, `wx moments list --search`), with Chinese/full-width normalization, contact name and pinyin resolution, deterministic row-bounded scanning, coverage metadata (`scanComplete`, `synced`, `pendingDetailsCount`, `savedCount`, `partial`), and additive `wechat-profile` readers (`favorite_items_batch`, `favorite_storage_status`, `stored_timeline_rows`, `stored_moments_coverage`, `contact_aliases`). Track posts deleted through Moments sync whose album rows remain so they are also hidden from ordinary Moments lists, read as deleted by ID, refuse likes/comments/pins, and do not serve cached media or shared articles.
