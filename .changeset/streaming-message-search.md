---
"@agent-wechat/agent-wechat": minor
"@agent-wechat/cli": minor
"@agent-wechat/desktop": minor
"@agent-wechat/rust-crates": minor
---

Replace the full-catalog in-memory snapshot load for message search (`GET /v1/accounts/{a}/messages?search=...` and `GET /v1/accounts/{a}/threads/{thread}/messages?search=...`) with a streaming newest-first `sort_seq` k-way scanner in `wechat-profile` (`ProfileReader::message_scanner`) and `wechat-core` bounded deterministically by rows (`MAX_MESSAGE_SEARCH_SCAN_ROWS`) and decoded bytes (`MAX_MESSAGE_SEARCH_SCAN_BYTES`), using sealed keyset cursors and an optional `scanComplete` flag on `NativePage`. Add full-width ASCII/space folding to search matching, add `--search`, `--kind`, and optional `<THREAD>` support to `wx messages list`, and update in-chat history search to continue through empty scan windows with a `Stop` action instead of showing a premature empty state.
