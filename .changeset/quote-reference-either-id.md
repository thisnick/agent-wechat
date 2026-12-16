---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
---

Accept either `messageId`, `serverId`, or both in quote/reply references across `POST /v1/accounts/{account}/sends` (`text`, `image`, `video`, `voice`, `media_batch`, and `sticker`), `wx messages send`, `wx stickers send`, and the TypeScript SDK. Supplying both fields continues to cross-check the saved row's server ID and preserves existing idempotency request hashes and `wx` receipt bindings; supplying only `messageId` reads the saved row's server ID (refusing rows without one as `quote_target_unavailable`), and supplying only `serverId` looks up the unique message in the target chat.
