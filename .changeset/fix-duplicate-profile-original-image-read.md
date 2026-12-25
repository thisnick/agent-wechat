---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": patch
---

Resolve original image bytes by advertised content MD5 in `wechat-profile` (`ProfileReader::cached_image`) even after the message receives its own `MessageResourceInfo` row (for example from caching its standard or thumbnail copy) and across multiple hardlink rows holding identical verified bytes. Previously, an image message whose original was adopted from an earlier duplicate copy in the official profile was reported `available`, yet reading its content returned `404 media_not_cached` once a standard/thumbnail resource row or a second hardlink row existed. Existing affected rows now read directly from the owned profile file with full MD5 and SHA-256 verification without migration, re-download, or duplicate storage.
