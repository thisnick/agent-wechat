//! Admission for the verified basic routings for a small HTML note.
//! This is separate from routing and packet profiles for chat attachments.
use crate::{media, protobuf as p, AccountState};
use anyhow::{ensure, Result};
use std::{collections::BTreeMap, net::Ipv4Addr};

const MAX_BOOTSTRAP: usize = 512 * 1024;
const MAX_TABLE: usize = 256 * 1024;
const UPLOAD: [u32; 4] = [2, 10, 10001, 1];
const VIDEO_UPLOAD: [u32; 4] = [2, 10, 10002, 1];
const DOWNLOAD: [u32; 4] = [2, 10, 10001, 2];
const VIDEO_DOWNLOAD: [u32; 4] = [2, 10, 10002, 2];
const SIGHT_DOWNLOAD: [u32; 4] = [2, 10, 6, 2];
const DEFAULT_TLS_NAME: &str = "wxapp.tc.qq.com";
// Built-in certificate name policy of the desktop CDN transport. These
// are service namespaces, not an allowlist for DNS lookups or new peers.
const ALLOWED_TLS_SUFFIXES: &[&str] = &[
    "cdn.weixin.qq.com",
    "cdn.wechat.com",
    DEFAULT_TLS_NAME,
    "cmmsns.qpic.cn",
];

/// Redacted stage of the existing authenticated HTML upload-route decoder.
/// Carries no selectors, endpoints, identities, or credentials.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FavoriteHtmlRouteCheck {
    /// Route passed all validation checks.
    Admitted,
    /// Bootstrap response validation failed.
    Bootstrap,
    /// Safe CDN group lookup failed.
    SafeGroup,
    /// CDN route table parsing failed.
    RouteTables,
    /// CDN route table was not provided.
    RouteTableNotProvided,
    /// CDN route table binding mismatch.
    RouteTableBinding,
    /// Unsupported CDN route table extension with field code.
    RouteTableExtension(u32),
    /// CDN route table address report check failed.
    RouteTableAddressReport,
    /// Inherited dial policy rejected with code.
    InheritedDialPolicy(u32),
    /// Rule selection failed.
    RuleSelection,
    /// TLS name records missing or invalid.
    TlsNameRecords,
    /// TLS name not approved by policy.
    TlsNameNotApproved,
    /// TLS front endpoint check failed.
    TlsFront,
    /// Unsupported front extension with field code.
    FrontExtension(u32),
    /// Invalid front address with code.
    FrontAddress(u32),
    /// Front identity check failed.
    FrontIdentity,
    /// Front credential check failed.
    FrontCredential,
    /// Front connection policy check failed.
    FrontConnection,
}

impl FavoriteHtmlRouteCheck {
    /// Static snake_case label for this route check outcome.
    pub fn label(self) -> &'static str {
        match self {
            Self::Admitted => "admitted",
            Self::Bootstrap => "bootstrap",
            Self::SafeGroup => "safe_group",
            Self::RouteTables => "route_tables",
            Self::RouteTableNotProvided => "route_table_not_provided",
            Self::RouteTableBinding => "route_table_binding",
            Self::RouteTableExtension(_) => "route_table_extension",
            Self::RouteTableAddressReport => "route_table_address_report",
            Self::InheritedDialPolicy(_) => "inherited_dial_policy",
            Self::RuleSelection => "rule_selection",
            Self::TlsNameRecords => "tls_name_records",
            Self::TlsNameNotApproved => "tls_name_not_approved",
            Self::TlsFront => "tls_front",
            Self::FrontExtension(_) => "front_extension",
            Self::FrontAddress(_) => "front_address",
            Self::FrontIdentity => "front_identity",
            Self::FrontCredential => "front_credential",
            Self::FrontConnection => "front_connection",
        }
    }

    /// Schema tag of a rejected extension, not the field's contents.
    pub fn rejected_field(self) -> Option<u32> {
        match self {
            Self::RouteTableExtension(field) | Self::InheritedDialPolicy(field) => Some(field),
            Self::FrontExtension(field) | Self::FrontAddress(field) => Some(field),
            Self::TlsFront => Some(21),
            Self::FrontIdentity => Some(2),
            Self::FrontCredential => Some(8),
            Self::TlsNameRecords | Self::TlsNameNotApproved => Some(18),
            _ => None,
        }
    }
}

