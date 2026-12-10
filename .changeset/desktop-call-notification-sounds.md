---
"@agent-wechat/desktop": patch
"@agent-wechat/client-ui": patch
---

Fix incoming-call OS notification sound and foreground/background ringtone arbitration across macOS, Windows, and Linux:

- **macOS:** Bundle a 24 s `AgentWechatSoftRingLong.wav` (8 cycles of `AgentWechatSoftRing`) via `tauri.macos.conf.json` so Notification Center plays a sustained ringtone as the sole background audio owner while respecting Focus/Do Not Disturb and System Notification Settings, dynamically check `UNNotificationSettings.soundSetting`, and fix the unbundled dev fallback sound name.
- **Windows:** Post native WinRT `scenario="incomingCall"` looping toasts (`ms-winsoundevent:Notification.Looping.Call`) with Answer/Decline actions for direct calls, single-play toasts with Open for group conference invitations, `ToastNotifier::Setting()` checks, and programmatic dismissal via `Hide` + `History().RemoveGroupedTagWithId()`.
- **Linux:** Resolve installed/root sound paths cleanly, send `sound-file`, `sound-name` (`phone-incoming-call`), `category` (`call.incoming`), critical urgency, and Answer/Decline actions when supported, and fall back to in-app WebAudio when the notification daemon does not advertise `sound`.
- **Cross-platform:** Upgrade group conference call alerts to use the call notification path (bypassing the 3 s message sound throttle and dismissing when invitations clear), eliminate the unfocused T=0 double-ring race with an explicit `pending` / `os` / `silent` / `app` host directive, stop `notifications_context` from clearing call alerts when unfocused, and make the **Notification sound** toggle silence unfocused background call audio as well.
