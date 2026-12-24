---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": patch
---

Write the uncompressed size into compressed message fields in the official profile, as the official client does. Without it, the official Linux client's database library can't read the row, and a chat opened there can be missing that message and everything older. This covers messages saved from now on; messages saved by earlier versions keep the old form.