/// Authenticated safe-route configuration for the basic HTML packet family.
/// A successfully decoded route is not authorization to upload or evidence of
/// a completed safe handshake. No ordinary or plaintext fallback is produced.
pub struct FavoriteSafeRoute {
    config: media::CdnConfig,
    predicates: [u32; 4],
    filetype: u32,
    tls_name: String,
}

/// Account-bound safe TLS HTTP Pipeline route for an original Favorite read.
/// A download may not consume an upload or ordinary CDN route.
pub struct FavoriteReadRoute {
    config: media::CdnConfig,
    predicates: [u32; 4],
    filetype: u32,
    tls_name: String,
}

impl FavoriteSafeRoute {
    /// Current account-bound safe CDN identity and authenticated TLS front
    /// addresses. Keep this object in the native transport, not application UI.
    pub fn config(&self) -> &media::CdnConfig {
        &self.config
    }

    /// Exact selector fields of the matching signed-priority rule. A zero is
    /// the server's wildcard, not a locally substituted selector.
    pub fn matched_predicates(&self) -> [u32; 4] {
        self.predicates
    }

    /// Exact storage file type selected for this safe upload.
    pub fn filetype(&self) -> u32 {
        self.filetype
    }

    /// Name for TLS certificate verification only; never a DNS dial target.
    pub fn tls_name(&self) -> &str {
        &self.tls_name
    }
}

impl FavoriteReadRoute {
    /// TLS front and selected credential for a Favorite original read only.
    pub fn config(&self) -> &media::CdnConfig {
        &self.config
    }

    /// Exact selector fields of the selected safe download rule.
    pub fn matched_predicates(&self) -> [u32; 4] {
        self.predicates
    }

    /// Exact proved file type for this read, not the rule's wildcard.
    pub fn filetype(&self) -> u32 {
        self.filetype
    }

    /// Name for TLS certificate verification only; never a DNS dial target.
    pub fn tls_name(&self) -> &str {
        &self.tls_name
    }
}

pub(crate) fn inspect_upload(
    raw: &[u8],
    account: &AccountState,
    video: bool,
) -> FavoriteHtmlRouteCheck {
    let mut stage = FavoriteHtmlRouteCheck::Bootstrap;
    if decode_upload_tracked(raw, account, video, &mut stage).is_ok() {
        FavoriteHtmlRouteCheck::Admitted
    } else {
        stage
    }
}

pub(crate) fn decode_upload(
    raw: &[u8],
    account: &AccountState,
    video: bool,
) -> Result<FavoriteSafeRoute> {
    decode_upload_tracked(raw, account, video, &mut FavoriteHtmlRouteCheck::Bootstrap)
}

fn decode_upload_tracked(
    raw: &[u8],
    account: &AccountState,
    video: bool,
    stage: &mut FavoriteHtmlRouteCheck,
) -> Result<FavoriteSafeRoute> {
    // Zero is the SDK's match-any file type in a returned rule. Route the
    // *video* request independently; never send its payload as generic HTML.
    let expected = if video { VIDEO_UPLOAD } else { UPLOAD };
    let (config, predicates, tls_name) = decode_for_tracked(raw, account, expected, stage)?;
    Ok(FavoriteSafeRoute {
        config,
        predicates,
        filetype: expected[2],
        tls_name,
    })
}

#[cfg(test)]
pub(crate) fn packet_test_route(filetype: u32, version: u32) -> FavoriteSafeRoute {
    FavoriteSafeRoute {
        predicates: [2, 10, filetype, 1],
        filetype,
        tls_name: DEFAULT_TLS_NAME.to_owned(),
        config: media::CdnConfig {
            version,
            uin: 7,
            client_version: 11,
            client_os_type: "fixture".into(),
            auth_key: b"synthetic".to_vec(),
            front_id: 1,
            server_ips: vec![Ipv4Addr::new(1, 1, 1, 1), Ipv4Addr::new(8, 8, 8, 8)],
            location: Some(media::CdnLocation {
                province: 0,
                city: 0,
                isp: 0,
            }),
        },
    }
}

