---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
"@agent-wechat/rust-crates": minor
---

Send a location pin with `wx messages send CHAT_ID --location LAT,LON --title NAME` or `kind: "location"` on `POST /v1/accounts/{account}/sends`. The pin is saved to your own chat history like other messages. `wechat-protocol` gets `location::static_location_xml`, which builds the pin's message XML. Thanks @teest114514 for the original implementation.
