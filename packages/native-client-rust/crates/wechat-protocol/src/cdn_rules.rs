//! The routing tables of an authenticated `getcdndns` reply (CGI 379).
//! `CDNDnsRuleBuf` (field 5, the normal table) and `FakeCDNDnsRuleBuf`
//! (field 6, the safe table) share one layout: the table's version and UIN
//! (fields 1 and 2), its location (3 to 5), its CDN entries (field 7) and its
//! rules (field 8), each rule naming the entry it routes to.
use super::{public_ipv4, CdnConfig, CdnLocation};
use crate::{protobuf as p, AccountState};
use anyhow::{bail, ensure, Result};
use std::{collections::BTreeSet, net::Ipv4Addr};

pub(super) const MAX_BOOTSTRAP_BYTES: usize = 512 * 1024;
const MAX_RULE_BYTES: usize = 256 * 1024;
pub(super) const MAX_CONFIGS: usize = 64;
pub(super) const MAX_RULES: usize = 512;

/// What a rule's predicates are matched against, and what a matched rule
/// itself names: business type, app type, file type and operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RouteQuery {
    pub(super) biz: u32,
    pub(super) app: u32,
    pub(super) file_type: u32,
    pub(super) op: u32,
}

/// The CDN entry a rule routes to, its advertised ports and the rule.
pub(super) struct RoutedEntry {
    pub(super) config: CdnConfig,
    pub(super) ports: Vec<u16>,
    pub(super) rule: RouteQuery,
    /// The rule's sequence.
    pub(super) sequence: i32,
    /// The entry offers TLS (`front_tls_flag`, field 21, or `zone_tls_flag`,
    /// field 22, nonzero); the official client then uses TLS on port 443.
    pub(super) tls: bool,
    /// The entry offers QUIC (a front or zone QUIC version, fields 13 and 14
    /// or the single fields 10 and 11).
    pub(super) quic: bool,
}

