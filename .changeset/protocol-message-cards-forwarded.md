---
"@agent-wechat/rust-crates": minor
---

`wechat-protocol` now reads received messages with the same code the daemon uses: `calls::system_message` (call controls), `location` (static pins), `contact_card::parse_contact_card` and `parse_channels_card` (contact and Channels account cards), `channels_card` (Channels post cards and their video), and `chat_history` (Combine and Forward histories and the download fields of their items). The daemon now calls these instead of its own copies; its output is unchanged.
