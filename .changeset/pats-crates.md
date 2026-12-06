---
"@agent-wechat/rust-crates": minor
---

`wechat-protocol` gains the `pat` module, with `send_pat_request`, `decode_send_pat_response`, `pat_client_id` and `SendPatResponse` for CGI 849 `sendpat`, and `NativeClient::send_pat` and `AsyncAccountRequest::send_pat`. `wechat-profile` gains `PAT_LOCAL_TYPE` and `delete_projected_message`, which deletes one message row of a given type and moves its chat's session back to the previous row. `apply_message_projection` accepts an empty sender for a pat row, which stores the empty-username ID as the official client does, and `apply_message_session_projection` never counts a pat as unread and records the session's first unread pat.
