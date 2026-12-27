---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": patch
---

Read a received location whose place name or address holds a control character, such as a line break. Save a location the daemon can't read as it was received, without its details, instead of leaving the message out and holding back the saved sync position. Locations an earlier version held back are saved when the daemon restarts. Keep received names, titles and addresses on one line in the text of downloaded messages and forwarded chat histories, so a line break in one can't look like another field or message.
