---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": patch
---

Accounts with thousands of chats open and save messages with much less work: checking the message database no longer searches its whole list of tables again for every chat. On accounts with many saved people, saving changes to people and group members already saved no longer reads the whole contact list for each of them.
