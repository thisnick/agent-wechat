---
"@agent-wechat/agent-wechat": minor
"@agent-wechat/cli": minor
"@agent-wechat/rust-crates": minor
---

Replace the full-catalog in-memory snapshot load for message search (`GET /v1/accounts/{a}/messages?search=...` and `GET /v1/accounts/{a}/threads/{thread}/messages?search=...`) with a streaming newest-first k-way scanner in `wechat-profile` (`ProfileReader::message_scanner`) and `wechat-core` bounded deterministically by rows (`MAX_MESSAGE_SEARCH_SCAN_ROWS`) and decoded bytes (`MAX_MESSAGE_SEARCH_SCAN_BYTES`), using sealed keyset cursors and an optional `scanComplete` flag on `NativePage`. Add full-width ASCII/space folding to search matching and add `--search`, `--kind`, and optional `<THREAD>` support to `wx messages list`.
