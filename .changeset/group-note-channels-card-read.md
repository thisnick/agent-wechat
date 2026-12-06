---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
"@agent-wechat/agent-wechat": patch
---

Read Group Notes (接龙, `49/53`) and Channels contact cards (`49/50`) (#399). A Group Note's `body` is its whole text as the sender wrote it, and its `summary` is `{kind: "group_note", noteId, title, format, extra, authorId, entries}` with up to 200 entries, each with its sender, text and time; a note whose data can't be read keeps its `body` and has no `summary`. A Channels card's `summary` is a `contact_card` with `cardKind: "channels"`, its nickname, account name, verification line and verified mark, and `GET /messages/{id}/card-avatar` serves its avatar. `wx messages show` lists a note's entries, and OpenClaw passes both to the model as text. The simulator's `receive_media` control takes `group_note`, `group_note_joined` and `channels_card`.
