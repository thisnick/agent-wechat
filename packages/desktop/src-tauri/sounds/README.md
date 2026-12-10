# Desktop notification and ringtone sounds

## Soft pair (`AgentWechatSoftPair.wav`)

`AgentWechatSoftPair.wav` is an original synthesized notification chime, selected
for AgentWechat. It contains no recorded or third-party audio samples. The
360 ms WAV uses mono 48 kHz, 16-bit PCM with a peak level of about -13 dBFS.

## Soft ring (`AgentWechatSoftRing.wav` & `AgentWechatSoftRingLong.wav`)

`AgentWechatSoftRing.wav` is an original synthesized incoming-call ringtone
(a double marimba motif), selected for AgentWechat. It contains no recorded or
third-party audio samples. The 3.0 s WAV uses mono 48 kHz, 16-bit PCM with a
peak level of about -12.5 dBFS.

`AgentWechatSoftRingLong.wav` tiles `AgentWechatSoftRing.wav` 8 times into a
24.0 s mono 48 kHz, 16-bit PCM WAV (under Apple's 30 s `UNNotificationSound`
limit) so macOS Notification Center plays a sustained ringtone while the app is
unfocused and stops immediately when the delivered notification is cleared.
Regenerate it with `node packages/desktop/scripts/generate-ring-long.mjs`.

## Soft dial (`AgentWechatSoftDial.wav`)

`AgentWechatSoftDial.wav` is a reference rendering of the original synthesized
outgoing dialing / ringback tone (Soft Ripple motif: a gentle G4 tone lifting
into a quiet D5 bell echo), selected for AgentWechat. It contains no recorded
or third-party audio samples. The 4.0 s seamless loop WAV uses mono 48 kHz,
16-bit PCM calibrated to -22.0 dBFS 300 ms RMS so it sits softly beneath the
incoming ringtone. Outgoing calls synthesize the identical waveform directly in
WebAudio inside `client-ui`, so this file is kept as a reference rendering and
is not bundled into Tauri installers; regenerate it with
`node packages/desktop/scripts/generate-dial-tone.mjs`.

macOS bundles `AgentWechatSoftPair.wav` and `AgentWechatSoftRingLong.wav` at the
app bundle's resource root (`tauri.macos.conf.json`). Linux sends installed paths
to `AgentWechatSoftPair.wav` and the 3.0 s `AgentWechatSoftRing.wav` (plus the
`phone-incoming-call` sound name) to the notification service and falls back to
in-app audio if the daemon does not advertise `sound`. Windows uses native
WinRT `incomingCall` looping toasts (`ms-winsoundevent:Notification.Looping.Call`)
for direct incoming calls, single-play toasts for group conference invitations,
and its native default sound for messages. When the main window
is focused, OS incoming-call alerts are suppressed so the app does not play a
second audio stream over the native notification.
