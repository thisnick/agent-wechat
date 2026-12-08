---
"@agent-wechat/rust-crates": minor
---

`wechat-protocol` can query, accept and refuse a received WeChat Pay transfer: `NativeClient::query_transfer` and `NativeClient::act_on_transfer`, with the `payments` types `TransferRef`, `TransferAction`, `TransferQuery` and `TransferActionReply`. An accept or refuse is sent once; after an error its outcome is uncertain, so query the transfer instead of sending it again.
