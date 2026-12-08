---
"@agent-wechat/cli": minor
"@agent-wechat/desktop": patch
---

Group settings changes no longer need an `Idempotency-Key`: a group remark, save to Contacts, your display name in a group, mute, pin and clearing the announcement set a value, so repeating one leaves the same result. Any key sent is accepted and ignored. A lost WeChat reply on one of these is reported as a retryable failure instead of `needs_review`. Changes others can see (create, rename, members, leave) still need a key; sending the same request with the same key returns the original operation. This is an intentional breaking change: `GET /v1/accounts/{a}/group-mutations/by-idempotency-key` is removed, along with `groupMutationByKey` in the TypeScript SDK. The app recovers a lost group change by sending it again with the same key. In `wx`, `chats pin`, `chats unpin`, `chats mute`, `chats unmute`, `groups remark`, `groups save-to-contacts`, `groups remove-from-contacts`, `groups my-name` and `groups clear-announcement` no longer take `--idempotency-key`; run the command again to retry.
