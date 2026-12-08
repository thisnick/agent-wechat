---
"@agent-wechat/rust-crates": minor
---

`wechat-protocol` adds `contact_fields::contact_profile_extras` and `ContactProfileExtras` to read optional gender, region, signature, add-source (`ModContact` field `27` with field `18` fallback), contact creation time (field `87`), and friend privacy settings from an authenticated `ContactRecord`.
