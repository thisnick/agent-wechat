---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
"@agent-wechat/agent-wechat": minor
"@agent-wechat/desktop": minor
"@agent-wechat/rust-crates": minor
---

Send a location pin with `wx messages send CHAT_ID --location LAT,LON --title NAME` or `kind: "location"` on `POST /v1/accounts/{account}/sends`. The pin is saved to your own chat history like other messages. Coordinates are WGS-84, as GPS gives them, and are converted for mainland China, where WeChat uses GCJ-02; add `--coordinate-system gcj02` to send numbers copied from WeChat, Tencent Maps or Amap unchanged.

Locations you read are now WGS-84 too: for a pin or favorite in mainland China, `latitude` and `longitude` change by up to about 700 meters, and `coordinateSystem` is `wgs84` instead of `unknown`. The place of a Moments post is converted in the same way. WeChat's own numbers are in the new `wechatLatitude` and `wechatLongitude`. Elsewhere the numbers stay the same.

`wechat-protocol` gets `location::static_location_xml`, which builds the pin's message XML, and `wechat-profile` gets `ProfileReader::moment_place_ids`. Thanks @teest114514 for the original implementation.
