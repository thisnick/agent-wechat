---
"@agent-wechat/cli": patch
"@agent-wechat/rust-crates": patch
---

Allow CDN routing rules in `getcdndns` tables to omit optional predicate fields (defaulting to wildcard `0`), and allow non-winning rules to omit the target field or carry target `0`, matching WeChat's `svrkit.CDNRuleInfo` schema so large-file uploads/downloads and Moments routing no longer fail during preparation when an unrelated or lower-priority rule lacks a target. Winning rules with a missing or zero target, priority ties, and malformed fields still fail. Thanks to @terry2265899.
