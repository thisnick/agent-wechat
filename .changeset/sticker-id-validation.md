---
"@agent-wechat/cli": patch
---

Check sticker and preparation IDs the same way on the Saved sticker, sticker download and sticker preparation routes. A malformed ID now gets `400` before any lookup, as `PATCH` and `DELETE /v1/accounts/{account}/custom-stickers/{id}` already did:

| Request | Before | Now |
| --- | --- | --- |
| `GET /v1/accounts/{account}/custom-stickers/{id}` with an `id` that is not 32 hexadecimal characters | `404 custom_sticker_not_found` | `400 invalid_sticker_id` |
| `POST /v1/accounts/{account}/sticker-downloads` with only a malformed `stickerId` | `404 custom_sticker_not_found` | `400 invalid_sticker_id` |
| `GET /v1/accounts/{account}/sticker-preparations/{id}` with an `id` over 100 characters or with control characters | `404 not_found` | `400 invalid_request` |
| `POST /v1/accounts/{account}/custom-stickers` with such a `preparationId` | `404 not_found`, or the admission error (for example `409 auth_required`) when signed out | `400 invalid_request` |

Sticker IDs in uppercase hexadecimal now name the same sticker as their lowercase form on these routes too: `GET .../custom-stickers/{id}` and a Saved `sticker-downloads` request find the item instead of returning `404`, and an uppercase `afterId` in `PATCH .../custom-stickers/{id}` is matched like a lowercase one. Requests that use the IDs the daemon returns are unchanged. A retry that spans the upgrade, reuses its idempotency key and sends an uppercase `stickerId` in a pack `sticker-downloads` request or an uppercase `afterId` gets `409 idempotency_conflict`, because the ID is now lowercased before the request is recorded.
