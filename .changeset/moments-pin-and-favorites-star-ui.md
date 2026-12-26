---
"@agent-wechat/cli": minor
"@agent-wechat/client-ui": minor
"@agent-wechat/desktop": minor
"@agent-wechat/shared": minor
---

Add desktop UI support for pinning your own Moments posts to the top of your album (overflow menu action, `Pinned` pill, pinned-first ordering in Feed view, dedicated Pinned section in Grid view, and read-only pinned display on friend albums) and starring Favorites (detail topbar `Star`/`Starred` toggle with honest unknown state, sidebar star indicator, and a **Starred** filter pill backed by a new `GET /v1/accounts/{account}/favorites?starred=true|false` query parameter, `wx favorites list --starred` CLI flag, and `favorites(..., { starred })` SDK option).
