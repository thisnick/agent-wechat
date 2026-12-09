---
"@agent-wechat/cli": patch
---

A contact lookup whose record this build can't read no longer counts as answered anywhere. A contact metadata refresh now reports such a record as a failed item, with `profileProjection: "partial"`, instead of `complete` with nothing saved. The contact catalog sync no longer marks that friend as done. It finishes the page's other friends, asks for that record again on each following pass, and leaves the page unfinished meanwhile (`reason: "unreadable_contact_records"`, with `unreadableCount`). After eight passes it gives the record up so it can't hold the catalog forever. The pass that gives it up counts it in `failedItems` and `unreadableCount` (`reason: "contact_record_unreadable"`) and sends a `contacts.lookup` event with `state: "dropped"` and `source: "catalog"`. A contact WeChat refused earlier now stays in the unavailable list when a later answer can't be read.
