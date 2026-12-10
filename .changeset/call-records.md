---
"@agent-wechat/cli": minor
---

Save call records (message type 50) as messages, as the official Linux client does, instead of skipping them. A missed, declined or ended voice or video call now appears in the chat, fires `message.committed`, and reads back with a `call` summary. The row keeps the server's call bubble unchanged, with the bubble's own time; the chat list shows "Voice Call" or "Video Call", and only a missed call counts as unread. An old legacy call invitation is saved as a "Not answered" call. Call records in groups (the official client receives none) and legacy invitations still ringing stay skipped, and calls this daemon places or answers itself don't add a record yet. Also fixes the outcome read from a saved record's wording code for five codes (not connected, can't accept calls, declined or answered on another device, and a call with a duration).
