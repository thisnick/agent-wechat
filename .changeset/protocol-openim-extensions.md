---
"@agent-wechat/rust-crates": minor
---

`wechat-protocol` adds OpenIM detail, resource wording, and sync codecs and `NativeClient` operations: `lookup_openim_contact_detail` (full `OpenIMContact` fields and nested `custom_info` JSON), `lookup_openim_resource` (CGI `453` repeated `AppIdResource`/`AcctTypeResource` and `WordingIdResource` batch lookup), `sync_openim_contacts` (CGI `810`), and `sync_openim_contact_stream` (CGI `15031`).
