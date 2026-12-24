//! Looking up a Mini Program against a stand-in for WeChat and for the package host. All
//! addresses, names and packages are synthetic.
use super::*;
use crate::runtime::sync_projection::encrypted_roundtrip::state;
use crate::upstream::{Upstream, UpstreamKind};
use std::sync::Mutex;
use wechat_protocol::miniprogram::{
    MiniProgramDomains as Domains, MiniProgramPackageLink, MiniProgramRelease as Release,
    MiniProgramSubpackage as Subpackage,
};
use wechat_protocol::transport::{HttpResponse, HttpTransport, TransportFuture};
use wechat_protocol::{Service, ServiceRejected};
use wechat_store::Store;

const APP: &str = "wx0123456789abcdef";
const LINK: &str = "https://packages.invalid/a.wxapkg?sig=signed-secret";
/// One file, `/a.js` holding `1`, written out by hand from the package format.
const PACKAGE: &[u8] = b"\xbe\0\0\0\0\0\0\0\x15\0\0\0\x01\xed\0\0\0\x01\
\0\0\0\x05/a.js\0\0\0\x23\0\0\0\x011";

/// What the stand-in answers.
struct Program {
    release: Option<Release>,
    link: String,
    /// What the package host answers with, or `None` for a file over the size limit.
    status: Option<u16>,
    package: Vec<u8>,
    refusal: Option<anyhow::Error>,
    asked: Mutex<Vec<(u32, String)>>,
    fetched: Mutex<Vec<HttpRequest>>,
}

impl Program {
    fn serving(package: &[u8]) -> Self {
        Self {
            release: Some(Release {
                version: 7,
                label: Some("1.2".into()),
                md5: format!("{:x}", Md5::digest(package)),
                size_bytes: Some(package.len() as u32),
                subpackages: vec![Subpackage {
                    root: "/extra/".into(),
                    md5: None,
                    size_bytes: Some(5),
                    independent: true,
                }],
            }),
            link: LINK.into(),
            status: Some(200),
            package: package.to_vec(),
            refusal: None,
            asked: Mutex::default(),
            fetched: Mutex::default(),
        }
    }
}

struct Account(Arc<Program>);

impl HttpTransport for Account {
    fn send<'a>(&'a self, request: HttpRequest) -> TransportFuture<'a, Result<HttpResponse>> {
        Box::pin(async move {
            self.0.fetched.lock().unwrap().push(request);
            Ok(HttpResponse {
                status: self.0.status.ok_or(TransportError::ResponseTooLarge)?,
                headers: Vec::new(),
                body: self.0.package.clone(),
            })
        })
    }
}

impl Upstream for Account {
    fn kind(&self) -> UpstreamKind {
        UpstreamKind::Native
    }
    fn public_media_http(&self) -> Option<Arc<dyn HttpTransport>> {
        Some(Arc::new(Account(self.0.clone())))
    }
    fn mini_program_info(&self, _: &mut AccountState, app_id: &str) -> Result<MiniProgramInfo> {
        if let Some(refusal) = &self.0.refusal {
            return Err(match ServiceRejected::find(refusal) {
                Some(rejected) => (*rejected).into(),
                None => MiniProgramReplyInvalid.into(),
            });
        }
        Ok(MiniProgramInfo {
            app_id: app_id.into(),
            username: "gh_0@app".into(),
            name: "Demo".into(),
            description: String::new(),
            icon_url: None,
            release: self.0.release.clone(),
            domains: Domains::default(),
        })
    }
    fn mini_program_package_link(
        &self,
        _: &mut AccountState,
        app_id: &str,
        version: u32,
        md5: &str,
    ) -> Result<MiniProgramPackageLink> {
        assert_eq!(app_id, APP);
        self.0.asked.lock().unwrap().push((version, md5.into()));
        Ok(MiniProgramPackageLink {
            url: self.0.link.clone(),
        })
    }
}

fn fixture(program: Program) -> (tempfile::TempDir, Arc<Core>, Arc<Program>) {
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let mut core = Core::new(store, None).unwrap();
    core.test_managed_profile("one", &state()).unwrap();
    let program = Arc::new(program);
    let shared = Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared).unwrap();
    shared.upstream = Arc::new(Account(program.clone()));
    (temporary, core, program)
}

async fn package_error(program: Program) -> (anyhow::Error, Arc<Program>) {
    let (_temporary, core, program) = fixture(program);
    let error = core
        .mini_program_package("one", APP, 7, "whole")
        .await
        .err()
        .expect("the package is refused");
    (error, program)
}

