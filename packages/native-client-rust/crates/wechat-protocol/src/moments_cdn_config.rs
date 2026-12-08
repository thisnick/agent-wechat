//! Normal-domain CDN routing decoder for Moments media transfers.

use crate::media::{decode_cdn_config, CdnConfig, CdnLocation};
use crate::{protobuf as p, AccountState};
use anyhow::{bail, ensure, Result};
use std::collections::BTreeSet;
use std::net::Ipv4Addr;

const MAX_BOOTSTRAP_BYTES: usize = 512 * 1024;
const MAX_RULE_BYTES: usize = 256 * 1024;
const MAX_RULES: usize = 256;
const MAX_CONFIGS: usize = 64;

/// Normal-domain CDN routing selector for Moments media transfers (`GetCDNDnsResponse` field 5).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SnsNormalCdnRoute {
    /// CDN app protocol version (3 for SNS).
    pub app_protocol: u32,
    /// Upload scene identifier.
    pub scene: u32,
    /// CDN file type code.
    pub file_type: u32,
    /// CDN operation code (1 for upload).
    pub operation: u32,
}

impl SnsNormalCdnRoute {
    /// Selector for ordinary Moments image uploads.
    pub const fn ordinary_image_upload(scene: u32, file_type: u32) -> Self {
        Self {
            app_protocol: 3,
            scene,
            file_type,
            operation: 1,
        }
    }

    /// Selector for ordinary Moments video uploads.
    pub const fn ordinary_video_upload(scene: u32, file_type: u32) -> Self {
        Self {
            app_protocol: 3,
            scene,
            file_type,
            operation: 1,
        }
    }
}

fn number(fields: &[p::Field], tag: u32) -> Result<u32> {
    wire_u32(p::scalar(fields, tag)?)
}

fn optional_number(fields: &[p::Field], tag: u32) -> Result<u32> {
    match p::optional(fields, tag)? {
        Some(p::Value::Varint(value)) => wire_u32(*value),
        Some(_) => bail!("Invalid CDN field type"),
        None => Ok(0),
    }
}

fn wire_u32(value: u64) -> Result<u32> {
    Ok(u32::try_from(value)?)
}

fn repeated(fields: &[p::Field], tag: u32, limit: usize) -> Result<Vec<&[u8]>> {
    let mut out = Vec::new();
    for field in fields.iter().filter(|f| f.number == tag) {
        let p::Value::Bytes(bytes) = &field.value else {
            bail!("Invalid repeated CDN field");
        };
        out.push(bytes.as_slice());
        ensure!(out.len() <= limit, "CDN list exceeds limit");
    }
    Ok(out)
}

fn repeated_varints(fields: &[p::Field], tag: u32, limit: usize) -> Result<Vec<u64>> {
    let mut out = Vec::new();
    for field in fields.iter().filter(|f| f.number == tag) {
        let p::Value::Varint(value) = field.value else {
            bail!("Invalid repeated CDN varint");
        };
        out.push(value);
        ensure!(out.len() <= limit, "CDN varint list exceeds limit");
    }
    Ok(out)
}

