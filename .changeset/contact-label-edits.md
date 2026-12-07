---
"@agent-wechat/cli": minor
---

Edit contact labels (tags). `POST /v1/accounts/{account}/contact-labels` creates a label, `PATCH` and `DELETE /v1/accounts/{account}/contact-labels/{id}` rename and delete one, and `PATCH /v1/accounts/{account}/contacts/{id}` takes `labelIds`, the contact's complete new set of labels. Each returns an operation, takes an idempotency key and is sent to WeChat once; an uncertain outcome stops at `needs_review`. After a create, rename or delete the label list is fetched from WeChat again. A contact's `labels` change when WeChat sends the contact back through contact sync, as with the official client, which writes nothing locally. The CLI gains `wx contacts labels create`, `rename` and `delete`, and `wx contacts set --labels` and `--clear-labels`.
