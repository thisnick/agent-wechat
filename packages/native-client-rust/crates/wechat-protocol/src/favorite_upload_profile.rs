//! Read-only view of authenticated CDN routing candidates for favorite notes.
//! No returned field contains an endpoint, address, credential or account ID.
use super::FavoriteHtmlRouteCheck;
use crate::{protobuf as p, AccountState, Service, ServiceRejected};
use anyhow::{ensure, Result};

const MAX_RESPONSE: usize = 512 * 1024;
const MAX_ROUTE: usize = 256 * 1024;
const MAX_RULES: usize = 512;
const MAX_CONFIGS: usize = 64;

// The ordinary small note Storage upload selection. These are selector
// predicates, not permission to choose a route or send a packet.
const ORDINARY: [u32; 4] = [2, 10, 10001, 1];
const SPECIAL: [u32; 4] = [8, 10, 10001, 1];

/// Redacted diagnostic for the current account's reported note upload rules.
/// An observed candidate is not a usable upload profile or a write receipt.
#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub struct FavoriteUploadProfile {
    /// A normal rule has compatible selectors and references a returned config.
    pub normal_candidate: bool,
    /// A safe rule has compatible selectors and references a returned config.
    pub safe_candidate: bool,
    /// The response contains a special selector, extra predicates or route
    /// configuration beyond the four ordinary selection fields.
    pub additional_configuration: bool,
    /// The basic IPv4 safe route passed structural, identity and TLS-mode
    /// admission. This does not establish a network connection.
    pub safe_html_route_admitted: bool,
    /// Stage of the basic HTML route admission check, without route details.
    pub html_route_check: Option<FavoriteHtmlRouteCheck>,
    /// The requested Favorite video file type passed safe IPv4/TLS
    /// route admission; this is not a successful upload.
    pub safe_video_route_admitted: bool,
    /// Failure stage for the video route, with no account data or addresses.
    pub video_route_check: Option<FavoriteHtmlRouteCheck>,
}

pub(crate) fn decode(raw: &[u8], account: &AccountState) -> Result<FavoriteUploadProfile> {
    ensure!(
        raw.len() <= MAX_RESPONSE,
        "Favorite upload profile exceeds budget"
    );
    let response = p::decode(raw)?;
    ServiceRejected::check(Service::CdnBootstrap, p::base_code(&response)?)?;
    // Only establish the account identity; the diagnostic does not need an
    // endpoint, address family, public key or authentication credential.
    let group = p::decode(p::data(&response, 2)?)?;
    let version = u32::try_from(p::scalar(&group, 1)?)?;
    let uin = p::scalar(&group, 2)?;
    ensure!(
        uin != 0 && uin == u64::from(account.uin),
        "Favorite upload profile account mismatch"
    );
    let mut additional = p::optional_data(&response, 7)?.is_some_and(|value| !value.is_empty());
    let normal_candidate = table(&response, 5, version, Some(uin), &mut additional)?;
    let safe_candidate = table(&response, 6, version, None, &mut additional)?;
    let mut html_route_check = super::safe_route::inspect_upload(raw, account, false);
    if html_route_check == FavoriteHtmlRouteCheck::Admitted && !safe_candidate {
        html_route_check = FavoriteHtmlRouteCheck::RuleSelection;
    }
    let video_route_check = super::safe_route::inspect_upload(raw, account, true);
    Ok(FavoriteUploadProfile {
        normal_candidate,
        safe_candidate,
        additional_configuration: additional,
        safe_html_route_admitted: html_route_check == FavoriteHtmlRouteCheck::Admitted,
        html_route_check: Some(html_route_check),
        safe_video_route_admitted: video_route_check == FavoriteHtmlRouteCheck::Admitted,
        video_route_check: Some(video_route_check),
    })
}

fn table(
    response: &[p::Field],
    field: u32,
    version: u32,
    account: Option<u64>,
    additional: &mut bool,
) -> Result<bool> {
    let Some(buffer) = p::optional_data(response, field)? else {
        return Ok(false);
    };
    let raw = p::unbuffer(buffer)?;
    ensure!(
        raw.len() <= MAX_ROUTE,
        "Favorite upload rules exceed budget"
    );
    if raw.is_empty() {
        return Ok(false);
    }
    let fields = p::decode(&raw)?;
    let uin = p::scalar(&fields, 2)?;
    ensure!(
        p::scalar(&fields, 1)? == u64::from(version)
            && uin != 0
            && account.is_none_or(|v| v == uin),
        "Favorite upload rules identity mismatch"
    );
    *additional |= fields.iter().any(|field| !(1..=8).contains(&field.number));
    let mut configs = std::collections::BTreeSet::new();
    for raw in rows(&fields, 7, MAX_CONFIGS)? {
        let config = p::decode(raw)?;
        let id = p::scalar(&config, 1)?;
        ensure!(
            id != 0 && configs.insert(id),
            "Ambiguous favorite upload config"
        );
        *additional |= config.iter().any(|field| !(1..=8).contains(&field.number));
    }
    let mut matches = 0;
    for raw in rows(&fields, 8, MAX_RULES)? {
        let rule = p::decode(raw)?;
        let expected = [
            selector(&rule, 2)?,
            selector(&rule, 3)?,
            selector(&rule, 4)?,
            selector(&rule, 5)?,
        ];
        let current = |selectors| {
            expected
                .into_iter()
                .zip(selectors)
                .all(|(want, actual)| want == 0 || want == actual)
        };
        let ordinary = current(ORDINARY);
        let special = expected[0] == SPECIAL[0] && current(SPECIAL);
        if ordinary || special {
            let id = p::scalar(&rule, 6)?;
            let extra = rule.iter().any(|field| !(1..=6).contains(&field.number));
            *additional |= extra || special;
            // This intentionally never resolves extensions or activates a route.
            if ordinary && configs.contains(&id) && !extra {
                matches += 1;
            }
        }
    }
    *additional |= matches > 1;
    Ok(matches != 0)
}

fn selector(fields: &[p::Field], number: u32) -> Result<u32> {
    match p::optional(fields, number)? {
        Some(p::Value::Varint(value)) => Ok(u32::try_from(*value)?),
        None => Ok(0),
        _ => anyhow::bail!("Invalid favorite upload selector"),
    }
}

fn rows(fields: &[p::Field], number: u32, max: usize) -> Result<Vec<&[u8]>> {
    let mut result = Vec::new();
    for row in fields.iter().filter(|field| field.number == number) {
        ensure!(
            result.len() < max,
            "Favorite upload route count exceeds budget"
        );
        let p::Value::Bytes(ref value) = row.value else {
            anyhow::bail!("Invalid favorite upload route row");
        };
        result.push(value.as_slice());
    }
    Ok(result)
}
