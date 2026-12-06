---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
---

Send Group Notes (接龙) (#399). `POST /v1/accounts/{a}/sends` takes `kind: "group_note"` with `threadId`, `text` and either `title` (plus optional `format` and `extra`) to start a note, or `joinMessageId` to add your entry to one. A join builds on the newest copy of that note in the chat and keeps every earlier entry as written. The daemon builds the note as the official client does and sends it as one app message; the sender gets no echo, so its own copy is stored from the reply. An uncertain outcome stops at `needs_review` and is never retried. Text containing `]]>` is refused. `wx messages send` gains `--group-note-title`, `--group-note-format`, `--group-note-extra` and `--group-note-join`, used with `--text`, and the shared client gains `sendGroupNote`. Account capabilities report `groupNoteSend`.