pub(crate) fn decode_read(
    raw: &[u8],
    account: &AccountState,
    video: bool,
) -> Result<FavoriteReadRoute> {
    let selector = if video { VIDEO_DOWNLOAD } else { DOWNLOAD };
    let (config, predicates, tls_name) = decode_for(raw, account, selector)?;
    Ok(FavoriteReadRoute {
        config,
        predicates,
        filetype: selector[2],
        tls_name,
    })
}

pub(crate) fn decode_sight_read(raw: &[u8], account: &AccountState) -> Result<FavoriteReadRoute> {
    let (config, predicates, tls_name) = decode_for(raw, account, SIGHT_DOWNLOAD)?;
    // The signed-priority winner must authorize this specific lane. Do not
    // skip a stronger or tied wildcard to pick a weaker exact-looking rule.
    ensure!(
        predicates == SIGHT_DOWNLOAD,
        "No exact Favorite short-video download route"
    );
    Ok(FavoriteReadRoute {
        config,
        predicates,
        filetype: SIGHT_DOWNLOAD[2],
        tls_name,
    })
}

fn decode_for(
    raw: &[u8],
    account: &AccountState,
    expected: [u32; 4],
) -> Result<(media::CdnConfig, [u32; 4], String)> {
    decode_for_tracked(
        raw,
        account,
        expected,
        &mut FavoriteHtmlRouteCheck::Bootstrap,
    )
}

fn select_route_rule(table: &[p::Field], expected: [u32; 4]) -> Result<(u32, [u32; 4])> {
    let mut winner = None::<(i32, u32, [u32; 4], bool)>;
    for encoded in rows(table, 8, 512)? {
        let rule = p::decode(encoded)?;
        ensure!(
            rule.iter().all(|f| (1..=6).contains(&f.number)),
            "Extended favorite safe rule is unsupported"
        );
        let priority = number(&rule, 1)? as i32;
        let predicates = [
            optional_number(&rule, 2)?,
            optional_number(&rule, 3)?,
            optional_number(&rule, 4)?,
            optional_number(&rule, 5)?,
        ];
        let config_id = number(&rule, 6)?;
        ensure!(config_id != 0, "Invalid favorite safe route target");
        if !predicates
            .into_iter()
            .zip(expected)
            .all(|(option, actual)| option == 0 || option == actual)
        {
            continue;
        }
        match winner {
            Some((best, id, matched, _)) if best == priority => {
                winner = Some((best, id, matched, true))
            }
            Some((best, ..)) if best < priority => {}
            _ => winner = Some((priority, config_id, predicates, false)),
        }
    }
    let (_, config_id, predicates, ambiguous) =
        winner.ok_or_else(|| anyhow::anyhow!("No matching favorite safe route"))?;
    ensure!(!ambiguous, "Ambiguous favorite safe route priority");
    // A protocol wildcard alone is not evidence that this account was
    // offered the supported classic profile rather than an alternate family.
    ensure!(
        predicates[0] == expected[0],
        "No explicit classic favorite profile"
    );

    Ok((config_id, predicates))
}

