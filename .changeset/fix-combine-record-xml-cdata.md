---
"@agent-wechat/cli": patch
"@agent-wechat/agent-wechat": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": patch
---

Fix combine-and-forward (`49/19`) record serialization when forwarding Channels posts or other CDATA-bearing messages, and migrate outgoing/profile XML builders to `quick-xml::Writer`.

- Encode `<recorditem>` in `wechat-protocol::forward::combine_record_xml` as XML-escaped PCDATA instead of CDATA, and re-serialize preserved child fragments (`<finderFeed>`, `<finderLive>`, `<emojiitem>`, `<appbranditem>`, `<weappinfo>`, `<musicShareItem>`) and nested `<recordinfo>` subtrees without inner CDATA sections so WeChat's server no longer re-indents split CDATA joins and truncates Channels cards or subsequent messages.
- Migrate hand-rolled XML builders across `wechat-protocol` (`forward`, `quote_send`, `media_send`, `contact_card`), `wechat-core` (`quote_send`, `mention_send`, `sticker_send`, `payments`, `forwards`, `big_xml`), and `wechat-profile` (`recalls`) to `quick-xml::Writer`.
