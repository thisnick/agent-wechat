---
"@agent-wechat/client-ui": patch
"@agent-wechat/desktop": patch
---

Share a single `IntersectionObserver` across avatar components with per-key subscriptions and `memo` to avoid full-list rerenders, evict idle offscreen avatar object URLs while pinning visible ones, and add short backoff on temporary cached-avatar fetch failures.