fn decode_for_tracked(
    raw: &[u8],
    account: &AccountState,
    expected: [u32; 4],
    stage: &mut FavoriteHtmlRouteCheck,
) -> Result<(media::CdnConfig, [u32; 4], String)> {
    ensure!(
        raw.len() <= MAX_BOOTSTRAP,
        "Favorite safe bootstrap exceeds budget"
    );
    let response = p::decode(raw)?;
    crate::ServiceRejected::check(crate::Service::Favorites, p::base_code(&response)?)?;
    let group = p::decode(p::data(&response, 2)?)?;
    let version = number(&group, 1)?;
    let account_uin = number(&group, 2)?;
    ensure!(
        version != 0 && account_uin != 0 && account_uin == account.uin,
        "Favorite safe bootstrap account mismatch"
    );
    // The HTTP Pipeline factory sets safeproto before generating the actual
    // connection address. Both operations consume the safe arena while the
    // fourth rule predicate still distinguishes upload from download.
    *stage = FavoriteHtmlRouteCheck::SafeGroup;
    let safe_group = p::decode(p::data(&response, 7)?)?;
    let uin = number(&safe_group, 2)?;
    ensure!(
        number(&safe_group, 1)? == version && uin != 0,
        "Invalid favorite safe group identity"
    );
    let group_auth = zeroize::Zeroizing::new(p::unbuffer(p::data(&safe_group, 8)?)?);
    ensure!(
        (1..=65536).contains(&group_auth.len()),
        "Invalid favorite safe group credential"
    );

    *stage = FavoriteHtmlRouteCheck::RouteTables;
    let Some(buffer) = p::optional_data(&response, 6)? else {
        *stage = FavoriteHtmlRouteCheck::RouteTableNotProvided;
        anyhow::bail!("Favorite safe route table was not supplied");
    };
    let decoded = p::unbuffer(buffer)?;
    if decoded.is_empty() {
        *stage = FavoriteHtmlRouteCheck::RouteTableNotProvided;
    }
    ensure!(
        (1..=MAX_TABLE).contains(&decoded.len()),
        "Invalid favorite safe route table size"
    );
    let table = p::decode(&decoded)?;
    *stage = FavoriteHtmlRouteCheck::RouteTableBinding;
    ensure!(
        number(&table, 1)? == version && number(&table, 2)? == uin,
        "Favorite table identity mismatch"
    );
    let upload = expected[3] == UPLOAD[3];
    // The SDK stores field 10's IPv6 resources separately from field 7's
    // IPv4 resources. Check the bounded envelope without using IPv6 endpoints,
    // credentials, TLS flags or IDs to populate the IPv4 route.
    *stage = FavoriteHtmlRouteCheck::RouteTableExtension(10);
    for row in rows(&table, 10, 64)? {
        let _ = optional_number(&p::decode(row)?, 1)?;
    }
    for f in table.iter().filter(|f| !(1..=10).contains(&f.number)) {
        *stage = FavoriteHtmlRouteCheck::RouteTableExtension(f.number);
        match f.number {
            // The SDK reads this boolean into the wire object but does not
            // project it into route rules, resources, or dialing contexts.
            14 => ensure!(
                matches!(p::optional(&table, 14)?, Some(p::Value::Varint(0 | 1))),
                "Invalid favorite safe route flag"
            ),
            15 if !upload => check_download_reserve(&table)?,
            15 => {} // Download-only metadata; the upload path never consumes it.
            18 => {} // Resolved from the selected rule below, not used to select it.
            _ => anyhow::bail!("Extended favorite safe routing is unsupported"),
        }
    }
    // The IPv4 report is a scalar diagnostic, not a dial context. A textual
    // dial target, IPv6 dialing, and cold/extension tables remain out of scope.
    *stage = FavoriteHtmlRouteCheck::RouteTableAddressReport;
    let _ = optional_number(&table, 9)?;
    // Active cross-table dialing context is not the bounded direct route.
    *stage = FavoriteHtmlRouteCheck::RouteTables;
    if let Some(other) = p::optional_data(&response, 5)? {
        let other = p::unbuffer(other)?;
        ensure!(
            other.len() <= MAX_TABLE,
            "Favorite alternate table exceeds budget"
        );
        let other = p::decode(&other)?;
        *stage = FavoriteHtmlRouteCheck::InheritedDialPolicy(11);
        ensure!(
            p::optional_data(&other, 11)?.is_none_or(|v| v.is_empty()),
            "Inherited favorite dialing policy is unsupported"
        );
        if !upload {
            *stage = FavoriteHtmlRouteCheck::InheritedDialPolicy(15);
            check_download_reserve(&other)?;
        }
    }

    *stage = FavoriteHtmlRouteCheck::RuleSelection;
    let (config_id, predicates) = select_route_rule(&table, expected)?;
    let mut configs = BTreeMap::new();
    for encoded in rows(&table, 7, 64)? {
        let config = p::decode(encoded)?;
        let id = number(&config, 1)?;
        ensure!(
            id != 0 && configs.insert(id, config).is_none(),
            "Ambiguous favorite safe config"
        );
    }
    let config = configs
        .remove(&config_id)
        .ok_or_else(|| anyhow::anyhow!("Missing favorite safe config"))?;
    *stage = FavoriteHtmlRouteCheck::TlsNameRecords;
    let tls_name = selected_tls_name(&table, predicates[0])?;
    *stage = FavoriteHtmlRouteCheck::TlsNameNotApproved;
    let tls_name = approved_tls_name(tls_name.as_deref().unwrap_or_default())?;
    for field in &config {
        match field.number {
            1..=16 | 21..=22 => {}
            // In the IPv4 resource decoder these two tags go directly to
            // SkipField, before construction of the native dialing resource.
            // The enclosing protobuf was validated; neither value is an input
            // to TLS, credentials, or the choice of endpoint.
            19 | 20 => {}
            // The IPv4 SDK row has optional length-delimited values at these
            // tags. An empty value supplies no override; never use its bytes
            // as a hostname, credential or endpoint.
            17 | 18 | 101 | 102 if matches!(&field.value, p::Value::Bytes(v) if v.is_empty()) => {}
            tag => {
                *stage = FavoriteHtmlRouteCheck::FrontExtension(tag);
                anyhow::bail!("Unsupported favorite IPv4 resource extension");
            }
        }
    }
    *stage = FavoriteHtmlRouteCheck::TlsFront;
    ensure!(number(&config, 21)? == 1, "No explicit favorite front TLS");
    *stage = FavoriteHtmlRouteCheck::FrontAddress(3);
    let front = address_list(&config, 3)?;
    *stage = FavoriteHtmlRouteCheck::FrontAddress(6);
    let _ = address_list(&config, 6)?;
    *stage = FavoriteHtmlRouteCheck::FrontIdentity;
    let front_id = number(&config, 2)?;
    ensure!(front_id != 0, "Invalid favorite safe front identifier");
    *stage = FavoriteHtmlRouteCheck::FrontCredential;
    let auth_key = p::data(&config, 8)?;
    ensure!(
        (1..=65536).contains(&auth_key.len()),
        "Invalid favorite resource credential"
    );
    *stage = FavoriteHtmlRouteCheck::FrontConnection;
    let config = media::CdnConfig {
        version,
        uin: u64::from(uin),
        client_version: account.device.client_version as u32,
        client_os_type: account.device.device_type.clone(),
        auth_key: auth_key.to_vec(),
        server_ips: front,
        front_id,
        location: Some(media::CdnLocation {
            province: optional_number(&table, 3)?,
            city: optional_number(&table, 4)?,
            isp: optional_number(&table, 5)?,
        }),
    };
    config.validate()?;
    Ok((config, predicates, tls_name))
}

