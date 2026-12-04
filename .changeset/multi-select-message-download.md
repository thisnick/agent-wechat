---
"@agent-wechat/cli": minor
"@agent-wechat/client-ui": minor
"@agent-wechat/desktop": minor
"@agent-wechat/shared": minor
---

Add multi-select message download across the native daemon, HTTP API, `wx` CLI, shared SDK, Tauri desktop app, and client UI.

- Daemon & HTTP API: add ephemeral `/v1/accounts/{account}/downloads/preview`, `/downloads`, `/downloads/{id}`, and `/downloads/{id}/content` routes (with `capabilities.messageDownload: true`) that keep zero state in `control.sqlite`, default to `original` quality with automatic fallback to the best available copy, stream single-item selections as raw files, and stream multi-item selections as ZIP archives (`messages.txt`, `manifest.json`, and numbered media files) in constant memory.
- CLI: add `wx messages download` (`--dry-run`, `--standard`, `--cached-only`, `--format zip|dir`, `--output`, `--detach`, `--wait`) and `wx messages downloads <get|save|cancel>`.
- Desktop & Client UI: generalize multi-select to allow selecting downloadable messages including voice notes and WeCom cards, add a Download button and Preview/Progress dialog (showing estimated or unknown sizes, original-file toggle ON by default, and automatic fallback notices), and stream ready downloads directly from the desktop hub to disk without buffering bytes in WebView memory.
