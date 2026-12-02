---
"@agent-wechat/cli": minor
"@agent-wechat/agent-wechat": minor
"@agent-wechat/client-ui": minor
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": minor
---

Add native WeChat contact card (`Type = 42`, plus forwarding of `42`/`66`/`67`) sending, receiving, and UI interactions (#806):

- Support projecting incoming and outgoing contact cards in the official profile, resolving `contactId` (`"self"`, `wxid_*`, `gh_*`) or forwarding stored cards by `sourceMessageId` via `POST /v1/accounts/{account}/sends` (`kind: "contact_card"`), and serving card avatars via `GET /v1/accounts/{account}/messages/{id}/card-avatar`.
- Add `wx messages send --contact-card <CONTACT_ID>` and `--forward-card <MESSAGE_ID>` CLI flags.
- Add clickable contact cards, card detail inspection (including adding unsaved personal cards via `scene = 17`), a composer contact card picker, and a Share card destination dialog in the client UI.
- Add the dedicated `wechat_send_contact_card` tool to the OpenClaw plugin (`"self"` in any permitted chat; other contacts restricted to owner invocations).
