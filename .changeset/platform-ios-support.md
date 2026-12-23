---
"@agent-wechat/rust-crates": patch
---

`wechat-platform`: add `target_os = "ios"` support for `publish_directory` (`libc::renamex_np` with `libc::RENAME_EXCL`) and a fallback `None` branch for `process_identity` on targets other than Linux, macOS, and Windows.
