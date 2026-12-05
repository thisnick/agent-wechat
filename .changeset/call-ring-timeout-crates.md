---
"@agent-wechat/rust-crates": minor
---

`wechat-protocol` gains `calls::personal::exit_accept_timeout`, the callee's ring-timeout Exit (reason 4, with `talk_fail` set) that the official client sends when an acknowledged incoming direct call goes unanswered. `wechat-calls` gains `NativeIncomingSession::accept_timeout`, which sends that Exit once from the acknowledged state, and `NativePersonalSession::cancel_with_reason`, which cancels an unanswered outgoing invitation with a chosen `CancelReason` (now also re-exported from `wechat_calls::session`). `NativePersonalSession::cancel` is unchanged and still sends the manual-cancel reason.
