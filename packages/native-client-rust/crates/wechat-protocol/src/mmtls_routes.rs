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
/// and autofill/card-pack routes under `/cgi-bin/mmbiz-bin/`, and the WeChat
/// Pay routes under `/cgi-bin/mmpay-bin/`.
const EXACT_SHORT_ROUTES: &[&str] = &[
    crate::miniprogram::INFO_PATH,
    crate::miniprogram::PACKAGE_LINK_PATH,
    "/cgi-bin/micromsg-bin/mm_ilink_cloud_app_auth",
    "/cgi-bin/mmpay-bin/receivewxhb",
    "/cgi-bin/mmpay-bin/openwxhb",
    "/cgi-bin/mmpay-bin/qrydetailwxhb",
    "/cgi-bin/mmpay-bin/newaaquerydetail",
    "/cgi-bin/mmbiz-bin/wxaapp/autofill/getinfo",
    "/cgi-bin/mmbiz-bin/wxaapp/autofill/saveinfo",
    "/cgi-bin/mmbiz-bin/wxaapp/autofill/deleteinfo",
    "/cgi-bin/mmbiz-bin/card/getcardshomepage",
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
    fn payments_aa_autofill_and_card_routes_are_allowed_only_exactly() {
        for path in [
            "/cgi-bin/mmpay-bin/newaaquerydetail",
            "/cgi-bin/mmbiz-bin/wxaapp/autofill/getinfo",
            "/cgi-bin/mmbiz-bin/wxaapp/autofill/saveinfo",
            "/cgi-bin/mmbiz-bin/wxaapp/autofill/deleteinfo",
            "/cgi-bin/mmbiz-bin/card/getcardshomepage",
        ] {
            assert!(validate_short_route(path).is_ok(), "should allow {path}");
            for suffix in ["2", "/", "/extra", "?x=1", "#x", "\0"] {
                assert!(validate_short_route(&format!("{path}{suffix}"))
                    .unwrap_err()
                    .is::<UnsupportedNativeRoute>());
            }
        }
        for bad in [
            "/cgi-bin/mmbiz-bin/wxaapp/autofill/other",
            "/cgi-bin/mmbiz-bin/card/other",
            "/cgi-bin/mmsupport-bin/showredpacket",
        ] {
            assert!(validate_short_route(bad)
                .unwrap_err()
                .is::<UnsupportedNativeRoute>());
        }
    }
}
