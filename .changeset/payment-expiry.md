---
"@agent-wechat/cli": minor
"@agent-wechat/desktop": minor
"@agent-wechat/rust-crates": minor
---

Show when a transfer or red packet expires. WeChat's expiry updates are saved in the profile's payment tables like the official app does, the original message's status changes, and WeChat's notices about a transfer appear in the chat: the payer's expiry notice, and the receiver's reminder, which becomes the expiry notice. The official Linux app leaves the receiver's first reminder unchanged. A transfer's receipt or refund now also updates the original request's status.
