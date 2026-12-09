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
//! The rule table's entries carry their TCP ports, location, front ID and
//! whether they offer TLS or QUIC. The older groups (fields 3 and 4) carry
//! their TCP ports (the first `FrontIPPortList` entry, field 12) and nothing
//! else the official client reads: their location and front ID are 0, and the
//! official client treats them as offering TLS. A route without ports uses
//! the official defaults, 443 then 80.
use super::super::cdn_rules::{ints, route_table, RouteQuery, MAX_BOOTSTRAP_BYTES};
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
    /// The entry offers TLS, which the official client then uses on 443.
    pub(super) tls: bool,
    /// The entry offers QUIC, which the official client tries first.
    pub(super) quic: bool,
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
        write!(
            f,
            " {} ports {} tls {} quic {}",
            ips.join(","),
            ports.join(","),
            u8::from(self.tls),
            u8::from(self.quic)
        )
    }
}

impl SnsCdnRoute {
    /// An older group, matched by its built-in rule (business type 3, every
    /// app type, file type and operation).
    fn group(config: CdnConfig, ports: Vec<u16>, source: RouteSource) -> Self {
        Self {
            config,
            ports,
            rule: RouteQuery {
                biz: SNS_BIZ,
                app: 0,
                file_type: 0,
                op: 0,
            },
            source,
            // The official client's conversion of an older group sets both
            // TLS flags.
            tls: true,
            quic: false,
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
    /// The download routes of a video and of a video post's thumbnail
    /// (operation 2), when `getcdndns` has one.
    pub(super) video_download: Option<SnsCdnRoute>,
    pub(super) thumb_download: Option<SnsCdnRoute>,
}

impl std::fmt::Debug for SnsCdnRoutes {
    /// Each route's source and addresses; credentials are left out.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "photo: {}; video: {}", self.photo, self.video)?;
        for (name, route) in [
            ("video download", &self.video_download),
            ("thumbnail download", &self.thumb_download),
        ] {
            if let Some(route) = route {
                write!(f, "; {name}: {route}")?;
            }
        }
        Ok(())
    }
}

impl SnsCdnRoutes {
    pub(super) fn route(&self, kind: SnsUploadKind) -> &SnsCdnRoute {
        match kind {
            SnsUploadKind::Photo => &self.photo,
            SnsUploadKind::Video => &self.video,
        }
    }

    /// The download route for `target`, when there is one.
    pub(super) fn download(&self, target: SnsDownloadTarget) -> Option<&SnsCdnRoute> {
        match target {
            SnsDownloadTarget::Video => self.video_download.as_ref(),
            SnsDownloadTarget::VideoThumb => self.thumb_download.as_ref(),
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
        let ports = group_ports(&p::decode(p::data(&response, number)?)?)?;
        Ok(Some(SnsCdnRoute::group(config, ports, source)))
    };
    // Read only when no rule matches. AppDnsInfo sorts first; one that
    // can't be used (empty or incomplete) is passed over for SnsDnsInfo, as
    // the official client passes over a rule whose entry it can't use.
    let fallback = || -> Result<SnsCdnRoute> {
        if let Ok(Some(app)) = group(4) {
            return Ok(app);
        }
        group(3)?.context("No Moments CDN route")
    };
    let identity = (normal.version, u32::try_from(normal.uin)?);
    let route = |app: u32, file_type: u32, op: u32| -> Result<SnsCdnRoute> {
        let query = RouteQuery {
            biz: SNS_BIZ,
            app,
            file_type,
            op,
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
                    tls: entry.tls,
                    quic: entry.quic,
                });
            }
        }
        fallback()
    };
    // Downloads look up the same table with operation 2; without a route
    // the official client downloads from the address's own host.
    let download =
        |target: SnsDownloadTarget| route(target.app(), target.file_type(), DOWNLOAD_OP).ok();
    Ok(SnsCdnRoutes {
        photo: route(SNS_PHOTO_APP_TYPE, SNS_PHOTO_FILE_TYPE, UPLOAD_OP)?,
        video: route(SNS_VIDEO_APP_TYPE, SNS_VIDEO_FILE_TYPE, UPLOAD_OP)?,
        video_download: download(SnsDownloadTarget::Video),
        thumb_download: download(SnsDownloadTarget::VideoThumb),
    })
}

/// An older group's TCP ports: the ports of its first `FrontIPPortList`
/// entry (field 12, `CDNDnsPortInfo` field 2), up to five nonzero ones, or the
/// official defaults when it lists none.
fn group_ports(group: &[p::Field]) -> Result<Vec<u16>> {
    let Some(first) = group.iter().find(|f| f.number == 12) else {
        return Ok(DEFAULT_PORTS.to_vec());
    };
    let p::Value::Bytes(raw) = &first.value else {
        bail!("Invalid CDN port list");
    };
    let mut ports = Vec::new();
    for value in ints(&p::decode(raw)?, 2)? {
        ensure!(value <= 65535, "Invalid CDN port");
        if value != 0 && ports.len() < 5 {
            ports.push(value as u16);
        }
    }
    Ok(if ports.is_empty() {
        DEFAULT_PORTS.to_vec()
    } else {
        ports
    })
}
