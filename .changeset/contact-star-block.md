---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
"@agent-wechat/rust-crates": minor
---

Star and block contacts the way the official client does. `PATCH /v1/accounts/{account}/contacts/{id}` takes `starred` or `blocked` (with `expectedVersion`), and `wx contacts set` takes `--starred true|false` and `--blocked true|false`. An ordinary contact's change is one full-contact write built from WeChat's current copy, and the new flag is saved once WeChat accepts (the official client saves it before WeChat replies); a WeCom contact's is a CGI 806 request that finishes when contact sync brings it. Groups can't be starred or blocked. Contacts now report `starred` and `blocked`, and `GET /v1/accounts/{account}/contacts?blocked=true|false` filters on it; blocked contacts stay in the list. A change already in place succeeds without sending anything. `wechat-protocol` adds `ContactMark` and `contact_mark_request`, and `wechat-profile` adds `apply_contact_flag_patch`.