#[tokio::test(flavor = "multi_thread")]
async fn information_is_read_and_absent_fields_are_left_out() {
    let (_temporary, core, _) = fixture(Program::serving(PACKAGE));
    let info = serde_json::to_value(core.mini_program("one", APP).await.unwrap()).unwrap();
    assert_eq!(
        info,
        serde_json::json!({
            "appId": APP,
            "username": "gh_0@app",
            "name": "Demo",
            "description": "",
            "release": {
                "version": 7,
                "label": "1.2",
                "md5": format!("{:x}", Md5::digest(PACKAGE)),
                "sizeBytes": 36,
                "subpackages": [{"root": "/extra/", "sizeBytes": 5, "independent": true}],
            },
            "domains": {"request": [], "webSocket": [], "upload": [], "download": [], "webView": []},
        })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_package_is_downloaded_with_the_released_checksum() {
    let (_temporary, core, program) = fixture(Program::serving(PACKAGE));
    let package = core
        .mini_program_package("one", APP, 7, "whole")
        .await
        .unwrap();
    assert_eq!(package.bytes, PACKAGE);
    assert_eq!(
        *program.asked.lock().unwrap(),
        [(7, format!("{:x}", Md5::digest(PACKAGE)))]
    );
    let fetched = program.fetched.lock().unwrap();
    assert_eq!(fetched.len(), 1);
    assert_eq!(fetched[0].url.as_str(), LINK);
    assert_eq!(fetched[0].max_response_bytes, MAX_PACKAGE_BYTES);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_package_with_a_name_that_cannot_be_unpacked_is_still_handed_over() {
    let mut package = PACKAGE.to_vec();
    package[23] = b'\\';
    assert!(wechat_miniprogram::Archive::open(APP, package.clone()).is_err());
    let (_temporary, core, _) = fixture(Program::serving(&package));
    let handed_over = core.mini_program_package("one", APP, 7, "whole").await;
    assert_eq!(handed_over.unwrap().bytes, package);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_that_cannot_be_met_downloads_nothing() {
    let (_temporary, core, program) = fixture(Program::serving(PACKAGE));
    for (app, version, package, code) in [
        (
            "wx../../../secret",
            7,
            "whole",
            codes::INVALID_MINI_PROGRAM_APP,
        ),
        (APP, 6, "whole", codes::MINI_PROGRAM_PACKAGE_CHANGED),
        (APP, 7, "extra", codes::MINI_PROGRAM_PACKAGE_UNAVAILABLE),
    ] {
        let error = core
            .mini_program_package("one", app, version, package)
            .await
            .err()
            .unwrap();
        assert!(code.is(&error), "{error:#}");
    }
    assert!(program.asked.lock().unwrap().is_empty());

    let mut unreleased = Program::serving(PACKAGE);
    unreleased.release = None;
    let (error, _) = package_error(unreleased).await;
    assert!(codes::MINI_PROGRAM_PACKAGE_UNAVAILABLE.is(&error));

    let mut large = Program::serving(PACKAGE);
    large.release.as_mut().unwrap().size_bytes = Some(MAX_PACKAGE_BYTES as u32 + 1);
    let (error, program) = package_error(large).await;
    assert!(codes::MINI_PROGRAM_PACKAGE_TOO_LARGE.is(&error));
    assert!(program.asked.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn only_https_addresses_are_fetched() {
    for link in [
        "http://packages.invalid/a",
        "https://packages.invalid:8443/a",
        "https://user@packages.invalid/a",
        "https://user:pass@packages.invalid/a",
        "file:///etc/passwd",
        "not an address",
    ] {
        let mut program = Program::serving(PACKAGE);
        program.link = link.into();
        let (error, program) = package_error(program).await;
        assert!(codes::MINI_PROGRAM_DOWNLOAD_FAILED.is(&error), "{link}");
        assert!(program.fetched.lock().unwrap().is_empty(), "{link}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_changed_or_unreadable_file_is_refused_without_its_address() {
    let mut redirected = Program::serving(PACKAGE);
    redirected.status = Some(302);
    let mut unsized_and_large = Program::serving(PACKAGE);
    unsized_and_large.release.as_mut().unwrap().size_bytes = None;
    unsized_and_large.status = None;
    let mut changed = Program::serving(PACKAGE);
    changed.package.push(0);
    for (program, code) in [
        (redirected, codes::MINI_PROGRAM_DOWNLOAD_FAILED),
        (unsized_and_large, codes::MINI_PROGRAM_PACKAGE_TOO_LARGE),
        (changed, codes::MINI_PROGRAM_PACKAGE_INVALID),
        // The checksum matches, but the file isn't a package.
        (
            Program::serving(b"<html>not a package</html>"),
            codes::MINI_PROGRAM_PACKAGE_INVALID,
        ),
    ] {
        let (error, _) = package_error(program).await;
        assert!(code.is(&error), "{error:#}");
        assert!(!format!("{error:?}").contains("signed-secret"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_wechats_answer_about_the_program_is_reported_as_a_refusal() {
    let rejected = |service, code| anyhow::Error::new(ServiceRejected { service, code });
    for (refusal, refused) in [
        (rejected(Service::MiniProgram, -3), true),
        (MiniProgramReplyInvalid.into(), true),
        (rejected(Service::MiniProgram, -13), false),
        (rejected(Service::MiniProgramPackage, -13), true),
        (rejected(Service::Moments, -5), false),
    ] {
        let mut program = Program::serving(PACKAGE);
        program.refusal = Some(refusal);
        let (_temporary, core, _) = fixture(program);
        let error = core.mini_program("one", APP).await.unwrap_err();
        assert_eq!(
            codes::MINI_PROGRAM_REJECTED.is(&error),
            refused,
            "{error:#}"
        );
    }
}
