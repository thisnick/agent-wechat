---
"@agent-wechat/cli": patch
"@agent-wechat/rust-crates": patch
---

Fall back to atomic POSIX directory `rename` on Linux when `renameat2(RENAME_EXCHANGE)` is unsupported by the kernel or filesystem (such as btrfs on kernels older than 4.7, including Synology DSM 7), allowing fresh managed profile creation to succeed instead of failing into `profileRecoveryPending`. Thanks to @MingqianLi-Pitt.