fn public_ipv4(ip: Ipv4Addr) -> bool {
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

/// CGI number of the CDN DNS bootstrap request (`getcdndns`).
pub const CDN_CONFIG_CGI: u16 = 379;
/// Path of the CDN DNS bootstrap request.
pub const CDN_CONFIG_PATH: &str = "/cgi-bin/micromsg-bin/getcdndns";

/// Build a `getcdndns` request (`GetCDNDnsRequest`, CGI 379).
pub fn cdn_config_request(state: &AccountState) -> Result<Vec<u8>> {
    p::message(&[p::bytes(
        1,
        &crate::wire::base_request(&state.device, state.uin, 0)?,
    )])
}

/// Decode one normal-domain Moments route from `GetCDNDnsResponse` field 5 (`CDNDnsRoute`),
/// bound to the authenticated account's normal CDN group (field 2).
pub fn decode_sns_normal_cdn_config(
    input: &[u8],
    account: &AccountState,
    route: SnsNormalCdnRoute,
) -> Result<CdnConfig> {
    ensure!(
        input.len() <= MAX_BOOTSTRAP_BYTES,
        "CDN bootstrap too large"
    );
    let normal = decode_cdn_config(input, account)?;
    let response = p::decode(input)?;
    let raw = p::unbuffer(p::data(&response, 5)?)?;
    ensure!(
        !raw.is_empty() && raw.len() <= MAX_RULE_BYTES,
        "Normal CDN routing table size invalid"
    );
    let table = p::decode(&raw)?;
    ensure!(
        number(&table, 1)? == normal.version && u64::from(number(&table, 2)?) == normal.uin,
        "Normal CDN routing identity mismatch"
    );
    let location = CdnLocation {
        province: optional_number(&table, 3)?,
        city: optional_number(&table, 4)?,
        isp: optional_number(&table, 5)?,
    };

    let mut selected: Option<(i32, u32, bool)> = None;
    for raw_rule in repeated(&table, 8, MAX_RULES)? {
        let rule = p::decode(raw_rule)?;
        ensure!(
            rule.iter().all(|f| (1..=6).contains(&f.number)),
            "Unsupported CDN routing predicate"
        );
        let sequence = number(&rule, 1)? as i32;
        let predicates = [
            (number(&rule, 2)?, route.app_protocol),
            (number(&rule, 3)?, route.scene),
            (number(&rule, 4)?, route.file_type),
            (number(&rule, 5)?, route.operation),
        ];
        let proid = number(&rule, 6)?;
        ensure!(proid != 0, "Invalid CDN routing target");
        if !predicates
            .iter()
            .all(|(predicate, actual)| *predicate == 0 || predicate == actual)
        {
            continue;
        }
        match selected {
            Some((priority, previous, _)) if priority == sequence => {
                selected = Some((priority, previous, true));
            }
            Some((priority, _, _)) if priority < sequence => {}
            _ => selected = Some((sequence, proid, false)),
        }
    }
    let (_, proid, ambiguous) =
        selected.ok_or_else(|| anyhow::anyhow!("No normal SNS CDN route"))?;
    ensure!(!ambiguous, "Ambiguous CDN routing priority");

    let mut config_ids = BTreeSet::new();
    let mut selected_config = None;
    for raw_config in repeated(&table, 7, MAX_CONFIGS)? {
        let config = p::decode(raw_config)?;
        let id = number(&config, 1)?;
        ensure!(id != 0 && config_ids.insert(id), "Ambiguous CDN config ID");
        if id != proid {
            continue;
        }
        let auth_key = p::data(&config, 8)?.to_vec();
        let front_id = number(&config, 2)?;
        ensure!(front_id != 0, "Missing CDN front ID");
        let mut server_ips = Vec::new();
        for value in repeated_varints(&config, 3, 32)? {
            let ip = Ipv4Addr::from(wire_u32(value)?.to_le_bytes());
            ensure!(public_ipv4(ip), "CDN endpoint is not public IPv4");
            ensure!(!server_ips.contains(&ip), "Duplicate CDN endpoint");
            server_ips.push(ip);
        }
        let mut has_port_443 = false;
        for value in repeated_varints(&config, 7, 16)? {
            ensure!((1..=65535).contains(&value), "Invalid CDN port");
            has_port_443 |= value == 443;
        }
        ensure!(has_port_443, "CDN route does not advertise port 443");
        let result = CdnConfig {
            version: normal.version,
            uin: normal.uin,
            client_version: account.device.client_version as u32,
            client_os_type: account.device.device_type.clone(),
            auth_key,
            server_ips,
            front_id,
            location: Some(location),
        };
        result.validate()?;
        selected_config = Some(result);
    }
    selected_config.ok_or_else(|| anyhow::anyhow!("CDN routing target is missing"))
}
