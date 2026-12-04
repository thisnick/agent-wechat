---
"@agent-wechat/cli": major
---

Remove nine HTTP routes that duplicated another route and that `wx`, the SDK and the desktop app never called. Use the route on the right instead:

| Removed | Use |
| --- | --- |
| `GET`, `POST /v1/access-tokens` | `GET`, `POST /v1/tokens` |
| `DELETE /v1/access-tokens/{id}` | `DELETE /v1/tokens/{id}` |
| `GET /v1/accounts/{account}/event-log` | `GET /v1/accounts/{account}/events` |
| `POST /v1/accounts/{account}/login-attempts` | `POST /v1/accounts/{account}/auth/login` |
| `GET`, `DELETE /v1/accounts/{account}/login-attempts/{id}` | `GET`, `DELETE /v1/accounts/{account}/operations/{id}` |
| `POST /v1/accounts/{account}/login-attempts/{id}/cancel` | `DELETE /v1/accounts/{account}/operations/{id}` (the method changes; there is no `POST` form) |
| `GET /v1/accounts/{account}/login-attempts/{id}/qr` | `GET /v1/accounts/{account}/operations/{id}/qr` |

Request bodies and responses are unchanged. A client that used a removed route now gets `404`.
