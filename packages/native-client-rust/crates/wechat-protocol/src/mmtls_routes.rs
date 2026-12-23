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
/// only by exact match: the call app-auth route, WeChat Pay red packet routes,
/// and Mini Program / search routes under `/cgi-bin/mmbiz-bin/` and
/// `/cgi-bin/mmsearch-bin/`.
const EXACT_SHORT_ROUTES: &[&str] = &[
    "/cgi-bin/micromsg-bin/mm_ilink_cloud_app_auth",
    "/cgi-bin/mmpay-bin/receivewxhb",
    "/cgi-bin/mmpay-bin/openwxhb",
    "/cgi-bin/mmpay-bin/qrydetailwxhb",
    "/cgi-bin/mmbiz-bin/wxaattr/wxaattrsync",
    "/cgi-bin/mmbiz-bin/wxaattr/launchwxaapp",
    "/cgi-bin/mmbiz-bin/wxaapp/batchgetwxadownloadurl",
    "/cgi-bin/mmbiz-bin/wxaapp/getwxacdndownloadurl",
    "/cgi-bin/mmbiz-bin/js-login",
    "/cgi-bin/mmbiz-bin/js-authorize",
    "/cgi-bin/mmbiz-bin/js-authorize-confirm",
    "/cgi-bin/mmbiz-bin/wxaapp_getauthinfo",
    "/cgi-bin/mmbiz-bin/js-operatewxdata",
    "/cgi-bin/mmbiz-bin/js-getuserwxphone",
    "/cgi-bin/mmbiz-bin/js-refreshsession",
    "/cgi-bin/mmbiz-bin/wxaapp/getwxausagerecord",
    "/cgi-bin/mmbiz-bin/wxaapp/updatewxausagerecord",
    "/cgi-bin/mmbiz-bin/wxaattr/batchwxaattrsync",
    "/cgi-bin/mmbiz-bin/wxaapp/wxaapp_checkshortlink",
    "/cgi-bin/mmbiz-bin/jsapi-preverify",
    "/cgi-bin/mmbiz-bin/wxabusiness/getruntimesession",
    "/cgi-bin/mmbiz-bin/wxabusiness/launchbizwxaapp",
    "/cgi-bin/mmsearch-bin/mmpcwebsearch",
    "/cgi-bin/mmsearch-bin/searchsuggestion",
    "/cgi-bin/mmsearch-bin/accountwebsearch",
    "/cgi-bin/mmsearch-bin/accountweappsugsearch",
    "/cgi-bin/mmsearch-bin/weappsugsearch",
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
    fn miniprogram_and_search_routes_are_allowed_only_exactly() {
        let allowed = [
            "/cgi-bin/mmbiz-bin/wxaattr/wxaattrsync",
            "/cgi-bin/mmbiz-bin/wxaattr/launchwxaapp",
            "/cgi-bin/mmbiz-bin/wxaapp/batchgetwxadownloadurl",
            "/cgi-bin/mmbiz-bin/wxaapp/getwxacdndownloadurl",
            "/cgi-bin/mmbiz-bin/js-login",
            "/cgi-bin/mmbiz-bin/js-authorize",
            "/cgi-bin/mmbiz-bin/js-authorize-confirm",
            "/cgi-bin/mmbiz-bin/wxaapp_getauthinfo",
            "/cgi-bin/mmbiz-bin/js-operatewxdata",
            "/cgi-bin/mmbiz-bin/js-getuserwxphone",
            "/cgi-bin/mmbiz-bin/js-refreshsession",
            "/cgi-bin/mmbiz-bin/wxaapp/getwxausagerecord",
            "/cgi-bin/mmbiz-bin/wxaapp/updatewxausagerecord",
            "/cgi-bin/mmbiz-bin/wxaattr/batchwxaattrsync",
            "/cgi-bin/mmbiz-bin/wxaapp/wxaapp_checkshortlink",
            "/cgi-bin/mmbiz-bin/jsapi-preverify",
            "/cgi-bin/mmbiz-bin/wxabusiness/getruntimesession",
            "/cgi-bin/mmbiz-bin/wxabusiness/launchbizwxaapp",
            "/cgi-bin/mmsearch-bin/mmpcwebsearch",
            "/cgi-bin/mmsearch-bin/searchsuggestion",
            "/cgi-bin/mmsearch-bin/accountwebsearch",
            "/cgi-bin/mmsearch-bin/accountweappsugsearch",
            "/cgi-bin/mmsearch-bin/weappsugsearch",
            "/cgi-bin/micromsg-bin/h5auth",
            "/cgi-bin/micromsg-bin/transfer/h5exttransfer",
        ];
        for path in allowed {
            assert!(validate_short_route(path).is_ok(), "should allow {path}");
            for suffix in ["2", "/", "/extra", "?x=1", "#x", "\0"] {
                if !path.starts_with("/cgi-bin/micromsg-bin/")
                    || matches!(suffix, "?x=1" | "#x" | "\0")
                {
                    assert!(
                        validate_short_route(&format!("{path}{suffix}"))
                            .unwrap_err()
                            .is::<UnsupportedNativeRoute>(),
                        "should reject {path}{suffix}"
                    );
                }
            }
        }
        for bad in [
            "/cgi-bin/mmbiz-bin/unknown",
            "/cgi-bin/mmbiz-bin/js-login/../js-authorize",
            "/cgi-bin/mmsearch-bin/unknown",
            "/cgi-bin/mmsearch-bin/Weappsugsearch",
        ] {
            assert!(validate_short_route(bad)
                .unwrap_err()
                .is::<UnsupportedNativeRoute>());
        }
    }
}
