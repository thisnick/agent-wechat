//! One synthetic Mini Program for `wx miniprogram` and the API's Mini Program routes.
//!
//! The hub asks the upstream for the program, then downloads the package from the address
//! it gets. Here both come from this file, so the hub's own checks run without any network.
//! The name, addresses and code are made up.
use anyhow::{ensure, Error, Result};
use wechat_protocol::miniprogram::{
    MiniProgramDomains, MiniProgramInfo, MiniProgramPackageLink, MiniProgramRelease,
};
use wechat_protocol::{Service, ServiceRejected};

/// The only program the simulator knows. It refuses every other AppID.
pub(crate) const APP_ID: &str = "wx0123456789abcdef";
const VERSION: u32 = 7;
/// The host the package is downloaded from. Nothing serves a `.invalid` host.
pub(crate) const HOST: &str = "packages.simulator.invalid";
const PATH: &str = "/trail-map.wxapkg";
/// `app-config.json` and `pages/index.js`, laid out as in a real package.
const PACKAGE: &[u8] = b"\xbe\x00\x00\x00\x00\x00\x00\x00\x3b\x00\x00\x00\x21\xed\
\x00\x00\x00\x02\
\x00\x00\x00\x10/app-config.json\x00\x00\x00\x49\x00\x00\x00\x19\
\x00\x00\x00\x0f/pages/index.js\x00\x00\x00\x62\x00\x00\x00\x08\
{\"pages\":[\"pages/index\"]}Page({})";
/// `md5sum` of [`PACKAGE`].
const PACKAGE_MD5: &str = "65bc36ce3a0ad6574f3a2f560241b879";

pub(crate) fn info(app_id: &str) -> Result<MiniProgramInfo> {
    ensure!(app_id == APP_ID, refused());
    Ok(MiniProgramInfo {
        app_id: APP_ID.into(),
        username: "gh_0123456789ab@app".into(),
        name: "Trail Map".into(),
        description: "Walking routes near you.".into(),
        icon_url: Some("https://pictures.simulator.invalid/trail-map.png".into()),
        release: Some(MiniProgramRelease {
            version: VERSION,
            label: Some("1.2.0".into()),
            md5: PACKAGE_MD5.into(),
            size_bytes: u32::try_from(PACKAGE.len()).ok(),
            subpackages: Vec::new(),
        }),
        domains: MiniProgramDomains {
            request: vec!["https://trails.simulator.invalid".into()],
            ..MiniProgramDomains::default()
        },
    })
}

pub(crate) fn package_link(
    app_id: &str,
    version: u32,
    md5: &str,
) -> Result<MiniProgramPackageLink> {
    ensure!(
        app_id == APP_ID && version == VERSION && md5 == PACKAGE_MD5,
        refused()
    );
    Ok(MiniProgramPackageLink {
        url: format!("https://{HOST}{PATH}"),
    })
}

/// The package at the address [`package_link`] gives.
pub(crate) fn download(path: &str) -> Option<Vec<u8>> {
    (path == PATH).then(|| PACKAGE.to_vec())
}

fn refused() -> Error {
    Error::new(ServiceRejected {
        service: Service::MiniProgram,
        code: -1,
    })
}
