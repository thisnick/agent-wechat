---
"@agent-wechat/rust-crates": patch
---

`wechat-profile`: `apply_contact_label_list` with an empty list no longer adds an empty label list (field 30) to a contact that has none saved; it reports the contact as unchanged.