fn selected_tls_name(table: &[p::Field], selected_protocol: u32) -> Result<Option<Vec<u8>>> {
    let mut selected = None;
    // Read the selected protocol's last map entry, like the SDK. At both
    // levels, protobuf fields with unknown tags or wire types are skipped
    // after the containing message has been decoded and bounded.
    let entries = table
        .iter()
        .filter_map(|field| match (field.number, &field.value) {
            (18, p::Value::Bytes(row)) => Some(row),
            _ => None,
        });
    for (index, row) in entries.enumerate() {
        ensure!(index < 128, "Too many favorite SNI rows");
        let row = p::decode(row)?;
        let key = row
            .iter()
            .rev()
            .find_map(|field| match (field.number, &field.value) {
                (1, p::Value::Varint(value)) => Some(*value),
                _ => None,
            });
        if key == Some(u64::from(selected_protocol)) {
            selected = row
                .into_iter()
                .rev()
                .find_map(|field| match (field.number, field.value) {
                    (2, p::Value::Bytes(host)) => Some(host),
                    _ => None,
                });
        }
    }
    Ok(selected)
}

fn approved_tls_name(host: &[u8]) -> Result<String> {
    if host.is_empty() {
        // If no name is supplied, use the established Favorite certificate
        // name, never an unchecked connection or an arbitrary certificate SAN.
        return Ok(DEFAULT_TLS_NAME.to_owned());
    }
    let host = std::str::from_utf8(host)?;
    let host = host.strip_suffix('.').unwrap_or(host);
    ensure!(
        (1..=253).contains(&host.len())
            && host.split('.').all(|label| {
                (1..=63).contains(&label.len())
                    && label
                        .as_bytes()
                        .first()
                        .is_some_and(u8::is_ascii_alphanumeric)
                    && label
                        .as_bytes()
                        .last()
                        .is_some_and(u8::is_ascii_alphanumeric)
                    && label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            }),
        "Malformed favorite TLS name"
    );
    let host = host.to_ascii_lowercase();
    ensure!(
        ALLOWED_TLS_SUFFIXES.iter().any(|suffix| {
            host == *suffix
                || host
                    .strip_suffix(*suffix)
                    .is_some_and(|prefix| prefix.ends_with('.'))
        }),
        "Favorite TLS name is outside the approved namespaces"
    );
    Ok(host)
}

