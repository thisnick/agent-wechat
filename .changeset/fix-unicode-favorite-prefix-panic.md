---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": patch
---

Prevent Favorites note-body validation from panicking when valid UTF-8 text begins with non-ASCII characters. The validator now checks the ASCII XML prefixes byte-wise without slicing a UTF-8 string at an invalid character boundary.
