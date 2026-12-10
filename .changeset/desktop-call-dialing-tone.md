---
"@agent-wechat/client-ui": patch
"@agent-wechat/desktop": patch
---

Add an outgoing dialing / ringback tone (**Soft Ripple**, `AgentWechatSoftDial.wav`) for direct and group conference calls:

- Generalize the in-app WebAudio call audio player (`CallSoundPlayer`) to play mutually exclusive `"incoming"` and `"dialing"` loops over a single `AudioBufferSourceNode`, preventing any overlap with the incoming ringtone.
- Play the dialing tone immediately when placing an outgoing direct call or starting a group conference call, and stop it on connect, first remote participant joining a conference, all conference invitees reaching a terminal non-joined state, cancel/hangup, failure/timeout/rejection, disconnect, or ownership loss.
- Keep `joinConference()` and mid-call `inviteMembers()` silent, respect the call speaker mute control independently of the incoming ringtone mute button, and commit the deterministic generator (`packages/desktop/scripts/generate-dial-tone.mjs`) and reference WAV rendering (`packages/desktop/src-tauri/sounds/AgentWechatSoftDial.wav`, not bundled in installers since playback runs in WebAudio).
