---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Tighten an existing owned `agent/media` directory with overly broad permissions (such as `0755`) to `0700` on an opened handle instead of failing media uploads with HTTP 500, and tighten existing owned regular media payload files on read when their permissions are too open. Already-private cached files under a symlinked `agent/media` stay readable without modifying anything through the link; writes, permission repair, and cleanup refuse symlinks with HTTP 409 `media_storage_unsafe`, and non-directories and foreign-owned paths are refused for all operations (keeping the strict `dataDir` check unchanged). `wx daemon doctor` and `wx daemon doctor --fix` skip `agent/media` cleanup when the folder is unsafe, continue trimming `control.sqlite`, and warn with recovery instructions. Thanks to @snowzlmbot (#1505).
