//! Which routes a short-link request may name. A route is checked before any
//! request bytes are built, so a malformed or unexpected path never reaches
//! the encrypted request.
use anyhow::Result;

/// A route rejected locally before any short-link request bytes are submitted.
#[derive(Debug)]
pub(crate) struct UnsupportedNativeRoute;
impl std::fmt::Display for UnsupportedNativeRoute {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Unsupported native route")
    }
}
impl std::error::Error for UnsupportedNativeRoute {}
/// Routes outside `/cgi-bin/micromsg-bin/` or with other characters, allowed
/// only by exact match: the call app-auth route, the two Mini Program lookups
/// under `/cgi-bin/mmbiz-bin/`, and the WeChat Pay red packet routes (receive,
/// open and detail) under `/cgi-bin/mmpay-bin/`.
const EXACT_SHORT_ROUTES: &[&str] = &[
    crate::miniprogram::INFO_PATH,
    crate::miniprogram::PACKAGE_LINK_PATH,
    "/cgi-bin/micromsg-bin/mm_ilink_cloud_app_auth",
    "/cgi-bin/mmpay-bin/receivewxhb",
    "/cgi-bin/mmpay-bin/openwxhb",
    "/cgi-bin/mmpay-bin/qrydetailwxhb",
    crate::ting::TING_DISCOVER_PATH,
    crate::ting::TING_AUDIO_DISCOVER_PATH,
    crate::ting::TING_TAG_DISCOVER_PATH,
    crate::ting::TING_MP_DISCOVER_PATH,
    crate::ting::TING_DISCOVER_ITEM_PATH,
    crate::ting::TING_USER_PAGE_PATH,
    crate::ting::TING_AUDIO_USER_PAGE_PATH,
    crate::ting::TING_CATEGORIES_PATH,
    crate::ting::TING_CATEGORY_LIST_PATH,
    crate::ting::TING_FEED_PATH,
    crate::ting::TING_CATEGORY_FEED_PATH,
    crate::ting::TING_FEED_ID_LIST_PATH,
    crate::ting::TING_FEED_MIXED_LIST_PATH,
    crate::ting::TING_LISTEN_ITEM_PATH,
    crate::ting::TING_PLAY_PATH,
    crate::ting::TING_TTS_PLAY_PATH,
    crate::ting::TING_TTS_INFO_PATH,
    crate::ting::TING_LYRIC_PATH,
    crate::ting::TING_SEARCH_PATH,
    crate::ting::TING_SEARCH_SUG_PATH,
    crate::ting::TING_LIKE_PATH,
    crate::ting::TING_STAR_PATH,
    crate::ting::TING_SUBSCRIBE_PATH,
    crate::ting::TING_ADD_TO_PLAYLIST_PATH,
    crate::ting::TING_AUDIO_MODIFY_FEED_LIST_PATH,
    crate::ting::TING_CREATE_ALBUM_PATH,
    crate::ting::TING_UPDATE_ALBUM_PATH,
    crate::ting::TING_COMMENT_POST_PATH,
    crate::ting::TING_COMMENT_INFO_PATH,
    crate::ting::TING_SYNC_PATH,
    crate::ting::TING_NEW_SYNC_PATH,
    crate::ting::TING_GET_USER_CONFIG_PATH,
    crate::ting::TING_REPLACE_USER_CONFIG_PATH,
    crate::ting::BIZ_LISTEN_AUDIO_INIT_PATH,
    crate::ting::BIZ_LISTEN_ASR_PATH,
];
pub(crate) fn validate_short_route(path: &str) -> Result<()> {
    let ordinary = path.starts_with("/cgi-bin/micromsg-bin/")
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'/' || b == b'-');
    if ordinary || EXACT_SHORT_ROUTES.contains(&path) {
        Ok(())
    } else {
        Err(UnsupportedNativeRoute.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_call_app_auth_route_does_not_admit_arbitrary_route_bytes() {
        assert!(validate_short_route("/cgi-bin/micromsg-bin/mm_ilink_cloud_app_auth").is_ok());
        assert!(validate_short_route("/cgi-bin/micromsg-bin/heartbeat").is_ok());
        assert!(validate_short_route("/cgi-bin/micromsg-bin/voipilinkack").is_ok());
        for bad in [
            "/cgi-bin/micromsg-bin/another_route",
            "/cgi-bin/micromsg-bin/mm_ilink_cloud_app_auth/extra",
            "/cgi-bin/micromsg-bin/mm_ilink_cloud_app_auth?x=1",
            "/cgi-bin/micromsg-bin/mm_ilink_cloud_app_auth#x",
            "/cgi-bin/micromsg-bin/mm_ilink_cloud_app_auth\r\nX: y",
            "/cgi-bin/micromsg-bin/mm_ilink_cloud_app_auth\0",
            "/cgi-bin/micromsg-bin/%2e%2e",
            "/cgi-bin/micromsg-bin/../x",
            "/cgi-bin/micromsg-bin/\\x",
            "/cgi-bin/micromsg-bin/音",
            "http://example.test/cgi-bin/micromsg-bin/heartbeat",
        ] {
            assert!(validate_short_route(bad)
                .unwrap_err()
                .is::<UnsupportedNativeRoute>());
        }
    }
    #[test]
    fn mini_program_lookup_routes_are_allowed_only_exactly() {
        for path in [
            "/cgi-bin/mmbiz-bin/wxaattr/wxaattrsync",
            "/cgi-bin/mmbiz-bin/wxaapp/getwxacdndownloadurl",
        ] {
            assert!(validate_short_route(path).is_ok());
            for suffix in ["2", "/", "/extra", "?x=1", "#x", "\0"] {
                assert!(validate_short_route(&format!("{path}{suffix}")).is_err());
            }
        }
        for bad in [
            "/cgi-bin/mmbiz-bin/",
            "/cgi-bin/mmbiz-bin/js-login",
            "/cgi-bin/mmbiz-bin/wxaattr/launchwxaapp",
            "/cgi-bin/mmbiz-bin/wxaapp/../js-login",
        ] {
            assert!(validate_short_route(bad).is_err());
        }
    }
    #[test]
    fn red_packet_routes_are_allowed_only_exactly() {
        for path in [
            "/cgi-bin/mmpay-bin/receivewxhb",
            "/cgi-bin/mmpay-bin/openwxhb",
            "/cgi-bin/mmpay-bin/qrydetailwxhb",
        ] {
            assert!(validate_short_route(path).is_ok());
            for suffix in ["2", "/", "/extra", "?x=1", "#x", "\0"] {
                assert!(validate_short_route(&format!("{path}{suffix}"))
                    .unwrap_err()
                    .is::<UnsupportedNativeRoute>());
            }
        }
        for bad in [
            "/cgi-bin/mmpay-bin/",
            "/cgi-bin/mmpay-bin/other",
            "/cgi-bin/mmpay-bin/Openwxhb",
            "/cgi-bin/mmpay-bin//openwxhb",
            "/cgi-bin/mmpay-bin/../x",
            "/cgi-bin/mmpay-bin/receivewxhb/../openwxhb",
        ] {
            assert!(validate_short_route(bad)
                .unwrap_err()
                .is::<UnsupportedNativeRoute>());
        }
    }
    #[test]
    fn ting_and_biz_listen_routes_are_allowed_only_exactly() {
        for path in [
            "/cgi-bin/mmlistenappsvr/discover",
            "/cgi-bin/mmlistenappsvr/listenaudiodiscover",
            "/cgi-bin/mmlistenappsvr/listentagdiscover",
            "/cgi-bin/mmlistenappsvr/listenmpdiscover",
            "/cgi-bin/mmlistenappsvr/listendiscoveritem",
            "/cgi-bin/mmlistenappsvr/listenuserpage",
            "/cgi-bin/mmlistenappsvr/listenaudiouserpage",
            "/cgi-bin/mmlistenappsvr/listencategories",
            "/cgi-bin/mmlistenappsvr/listencategorylist",
            "/cgi-bin/mmlistenappsvr/listenfeed",
            "/cgi-bin/mmlistenappsvr/listencategoryfeed",
            "/cgi-bin/mmlistenappsvr/listenfeedidlist",
            "/cgi-bin/mmlistenappsvr/listenfeedmixedlist",
            "/cgi-bin/mmlistenappsvr/listenitem",
            "/cgi-bin/mmlistenappsvr/listenplay",
            "/cgi-bin/mmlistenappsvr/listenaudiottsplay",
            "/cgi-bin/mmlistenappsvr/listenaudiogetttsinfo",
            "/cgi-bin/mmlistenappsvr/listengetlyric",
            "/cgi-bin/mmlistenappsvr/listensearch",
            "/cgi-bin/mmlistenappsvr/listensearchsug",
            "/cgi-bin/mmlistenappsvr/like",
            "/cgi-bin/mmlistenappsvr/listenstar",
            "/cgi-bin/mmlistenappsvr/listensubscribe",
            "/cgi-bin/mmlistenappsvr/listenaddtoplaylist",
            "/cgi-bin/mmlistenappsvr/listenaudiomodifyfeedlist",
            "/cgi-bin/mmlistenappsvr/createalbum",
            "/cgi-bin/mmlistenappsvr/updatealbum",
            "/cgi-bin/mmlistenappsvr/listencomment",
            "/cgi-bin/mmlistenappsvr/listencommentinfo",
            "/cgi-bin/mmlistenappsvr/listensync",
            "/cgi-bin/mmlistenappsvr/listennewsync",
            "/cgi-bin/mmlistenappsvr/listengetuserconfig",
            "/cgi-bin/mmlistenappsvr/listenreplaceuserconfig",
            "/cgi-bin/mmbizlistenappsvr/bizlistenaudioinit",
            "/cgi-bin/mmbizlistenappsvr/bizlistengetasrparagraph",
        ] {
            assert!(validate_short_route(path).is_ok(), "expected ok: {path}");
            assert!(validate_short_route(&format!("{path}?x=1")).is_err());
        }
        assert!(validate_short_route("/cgi-bin/mmlistenappsvr/other").is_err());
        assert!(validate_short_route("/cgi-bin/mmbizlistenappsvr/other").is_err());
    }
}
