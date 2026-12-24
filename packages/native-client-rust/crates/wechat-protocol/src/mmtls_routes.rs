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
    crate::websearch::SEARCH_GUIDE_PATH,
    crate::websearch::PARDUS_SEARCH_PATH,
    crate::websearch::TOPSTORY_WEB_RECOMMEND_PATH,
    crate::websearch::WEB_SEARCH_CONFIG_PATH,
    crate::websearch::TOPSTORY_COLIKE_POST_PATH,
    crate::websearch::TOPSTORY_GET_COLIKE_BLOCK_LIST_PATH,
    crate::websearch::TOPSTORY_SET_COMMENT_PATH,
    crate::websearch::TOPSTORY_COLIKE_BLOCK_PATH,
    crate::websearch::TOPSTORY_POST_COMMENT_PATH,
    crate::websearch::SEARCH_WEB_QUERY_PATH,
    crate::websearch::TOPSTORY_CLOSE_RECOMMEND_PATH,
    crate::websearch::TOPSTORY_RECOMMEND_FLOW_PATH,
    crate::websearch::WEB_FINDER_SEARCH_PATH,
    crate::websearch::SEARCH_GET_TTS_INFO_PATH,
    crate::websearch::SEARCH_BAIKE_TTS_INFO_PATH,
    crate::websearch::SEARCH_BAIKE_TTS_PLAY_PATH,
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
    fn websearch_and_topstory_routes_are_allowed_only_exactly() {
        for path in [
            "/cgi-bin/mmsearch-bin/searchguide",
            "/cgi-bin/mmsearch-bin/pardussearch",
            "/cgi-bin/mmsearch-bin/mmwebrecommend",
            "/cgi-bin/mmsearch-bin/websearchconfig",
            "/cgi-bin/mmsearch-bin/colikepost",
            "/cgi-bin/mmsearch-bin/getcolikeblocklist",
            "/cgi-bin/mmsearch-bin/topstorypluginsetcomment",
            "/cgi-bin/mmsearch-bin/colikeblock",
            "/cgi-bin/mmsearch-bin/topstorypluginpostcomment",
            "/cgi-bin/mmsearch-bin/searchwebquery",
            "/cgi-bin/mmsearch-bin/usercloserecommend",
            "/cgi-bin/mmsearch-bin/searchrecommendflow",
            "/cgi-bin/mmsearch-bin/mmwebfindersearch",
            "/cgi-bin/mmsearch-bin/getttsinfo",
            "/cgi-bin/mmsearch-bin/searchbaike/baike_tts_info",
            "/cgi-bin/mmsearch-bin/searchbaike/baike_tts_play",
        ] {
            assert!(validate_short_route(path).is_ok(), "expected ok: {path}");
            assert!(validate_short_route(&format!("{path}?x=1")).is_err());
        }
        assert!(validate_short_route("/cgi-bin/mmsearch-bin/other").is_err());
        assert!(validate_short_route("/cgi-bin/mmsearch-bin/../x").is_err());
    }
}
