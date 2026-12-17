---
"@agent-wechat/cli": minor
"@agent-wechat/client-ui": minor
"@agent-wechat/desktop": minor
"@agent-wechat/shared": minor
---

Add scoped access key (API token) management in **Settings → Access keys** across the desktop and web UI, backed by registry schema v5 token metadata (`tokenPrefix`, `createdAt`, `lastUsedAt`, `revokedAt`), `wxk_`-prefixed token generation, typed `/v1/tokens` HTTP/SDK contracts, `GET /v1/status` caller `auth` capability metadata, human-readable `wx tokens list` table output, and protected `0600` token file export on desktop.
