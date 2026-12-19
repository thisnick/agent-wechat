---
"@agent-wechat/cli": patch
"@agent-wechat/rust-crates": patch
---

Key `Live98` ARQ deduplication on `nonce_kind` and cross-check exact `(nonce, digest)` duplicates across `rx` and `rx_arq` (mirroring admitted main-ledger `0x06`/`0x67` packets into `rx_arq`) so mutating unauthenticated header bytes cannot replay an accepted ARQ packet or trigger a false `NonceConflict` on strict receivers.
