# Desktop notification and ringtone sounds

## Soft pair (`AgentWechatSoftPair.wav`)

`AgentWechatSoftPair.wav` is an original synthesized notification chime, selected
for AgentWechat. It contains no recorded or third-party audio samples. The
360 ms WAV uses mono 48 kHz, 16-bit PCM with a peak level of about -13 dBFS.

## Soft ring (`AgentWechatSoftRing.wav`)

`AgentWechatSoftRing.wav` is an original synthesized incoming-call ringtone
(a double marimba motif), selected for AgentWechat. It contains no recorded or
third-party audio samples. The 3.0 s WAV uses mono 48 kHz, 16-bit PCM with a
peak level of about -12.5 dBFS.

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

macOS includes both notification WAVs (`AgentWechatSoftPair.wav` and
`AgentWechatSoftRing.wav`) at the app bundle's resource root. Linux sends their
installed paths to the notification service. Windows uses its native default
notification sound. When the main window is focused, OS incoming-call alerts are
suppressed so the app does not play a second audio stream over the native
notification.
