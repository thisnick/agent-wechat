---
"@agent-wechat/cli": minor
---

Accept or send back a WeChat Pay transfer you received: `wx messages transfer accept <ID> --server-id <SERVER_ID>` and `wx messages transfer refuse`, or `POST /v1/accounts/{a}/messages/{id}/transfer/accept` and `/transfer/refuse` with an idempotency key (`admin` scope). This moves real money, so the request is sent to WeChat once and never repeated. Afterwards the daemon asks WeChat for the transfer's status and saves it in the profile, as the official client does. If the reply is lost, that one status check settles the action when it can; otherwise the operation stops at `needs_review` and the transfer stays claimed. A refusal by WeChat (for example, no real-name verification for WeChat Pay) frees the transfer for another try. Opening red packets isn't supported.
