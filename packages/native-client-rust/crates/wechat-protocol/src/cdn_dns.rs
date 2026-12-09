//! The CDN groups of an authenticated `getcdndns` reply (CGI 379): the chat
//! group (field 2) and the Moments group (field 3), which share one layout.
use super::*;

pub fn decode_cdn_config(input: &[u8], account: &AccountState) -> Result<CdnConfig> {
    decode_cdn_group(input, account, 2)
}
/// Decode one `CDNDnsInfo` group (field `number`) of a `getcdndns` reply.
pub(super) fn decode_cdn_group(
    input: &[u8],
    account: &AccountState,
    number: u32,
) -> Result<CdnConfig> {
    let f = p::decode(input)?;
    let code = p::base_code(&f)?;
    ServiceRejected::check(Service::CdnBootstrap, code)?;
    let group = p::decode(p::data(&f, number)?)?;
    let version = u32::try_from(p::scalar(&group, 1)?)?;
    let uin = p::scalar(&group, 2)?;
    ensure!(uin == account.uin as u64, "CDN account identity mismatch");
    let auth_key = p::unbuffer(p::data(&group, 8)?)?;
    let mut server_ips = vec![];
    for field in group.iter().filter(|f| f.number == 6) {
        let p::Value::Bytes(raw) = &field.value else {
            bail!("Invalid CDN endpoint record");
        };
        let ip = p::decode(raw)?;
        server_ips.push(std::str::from_utf8(p::data(&ip, 1)?)?.parse()?);
    }
    let conf = CdnConfig {
        version,
        uin,
        client_version: account.device.client_version as u32,
        client_os_type: account.device.device_type.clone(),
        auth_key,
        server_ips,
        front_id: 0,
        location: None,
    };
    conf.validate()?;
    Ok(conf)
}
pub(super) fn public_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(a == 0
        || a == 10
        || a == 127
        || a >= 224
        || (a == 100 && (64..=127).contains(&b))
        || (a == 169 && b == 254)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && (b == 0 || b == 168 || (b == 2 && c == 0)))
        || (a == 198 && (b == 18 || b == 19 || (b == 51 && c == 100)))
        || (a == 203 && b == 0 && c == 113))
}
