---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": minor
---

Accounts with tens of thousands of saved people respond quickly again. Listing or searching contacts, opening one contact, and loading chats, groups and group messages no longer reread the whole contact list for every request, and contact lists now work beyond 100,000 people (up to 500,000).

For Rust callers, `wechat-profile` adds `ProfileReader::contact_catalog_entries`, which reads the names that order and search a contact list, and `ProfileReader::contacts_by_usernames`, which reads up to 200 contacts by username.
