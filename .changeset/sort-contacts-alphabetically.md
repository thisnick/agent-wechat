---
"@agent-wechat/cli": minor
"@agent-wechat/client-ui": minor
"@agent-wechat/desktop": minor
"@agent-wechat/rust-crates": minor
---

Sort contacts, groups, and group members alphabetically (with Chinese pinyin support) across the native daemon, CLI, and client UI, and close remaining pinyin projection gaps:

- Native daemon & crates: sort paginated `/contacts`, `/groups`, and `/groups/{id}/members` views in `wechat-core` using stored official pinyin columns (`remark_quan_pin`, `remark_pin_yin_initial`, `quan_pin`, `pin_yin_initial`) with an in-memory Hanzi-to-pinyin fallback for room display names and rows without stored pinyin, placing letters and Chinese pinyin before digits and symbols (`#`) while keeping encrypted pagination cursors stable across renames.
- Protocol & group projection: add `decode_group_member_pinyin` / `GroupMemberPinyin` in `wechat-protocol` and persist server-supplied member nickname pinyin from CGI 119/120 replies, clear stale group pinyin on rename (`op27`) until server sync updates it, add `ProfileReader::contact_pinyin` / `ContactPinyin` in `wechat-profile`, and populate server-format pinyin in `wechat-simulator`.
- Client UI: preserve backend alphabetical order across the Contacts tab, pickers, group member lists, and OmniSearch (including when enriching saved contacts with matching contact requests), and apply consistent letter-before-symbol pinyin sorting to OmniSearch's merged "Other people" section.
