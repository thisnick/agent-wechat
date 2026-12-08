---
"@agent-wechat/cli": patch
---

Contact and group search (`wx contacts find`, `wx groups find`, and `search` on `GET /v1/accounts/{account}/contacts` and `/groups`) now also matches pinyin, as the official client's search does: `hg` or `haogang` finds 昊罡. It uses the pinyin WeChat's server stores for each name and remark, ignoring case and spaces, and derives it only for a name that has none. Contacts also match their label names and description, and groups match both their name and your remark for them. Nothing is stored and the profile is not changed; only what a search reads is wider.