fn check_download_reserve(fields: &[p::Field]) -> Result<()> {
    // The SDK stores field 15 separately and encodes it as X-Reserve in
    // download HTTP builders, not in the Favorite Storage upload. The
    // download transport does not implement that header, so a nonempty or
    // malformed value cannot be used for a download.
    let reserve = p::optional_data(fields, 15)?;
    ensure!(
        reserve.is_none_or(<[u8]>::is_empty),
        "Favorite download reserve header is unsupported"
    );
    Ok(())
}

fn optional_number(fields: &[p::Field], field: u32) -> Result<u32> {
    match p::optional(fields, field)? {
        Some(p::Value::Varint(v)) => wire_number(*v),
        None => Ok(0),
        _ => anyhow::bail!("Invalid favorite safe config number"),
    }
}

fn wire_number(value: u64) -> Result<u32> {
    let low = value as u32;
    ensure!(
        value == u64::from(low) || value == (low as i32 as i64 as u64),
        "Invalid favorite safe config number"
    );
    Ok(low)
}

fn number(fields: &[p::Field], field: u32) -> Result<u32> {
    wire_number(p::scalar(fields, field)?)
}

fn rows(fields: &[p::Field], number: u32, cap: usize) -> Result<Vec<&[u8]>> {
    let mut output = Vec::new();
    for field in fields.iter().filter(|field| field.number == number) {
        ensure!(output.len() < cap, "Favorite safe route has too many rows");
        match &field.value {
            p::Value::Bytes(data) => output.push(data.as_slice()),
            _ => anyhow::bail!("Invalid favorite safe route row"),
        }
    }
    Ok(output)
}

fn address_list(fields: &[p::Field], number: u32) -> Result<Vec<Ipv4Addr>> {
    let mut addresses = Vec::new();
    let mut count = 0;
    let mut push = |raw| -> Result<()> {
        count += 1;
        ensure!(count <= 32, "Too many favorite safe endpoints");
        let address = Ipv4Addr::from(wire_number(raw)?.to_le_bytes());
        // The SDK copies exactly the first two slots from each list. The
        // slots may coincide. Never promote a later address into either slot.
        if count <= 2 {
            ensure!(public_ipv4(address), "Invalid favorite safe endpoint");
            addresses.push(address);
        }
        Ok(())
    };
    for field in fields.iter().filter(|field| field.number == number) {
        match &field.value {
            p::Value::Varint(value) => push(*value)?,
            p::Value::Bytes(packed) => {
                let mut at = 0;
                while at < packed.len() {
                    push(p::read_varint(packed, &mut at)?)?;
                }
            }
            _ => anyhow::bail!("Invalid favorite safe endpoint type"),
        }
    }
    ensure!(addresses.len() >= 2, "Incomplete favorite safe endpoints");
    Ok(addresses)
}

fn public_ipv4(ip: std::net::Ipv4Addr) -> bool {
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_unspecified()
        || (ip.octets()[0] == 100 && (64..=127).contains(&ip.octets()[1]))
        || (ip.octets()[0] == 192 && ip.octets()[1] == 0 && ip.octets()[2] == 0)
        || (ip.octets()[0] == 198 && matches!(ip.octets()[1], 18 | 19)))
}
