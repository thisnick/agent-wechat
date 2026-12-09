//! Where a Moments upload goes, chosen from a `getcdndns` reply as the
//! official Linux 4.1.13.26 client chooses it for business type 3:
//!
//! 1. the first rule of `CDNDnsRuleBuf` (field 5, the normal table, read
//!    with [`route_table`]) matching business type 3, the upload's app and
//!    file type, and operation 1 (upload);
//! 2. otherwise `AppDnsInfo` (field 4), whose built-in rule names business
//!    type 3 and sorts before `SnsDnsInfo`'s;
//! 3. otherwise `SnsDnsInfo` (field 3). There is no fallback to the chat group
//!    (field 2, `DnsInfo`).
//!
//! The rule table's entries carry their ports and location. The older groups
//! (fields 3 and 4) carry neither here: their ports are the official
//! defaults, 443 then 80, and their location and front ID read as 0.
use super::super::cdn_rules::{route_table, RouteQuery, MAX_BOOTSTRAP_BYTES};
use super::*;

/// Ports an older CDN group is reached on: the official defaults.
const DEFAULT_PORTS: [u16; 2] = [443, 80];
/// Business type of a Moments upload.
pub(super) const SNS_BIZ: u32 = 3;
/// Operation of an upload, as routing rules name it.
pub(super) const UPLOAD_OP: u32 = 1;

/// One route: the CDN entry, its ports and the rule that chose it, whose
/// business type, app type and operation a video's multiphase requests name.
#[derive(Clone)]
pub(super) struct SnsCdnRoute {
    pub(super) config: CdnConfig,
    pub(super) ports: Vec<u16>,
    pub(super) rule: RouteQuery,
    pub(super) source: RouteSource,
}

/// Which part of the `getcdndns` reply a route came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RouteSource {
    /// A `CDNDnsRuleBuf` rule, by its sequence.
    Rule(i32),
    /// `AppDnsInfo` (field 4).
    AppDnsInfo,
    /// `SnsDnsInfo` (field 3).
    SnsDnsInfo,
}

impl std::fmt::Display for SnsCdnRoute {
    /// Where the route came from and its addresses, without credentials.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.source {
            RouteSource::Rule(sequence) => write!(f, "rule {sequence}")?,
            RouteSource::AppDnsInfo => f.write_str("AppDnsInfo")?,
            RouteSource::SnsDnsInfo => f.write_str("SnsDnsInfo")?,
        }
        let ips: Vec<String> = self
            .config
            .server_ips
            .iter()
            .map(ToString::to_string)
            .collect();
        let ports: Vec<String> = self.ports.iter().map(ToString::to_string).collect();
        write!(f, " {} ports {}", ips.join(","), ports.join(","))
    }
}

impl SnsCdnRoute {
    /// An older group, matched by its built-in rule (business type 3, every
    /// app type, file type and operation).
    fn group(config: CdnConfig, source: RouteSource) -> Self {
        Self {
            config,
            ports: DEFAULT_PORTS.to_vec(),
            rule: RouteQuery {
                biz: SNS_BIZ,
                app: 0,
                file_type: 0,
                op: 0,
            },
            source,
        }
    }

    /// The route's location: province, city and ISP.
    pub(super) fn location(&self) -> (u32, u32, u32) {
        self.config
            .location
            .map_or((0, 0, 0), |l| (l.province, l.city, l.isp))
    }
}

/// The Moments upload routes of one `getcdndns` reply: one for photos, one
/// for videos. Read with [`decode_sns_cdn_routes`].
#[derive(Clone)]
pub struct SnsCdnRoutes {
    pub(super) photo: SnsCdnRoute,
    pub(super) video: SnsCdnRoute,
}

impl std::fmt::Debug for SnsCdnRoutes {
    /// Each route's source and addresses; credentials are left out.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "photo: {}; video: {}", self.photo, self.video)
    }
}

impl SnsCdnRoutes {
    pub(super) fn route(&self, kind: SnsUploadKind) -> &SnsCdnRoute {
        match kind {
            SnsUploadKind::Photo => &self.photo,
            SnsUploadKind::Video => &self.video,
        }
    }
}

/// Read the Moments upload routes of an authenticated `getcdndns` reply:
/// see the module comment for the order. The chat group (field 2) binds the
/// reply to `account`, and a rule table must carry its version and UIN.
pub fn decode_sns_cdn_routes(input: &[u8], account: &AccountState) -> Result<SnsCdnRoutes> {
    ensure!(
        input.len() <= MAX_BOOTSTRAP_BYTES,
        "CDN bootstrap too large"
    );
    let normal = decode_cdn_config(input, account)?;
    let response = p::decode(input)?;
    let group = |number| -> Result<Option<SnsCdnRoute>> {
        if p::optional(&response, number)?.is_none() {
            return Ok(None);
        }
        let source = if number == 4 {
            RouteSource::AppDnsInfo
        } else {
            RouteSource::SnsDnsInfo
        };
        let config = decode_cdn_group(input, account, number)?;
        Ok(Some(SnsCdnRoute::group(config, source)))
    };
    let fallback = match group(4)? {
        Some(app) => Some(app),
        None => group(3)?,
    };
    let identity = (normal.version, u32::try_from(normal.uin)?);
    let route = |app: u32, file_type: u32| -> Result<SnsCdnRoute> {
        let query = RouteQuery {
            biz: SNS_BIZ,
            app,
            file_type,
            op: UPLOAD_OP,
        };
        if p::optional(&response, 5)?.is_some() {
            if let Some(entry) = route_table(&response, 5, identity, account, query)? {
                let ports = if entry.ports.is_empty() {
                    DEFAULT_PORTS.to_vec()
                } else {
                    entry.ports
                };
                return Ok(SnsCdnRoute {
                    config: entry.config,
                    ports,
                    rule: entry.rule,
                    source: RouteSource::Rule(entry.sequence),
                });
            }
        }
        fallback.clone().context("No Moments CDN route")
    };
    Ok(SnsCdnRoutes {
        photo: route(SNS_PHOTO_APP_TYPE, SNS_PHOTO_FILE_TYPE)?,
        video: route(SNS_VIDEO_APP_TYPE, SNS_VIDEO_FILE_TYPE)?,
    })
}
