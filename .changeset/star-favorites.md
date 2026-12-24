---
"@agent-wechat/cli": minor
"@agent-wechat/rust-crates": minor
---

Favorites: star a favorite. `wx favorites set FAVORITE_ID --starred true` (or `false`), `PATCH /v1/accounts/{account}/favorites/{id}` with `{"starred": true}` (scope `admin`) and the SDK's `setFavoriteStarred` add or take away a favorite's star. The list and each favorite gain `starred`, which is null while a favorite's details are pending or when its stored copy doesn't say. A star is changed in its own request, not together with tags. In the Rust crates, `wechat-protocol` adds `favorites_star`.

Thanks @teest114514 for the first version of the star request, in #1394.
