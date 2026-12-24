---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
"@agent-wechat/rust-crates": minor
---

Look up a Mini Program by its AppID with `wx miniprogram info` (name, description, icon, released version, subpackages and allowed addresses), and download its released package with `wx miniprogram fetch`, as a `.wxapkg` file or unpacked into a new directory. The package is checked against WeChat's MD5 and never run. The API adds `GET /v1/accounts/{account}/mini-programs/{app}` and `GET /v1/accounts/{account}/mini-programs/{app}/packages/{version}/whole`, and `wechat-protocol` adds the matching requests. Thanks to @teest114514.
