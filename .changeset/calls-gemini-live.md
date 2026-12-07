---
"@agent-wechat/agent-wechat": minor
---

Voice calls can use Google Gemini Live. Set `calls.voice.realtime.provider` to `google` and `realtime.model` to a Gemini Live model such as `gemini-4-live`. The speech model asks your agent through the consult tool, as it does with `gpt-realtime-2.1`. The key comes from the new `calls.voice.realtime.providers.google.apiKey`, or else OpenClaw's Google key. Providers other than `openai` and `google` still fail preflight.
