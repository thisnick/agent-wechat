---
"@agent-wechat/agent-wechat": patch
---

Voice calls no longer end after 256 replies. Calls with a speech model such as `gpt-realtime-2.1` or Gemini Live, and agent-mode calls, kept every reply they had played and failed when the 257th began; with Gemini Live each interruption also counted. A call now keeps only its 256 most recent replies, which is all it needs to stop audio from a reply that was interrupted.
