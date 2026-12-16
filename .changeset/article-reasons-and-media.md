---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
"@agent-wechat/client-ui": minor
"@agent-wechat/desktop": minor
---

Distinguish factual `article_unavailable` reasons and extract structured visible media from Official Account articles (#1282).

- HTTP 502 `article_unavailable` responses now include an optional factual `reason` (`authorization_invalid`, `destination_not_allowed`, `timeout`, `response_too_large`, `fetch_failed`, `redirect_not_allowed`, `too_many_redirects`, `http_status`, `body_missing`, or `body_empty`) and, for `http_status`, an integer `upstreamStatus` (`100..=599`). Raw transport errors, authorized URLs, request headers, and page HTML are discarded and never returned. `wx` (human and `--json` output) and `NativeApiError` in `@agent-wechat/shared` surface `reason` and `upstreamStatus`.
- `MessageArticle` adds an optional `media` list of visible images, videos, audio items, embedded players, and ID-only references declared inside `#js_content` in document order (distinguishing `direct`, `player`, and `reference` without synthesizing playback URLs). Media-only articles now succeed with empty `markdown` and populated `media`, and `wx` and the client UI article reader render them cleanly. Thanks to @yingjvwairen for the proposal.
