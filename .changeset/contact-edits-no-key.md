---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
"@agent-wechat/agent-wechat": minor
---

Contact edits, contact removal and deleting a friend request's local history no longer take an idempotency key, because repeating any of them leaves the same result. `PATCH` and `DELETE /v1/accounts/{account}/contacts/{id}` and `DELETE /v1/accounts/{account}/contact-requests/{id}` ignore an `Idempotency-Key` header, and each request is its own attempt. `wx contacts set`, `wx contacts remove` and `wx contacts requests delete` drop `--idempotency-key`, and `wx contacts set` no longer saves an intent file under `receipts/`. The TypeScript SDK's `updateContact`, `removeContact` and `deleteContactRequest` drop their `key` argument. The OpenClaw contact tools' `remove` and request `delete` actions no longer take `idempotencyKey`. If a reply is lost, send the change again: a removal of someone already removed, a delete of history already gone, and a privacy change already in place now succeed without sending anything. Sending and accepting friend requests still take a key. Intent files that earlier versions of `wx contacts set` left under `receipts/` (`contact-update-*.json` and `.lock`) are no longer read and can be deleted.
