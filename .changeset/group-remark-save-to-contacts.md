---
"@agent-wechat/cli": minor
"@agent-wechat/rust-crates": minor
---

Set your private remark for a group and save a group to or remove it from Contacts: `wx groups remark`, `wx groups save-to-contacts` and `wx groups remove-from-contacts`, or `PATCH /v1/accounts/{a}/groups/{id}` with `remark` or `savedToContacts`. Groups now report `savedToContacts`. In `wechat-protocol`, `GroupMutation` gains `Remark` and `SaveToContacts`, built with the new `group_contact_request`. Based on the group work contributed by teest114514 in #1031. Code that matches `GroupMutation` with no wildcard arm needs arms for `Remark` and `SaveToContacts`.
