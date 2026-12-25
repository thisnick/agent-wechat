---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Tighten an existing owned `agent/media` directory with overly broad permissions (such as `0755`) to `0700` on an opened handle instead of failing media uploads with HTTP 500, and tighten existing owned regular media payload files on read when their permissions are too open. Refuse symlinks, non-directories, and foreign-owned paths with HTTP 409 `media_storage_unsafe` without modifying them, while keeping the strict `dataDir` check unchanged. Thanks to @snowzlmbot (#1505).
