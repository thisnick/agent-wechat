---
"@agent-wechat/cli": minor
"@agent-wechat/agent-wechat": minor
"@agent-wechat/client-ui": minor
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": minor
---

Add unified single-message and batch message forwarding (`separate` one-by-one and `combine` 49/19 chat-history records, plus optional trailing note):

- Add native protocol support for static location forwarding (`Type = 48` over CGI `522`), preserved app-message forwarding and combine-and-forward (`49/19`) record building over CGI `222`, and official-profile echo reconciliation.
- Add sidecar `message_forwards` storage (`V016__message_forwards.sql`) integrated into retention and operation recovery, exposed via `POST /v1/accounts/{account}/forwards` and `GET /v1/accounts/{account}/forwards/by-idempotency-key` (`NativeOperation`, `kind: "message_forward"`), reusing `/operations/{id}` for polling and cancellation.
- Add `wx messages forward <TO_CHAT> <MESSAGE_ID>...` CLI command and `NativeWeChatClient.forwardMessages` / `forwardByKey` SDK methods.
- Add the `wechat_forward` OpenClaw tool (batch `combine` by default, owner-gated with destination policy checks for cross-chat forwarding).
- Add single-message hover Forward, multi-select batch forwarding (one-by-one and combine-and-forward with combinability checks), `ForwardMessagesDialog` (destination picker, mode toggle, title override, trailing note, durable idempotency custody), and secondary **Forward…** action for unsaved contact cards in `ContactDetailDialog`.
