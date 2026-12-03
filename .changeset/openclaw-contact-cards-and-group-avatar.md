---
"@agent-wechat/agent-wechat": minor
"@agent-wechat/client-ui": patch
"@agent-wechat/desktop": patch
---

- OpenClaw: deliver incoming contact cards (types `42`, `66`, and `67`) to the agent and group chat history with their display-safe card details (WeChat ID, username, verification, organization, certification info, and region), keep custody rechecks stable across per-read `recipientRef` rotation, and align `49/40` forwarded chat-history stub read-receipt and history tool handling with `49/19`.
- Client UI: let clicking another member's avatar in a group chat open their contact card directly (resolving uncached group member metadata when needed), and fix contact card message avatars being vertically clipped by the outer message avatar margin rule.
