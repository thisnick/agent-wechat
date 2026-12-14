---
"@agent-wechat/client-ui": minor
"@agent-wechat/desktop": minor
---

Client UI: redesign the Settings modal with a scope-aligned three-tab Information Architecture (`General`, `Accounts`, `Hubs`) built on the shared `<Dialog>` and `<ModalHeader>` primitives:

- **General**: Display (`Appearance`, `Language`), Calls (`Camera preview before video calls` toggle + passive `Microphone`, `Speaker`, and `Camera` selectors synced with `CallController`), Desktop app controls (`Open at login`, master `Message notifications`, `Notification sound`, and `Command-line tool` / `Install wx`), and `About` / `DesktopUpdates` + support links.
- **Accounts**: Hub-scoped multi-account manager absorbing the retired `ProfileDialog`, allowing inspection and management of any account on the current hub across clearly separated `Hub settings`, `This app (local only)` (per-account notifications with shortcut to General + local temporary cache), and `WeChat session and profile` cards; reachable from both chat and the pre-account `AccountChooser` screen.
- **Hubs**: Saved/current hub switcher with inline `+ Connect hub` form, Web `Switch hub` control, active remote hub credentials card, and a separated `This computer’s local hub daemon` section with Troubleshoot controls.
