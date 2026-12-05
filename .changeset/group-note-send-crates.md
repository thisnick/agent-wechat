---
"@agent-wechat/rust-crates": minor
---

`wechat-protocol` gains `forward::app_msg_send_request_with_source`, which also sends AppMsg field 12 (msgsource) as the official client does for a Group Note, `forward::decode_app_msg_send` and `forward::AppMsgSendReply`, which read the server create time from the reply as well as the result, and `NativeClient::send_app_msg_with_source`. `app_msg_send_request` is unchanged.
