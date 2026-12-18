---
"@agent-wechat/client-ui": patch
"@agent-wechat/desktop": patch
---

Clear the Moments feed update dot whenever a fresh page-1 Moments feed load succeeds (including opening Moments from the sidebar even when the notified post is absent from page 1, SSE gap recovery, and post-publish refreshes), refresh and clear when clicking the sidebar Moment button or Feed tab while already on the Moments feed, and queue concurrent `markMomentsRead` calls instead of dropping newer cutoffs.
