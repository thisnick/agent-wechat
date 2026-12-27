---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": patch
---

Accept all XML 1.0 characters (including `U+007F` through `U+009F`) in incoming recall notices, friend request greetings, template notices, plain system notices, and transfer notices so sender or group display names containing those characters no longer block sync batches or drop notices (thanks @kurobaryo for the diagnosis in #1572). Already blocked recall batches are picked up automatically on daemon restart or projection recovery.
