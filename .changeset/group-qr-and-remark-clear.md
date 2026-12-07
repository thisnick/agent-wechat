---
"@agent-wechat/cli": minor
"@agent-wechat/rust-crates": minor
---

Fetch a joined group's invite QR code with `wx groups qr-code` or `GET /v1/accounts/{a}/groups/{id}/qr-code`, live from WeChat as the official client does. The code is not saved. Clear a group remark with `wx groups remark <ID> --clear` or `{"remark": ""}`. `wechat-protocol` adds `group_qr_code_request`, `decode_group_qr_code`, `GroupQrCode`, `NativeClient::group_qr_code_raw` and `Service::GroupQrCode`, and accepts an empty `GroupMutation::Remark` as a clear.
