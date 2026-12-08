---
"@agent-wechat/cli": minor
"@agent-wechat/rust-crates": minor
---

Contacts gain profile details: `gender` (`male` or `female`), `region` (`country` code, `province` and `city`, as WeChat sends them), `signature` (the "What's Up" text), `source` (how the contact was added: the `code` and, for the ten the official client names, a `kind` such as `wechat_id_search` or `qr_code`) and `addedAt`. Each is null when not set. They appear in `GET /v1/accounts/{account}/contacts`, a contact's detail and `wx contacts get`.

The daemon now saves contact updates as the official Linux client does: each update from WeChat (sync commands 2 and 17, and contact lookups) replaces the contact's whole row and `extra_buffer`, where the profile details live. Fields an update leaves out are cleared. Field versions (ModContact field 89) are saved and compared like the official client, so an older update no longer overwrites a newer remark, label list, source or added time, and updates under a field version are applied at once instead of waiting for a lookup. The flags are stored as the update gives them (mask AND value), and the contact type follows them, as on the official client. Sync command 17, which this build skipped before, is now applied; updates skipped earlier are not replayed. Once per account after upgrading, after its history has caught up, friends saved by an older build are looked up a few at a time to fill in their details.

`wechat-profile` adds `apply_contact_record` (replace a contact's row with one ModContact record, keeping the saved values its field controls keep), `plan_contact_field_controls`, `saved_contact_field_controls` and `contact_profile` (read the profile details). `wechat-protocol` adds `contact_fields::contact_field_controls`, which reads a ModContact's field controls with their versions; `controlled_contact_fields` now reads them as the official client does, without checking the counts or which fields they name.

Removed, as the daemon no longer uses them (the maintainer chose to remove them without a major version bump): `wechat_protocol::contact_fields::contact_mute_patch` and `contact_pin_patch`, which read a mute or pin change from a partial flag mask; `wechat_profile::apply_contact_business_patch`, which patched a business account's row and `biz_info`; and `wechat_profile::apply_contact_label_list`, which wrote a contact's label list alone. `apply_contact_record` replaces the last two.

Thanks @teest114514 for the first version of the profile field readers.