/// Read the routing table in field `field` of a decoded `getcdndns` reply and
/// return the entry the matching rule routes to, or `None` when no rule
/// matches. The table's version and UIN must be `version` and `uin`.
///
/// The official client sorts rules by signed sequence and takes the first
/// match; a zero in a predicate is a wildcard, not a priority score. Two
/// matching rules with the winning sequence are refused as ambiguous.
pub(super) fn route_table(
    response: &[p::Field],
    field: u32,
    (version, uin): (u32, u32),
    account: &AccountState,
    query: RouteQuery,
) -> Result<Option<RoutedEntry>> {
    let raw = p::unbuffer(p::data(response, field)?)?;
    ensure!(raw.len() <= MAX_RULE_BYTES, "CDN routing table too large");
    let table = p::decode(&raw)?;
    ensure!(
        number(&table, 1)? == version && number(&table, 2)? == uin,
        "CDN routing identity mismatch"
    );
    let location = CdnLocation {
        province: optional_number(&table, 3)?,
        city: optional_number(&table, 4)?,
        isp: optional_number(&table, 5)?,
    };
    let mut selected: Option<(i32, u32, RouteQuery, bool)> = None;
    for raw_rule in repeated(&table, 8, MAX_RULES)? {
        let rule = p::decode(raw_rule)?;
        ensure!(
            rule.iter().all(|f| (1..=6).contains(&f.number)),
            "Unsupported CDN routing predicate"
        );
        let sequence = number(&rule, 1)? as i32;
        // In `svrkit.CDNRuleInfo`, only field 1 (priority/sequence) is
        // required; fields 2..=6 (predicates and target config ID) are
        // optional scalars defaulting to 0. Keep a targetless or zero-target
        // matching rule in selection so a broken winner still blocks lower-
        // priority fallbacks and ties still fail as ambiguous.
        let named = RouteQuery {
            biz: optional_number(&rule, 2)?,
            app: optional_number(&rule, 3)?,
            file_type: optional_number(&rule, 4)?,
            op: optional_number(&rule, 5)?,
        };
        let proid = optional_number(&rule, 6)?;
        let matches = [
            (named.biz, query.biz),
            (named.app, query.app),
            (named.file_type, query.file_type),
            (named.op, query.op),
        ]
        .iter()
        .all(|(predicate, actual)| *predicate == 0 || predicate == actual);
        if !matches {
            continue;
        }
        match selected {
            Some((priority, previous, rule, _)) if priority == sequence => {
                selected = Some((priority, previous, rule, true));
            }
            Some((priority, ..)) if priority < sequence => {}
            _ => selected = Some((sequence, proid, named, false)),
        }
    }
    let Some((sequence, proid, rule, ambiguous)) = selected else {
        return Ok(None);
    };
    ensure!(!ambiguous, "Ambiguous CDN routing priority");
    ensure!(proid != 0, "Invalid CDN routing target");
    let mut config_ids = BTreeSet::new();
    let mut routed = None;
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
        for field in config.iter().filter(|f| f.number == 3) {
            ensure!(server_ips.len() < 32, "Too many CDN endpoints");
            let p::Value::Varint(value) = field.value else {
                bail!("Invalid CDN endpoint")
            };
            let ip = Ipv4Addr::from(wire_u32(value)?.to_le_bytes());
            ensure!(public_ipv4(ip), "CDN endpoint is not public IPv4");
            ensure!(!server_ips.contains(&ip), "Duplicate CDN endpoint");
            server_ips.push(ip);
        }
        let mut ports = Vec::new();
        for value in ints(&config, 7)? {
            ensure!(ports.len() < 16, "Too many CDN ports");
            ensure!((1..=65535).contains(&value), "Invalid CDN port");
            ports.push(value as u16);
        }
        // Read leniently: a malformed TLS or QUIC value reads as not
        // offered, so it never fails a route chat large-file transfers use.
        // A Moments upload then refuses the route as offering no TLS.
        let flag = |field| optional_number(&config, field).is_ok_and(|v| v != 0);
        let tls = flag(21) || flag(22);
        let quic = [10, 11, 13, 14]
            .into_iter()
            .any(|field| ints(&config, field).is_ok_and(|v| v.iter().any(|v| *v != 0)));
        let config = CdnConfig {
            version,
            uin: u64::from(uin),
            client_version: account.device.client_version as u32,
            client_os_type: account.device.device_type.clone(),
            auth_key,
            server_ips,
            front_id,
            location: Some(location),
        };
        config.validate()?;
        routed = Some(RoutedEntry {
            config,
            ports,
            rule,
            sequence,
            tls,
            quic,
        });
    }
    match routed {
        Some(entry) => Ok(Some(entry)),
        None => bail!("CDN routing target is missing"),
    }
}

/// The values of a repeated integer field, sent unpacked or packed.
pub(super) fn ints(fields: &[p::Field], number: u32) -> Result<Vec<u64>> {
    let mut values = Vec::new();
    for field in fields.iter().filter(|f| f.number == number) {
        match &field.value {
            p::Value::Varint(value) => values.push(*value),
            p::Value::Bytes(packed) => {
                let mut offset = 0;
                while offset < packed.len() {
                    values.push(p::read_varint(packed, &mut offset)?);
                }
            }
            _ => bail!("Invalid repeated CDN number"),
        }
        ensure!(values.len() <= 64, "Too many repeated CDN numbers");
    }
    Ok(values)
}

pub(super) fn number(fields: &[p::Field], field: u32) -> Result<u32> {
    wire_u32(p::scalar(fields, field)?)
}

fn optional_number(fields: &[p::Field], field: u32) -> Result<u32> {
    match p::optional(fields, field)? {
        Some(p::Value::Varint(value)) => wire_u32(*value),
        None => Ok(0),
        _ => bail!("Invalid CDN routing number"),
    }
}

pub(super) fn wire_u32(value: u64) -> Result<u32> {
    let low = value as u32;
    ensure!(
        value == u64::from(low) || value == (low as i32 as i64 as u64),
        "Invalid 32-bit CDN number"
    );
    Ok(low)
}

fn repeated(fields: &[p::Field], number: u32, max: usize) -> Result<Vec<&[u8]>> {
    let mut values = Vec::new();
    for field in fields.iter().filter(|f| f.number == number) {
        ensure!(values.len() < max, "Too many CDN routing records");
        let p::Value::Bytes(value) = &field.value else {
            bail!("Invalid CDN routing record")
        };
        values.push(value.as_slice());
    }
    Ok(values)
}
