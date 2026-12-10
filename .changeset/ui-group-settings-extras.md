---
"@agent-wechat/client-ui": minor
"@agent-wechat/cli": patch
---

Client UI: add Group Settings extras in Conversation details — edit or clear your private group remark (up to 256 UTF-8 bytes), toggle Save to contacts, publish or edit a text-only group announcement (up to 2,000 characters with persisted idempotency-key receipt recovery when `canMentionAll` is true), and open the on-demand Group QR code dialog with dynamic 7-day expiry, reusable `InfoPopover` progressive disclosure, PNG download, invite link copy when provided, refresh, and error recovery. The daemon's `/capabilities` response now advertises `remark`, `save_to_contacts`, and `set_announcement` in `groupMutations` along with `groupQrCode: true`.
