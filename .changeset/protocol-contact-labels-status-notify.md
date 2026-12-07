---
"@agent-wechat/cli": minor
"@agent-wechat/rust-crates": minor
---

Read contact labels (tags). The daemon now saves a contact's labels where the official Linux client keeps them (the contact's `extra_buffer` field 30, copied from the contact sync) and keeps the account's label list (`contact.db` `contact_label`) up to date from WeChat: once after it starts, when a contact names a label it doesn't have, and on request. `GET /v1/accounts/{account}/contact-labels` lists the labels, `POST /v1/accounts/{account}/contact-labels/refresh` fetches them again, contacts gain a `labels` field, and `wx contacts labels list` and `wx contacts labels refresh` show and fetch them. WeChat doesn't announce label changes made on another device; a refresh picks them up.

`wechat-protocol` gains `contact_labels` (request builders and reply decoders for listing, creating, renaming and deleting labels and setting a contact's labels, submitted through `NativeClient::contact_rpc_raw`), `read_control` (the strict parsers for read notices from the account's other devices) and `contact_fields` (the DelContact decoder and the mute and pin readers). The read-notice, DelContact and mute/pin parsers moved there from the daemon, which now calls them. Thanks @teest114514 for the first version of the label list request and these parsers.
