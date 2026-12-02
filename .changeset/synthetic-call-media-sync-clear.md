---
"@agent-wechat/cli": minor
"@agent-wechat/desktop": minor
"@agent-wechat/rust-crates": minor
"@agent-wechat/shared": minor
"@agent-wechat/agent-wechat": minor
---

Calls: support lip-synced synthetic audio/video and video interruption without toggling the camera off.

- Negotiate call protocol version 4 alongside version 3 (`supportedProtocolVersions: [3, 4]`) so older clients and daemons stay compatible both ways.
- Add opt-in `mediaSync: "shared_clock"` (with optional `maxSyncSkewMs`, default 400 ms, cap 1000 ms) on `media.attach` plus `timestampMicros` support on outgoing PCM so the daemon aligns bursted or skewed synthetic audio and video onto the wire together while keeping live calls unpaced with zero added delay.
- Add `call.clear_video` and `wx calls session clear-video` to drop queued outgoing video immediately without turning the camera off for the other party, restarting cleanly on a keyframe with parameter sets.
- Fix gradual outgoing audio drift (~1.9 ms/s) on multi-minute calls by pacing `CallService` audio output on a fixed cadence grid and keeping direct-call audio RTP timestamps advancing across underruns.
