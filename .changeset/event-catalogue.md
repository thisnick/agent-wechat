---
"@agent-wechat/cli": patch
"@agent-wechat/shared": minor
---

Document the account event log. Every event kind is now declared once in the daemon, and `interfaces/http/events.txt` lists each kind as `consumer` (documented, with typed data) or `diagnostic` (untyped data that may change without notice), with every field of each consumer kind's data. The SDK adds a payload type for each consumer kind, `NativeEventOf<K>` and `NativeKnownEvent`, which narrow on `kind`, the `NATIVE_CONSUMER_EVENT_KINDS` and `NATIVE_DIAGNOSTIC_EVENT_KINDS` lists, and the `knownEvent` and `isEventKind` helpers; `NativeEvent` is unchanged. Event kinds and field values on the wire are unchanged. Inside `data`, `favorites.sync` now sends `state` first; JSON objects are unordered, so readers that look fields up by name see no difference.
