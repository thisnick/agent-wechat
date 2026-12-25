//! Official Accounts protocol operations (`bizattrsync`, exact-ID discovery,
//! follow, custom menu clicks, and read-only subscribe-message queries).
//!
//! Each request uses the signed-in account's authenticated session and returns
//! only decoded public attributes or a typed error.

#[path = "official_accounts_menus.rs"]
mod menus;

pub use menus::{
    click_official_account_menu_request, decode_click_official_account_menu,
    decode_official_account_notices_reply, encode_official_account_notices_request,
    SubscribeMsgItem, SubscribeMsgReadAction, SubscribeMsgReply, CLICK_COMMAND_CGI,
    CLICK_COMMAND_PATH, SUBSCRIBE_MSG_CGI, SUBSCRIBE_MSG_PATH,
};

use crate::{
    errors::{Service, ServiceRejected},
    protobuf as p, wire, AccountState, ContactRpc, MAX_MESSAGE_BYTES,
};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::fmt;

pub(crate) const BIZ_ATTR_SYNC_CGI: u16 = 1075;
pub(crate) const BIZ_ATTR_SYNC_PATH: &str = "/cgi-bin/mmbiz-bin/bizattr/bizattrsync";

const MAX_USERNAME_BYTES: usize = 256;
const MAX_VERSION_BYTES: usize = 4096;
const MAX_ATTRIBUTES: usize = 256;
const MAX_ATTRIBUTE_TOTAL_BYTES: usize = 512 * 1024;

/// One key/value attribute returned by `bizattrsync`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BizAttrEntry {
    /// Attribute name (for example `NickName`, `Alias`, `Signature`, `MMBizMenu`).
    pub key: String,
    /// UTF-8 attribute value (plain text or JSON depending on `key`).
    pub value: String,
}

/// Decoded `bizattrsync` reply for one Official Account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BizAttrSyncReply {
    /// Opaque attribute version token returned by WeChat (`LastAttrVersion`).
    pub last_attr_version: Vec<u8>,
    /// Key/value attribute entries in wire order.
    pub attributes: Vec<BizAttrEntry>,
}

impl BizAttrSyncReply {
    /// Look up the first attribute with the exact key `name`.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|entry| entry.key == name)
            .map(|entry| entry.value.as_str())
    }
}

/// WeChat's reply about an Official Account could not be decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BizReplyInvalid;

impl fmt::Display for BizReplyInvalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("official_account_reply_invalid")
    }
}

impl std::error::Error for BizReplyInvalid {}

/// Encode a `bizattrsync` request for `biz_username`. Passing an empty
/// `last_attr_version` asks WeChat for the account's full attribute set.
pub(crate) fn encode_biz_attr_sync_request(
    account: &AccountState,
    biz_username: &str,
    last_attr_version: &[u8],
) -> Result<Vec<u8>> {
    ensure!(
        !biz_username.is_empty()
            && biz_username.len() <= MAX_USERNAME_BYTES
            && !biz_username
                .chars()
                .any(|c| c.is_control() || c.is_whitespace()),
        "invalid official account username"
    );
    ensure!(
        last_attr_version.len() <= MAX_VERSION_BYTES,
        "attribute version too large"
    );
    let base = wire::base_request(&account.device, account.uin, 0)?;
    biz_attr_sync_fields(&base, biz_username, last_attr_version)
}

fn biz_attr_sync_fields(
    base: &[u8],
    biz_username: &str,
    last_attr_version: &[u8],
) -> Result<Vec<u8>> {
    let mut parts = vec![p::bytes(1, base), p::bytes(2, biz_username.as_bytes())];
    parts.push(p::bytes(3, last_attr_version));
    p::message(&parts)
}

/// Decode a `bizattrsync` reply. A non-zero service status stays a
/// [`ServiceRejected`]; any wire decode failure becomes [`BizReplyInvalid`].
pub(crate) fn decode_biz_attr_sync_reply(raw: &[u8]) -> Result<BizAttrSyncReply> {
    decode_inner(raw).map_err(|error| {
        if ServiceRejected::find(&error).is_some() {
            error
        } else {
            anyhow::Error::new(BizReplyInvalid)
        }
    })
}

fn decode_inner(raw: &[u8]) -> Result<BizAttrSyncReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "reply too large");
    let fields = p::decode(raw)?;
    ServiceRejected::check(Service::Biz, p::base_code(&fields)?)?;
    let last_attr_version = p::optional_data(&fields, 2)?
        .map(<[u8]>::to_vec)
        .unwrap_or_default();
    ensure!(
        last_attr_version.len() <= MAX_VERSION_BYTES,
        "version token too large"
    );
    let mut attributes = Vec::new();
    let mut total_bytes = 0usize;
    for field in fields.iter().filter(|f| f.number == 3) {
        let p::Value::Bytes(entry_bytes) = &field.value else {
            anyhow::bail!("unexpected attribute entry wire type");
        };
        ensure!(attributes.len() < MAX_ATTRIBUTES, "too many attributes");
        let entry_fields = p::decode(entry_bytes)?;
        let Some(key_bytes) = p::optional_data(&entry_fields, 1)? else {
            continue;
        };
        let Ok(key) = std::str::from_utf8(key_bytes) else {
            continue;
        };
        if key.is_empty() {
            continue;
        }
        let value_bytes = p::optional_data(&entry_fields, 2)?.unwrap_or_default();
        // Skip unknown binary attributes rather than failing the whole reply.
        let Ok(value) = std::str::from_utf8(value_bytes) else {
            continue;
        };
        let key = key.to_owned();
        let value = value.to_owned();
        total_bytes = total_bytes
            .saturating_add(key.len())
            .saturating_add(value.len());
        ensure!(
            total_bytes <= MAX_ATTRIBUTE_TOTAL_BYTES,
            "attribute payload too large"
        );
        attributes.push(BizAttrEntry { key, value });
    }
    Ok(BizAttrSyncReply {
        last_attr_version,
        attributes,
    })
}

/// Public profile and private verification handle returned by Official Account search (CGI 106).
///
/// `username` (typically `v3_…@stranger`) and `ticket` (typically `v4_…@stranger`) are
/// account-bound secrets; never log or expose them directly in public API responses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfficialAccountSearchMatch {
    /// Opaque search target identity (`v3_…@stranger`) used for follow submission.
    pub username: String,
    /// Private antispam ticket (`v4_…@stranger`) used with `Scene = 3`. Never expose publicly.
    pub ticket: String,
    /// Display name returned by search (`NickName`).
    pub nickname: Option<String>,
    /// Public WeChat alias (`Alias`) when returned.
    pub alias: Option<String>,
    /// Account introduction (`Signature`) when returned.
    pub signature: Option<String>,
    /// Verification bitmask (`VerifyFlag`; bit `8` marks an Official Account).
    pub verify_flag: u32,
    /// Verification description (`VerifyInfo`) when returned.
    pub verify_info: Option<String>,
    /// Brand flag from `CustomizedInfo.BrandFlag`.
    pub brand_flag: u32,
    /// JSON external metadata (`CustomizedInfo.ExternalInfo`) including `ServiceType` and `MMBizMenu`.
    pub external_info: Option<String>,
    /// Brand info JSON (`CustomizedInfo.BrandInfo`) when returned.
    pub brand_info: Option<String>,
    /// Brand icon URL (`CustomizedInfo.BrandIconURL`) when returned.
    pub brand_icon_url: Option<String>,
    /// Large avatar URL when returned.
    pub big_head_url: Option<String>,
    /// Small avatar URL when returned.
    pub small_head_url: Option<String>,
}

/// Resolved target for following an Official Account via CGI 137 (`verifyuser`, `OpCode = 1`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FollowOfficialAccountTarget {
    /// Follow an account found via `searchcontact` (`Scene = 3`, ticket in `VerifyUser.3`).
    SearchMatch {
        /// Opaque identity returned by search (`v3_…@stranger`).
        username: String,
        /// Private antispam ticket returned by search (`v4_…@stranger`).
        ticket: String,
    },
    /// Follow a known Official Account username directly (`Scene = 33`, no ticket).
    DirectId {
        /// Canonical Official Account username (for example `gh_…`).
        username: String,
    },
}

/// Decoded reply to a `verifyuser` Official Account follow request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowOfficialAccountReply {
    /// Authenticated service response code (`0` when accepted).
    pub service_code: i32,
    /// Canonical username returned by WeChat in `VerifyUserResponse` field 2, when present.
    pub username: Option<String>,
}

fn bounded_text(value: &str, max: usize, allow_empty: bool) -> Result<()> {
    ensure!(
        (allow_empty || !value.trim().is_empty())
            && value.len() <= max
            && !value.chars().any(char::is_control),
        "invalid_official_account_input"
    );
    Ok(())
}

fn optional_utf8(fields: &[p::Field], number: u32, max: usize) -> Result<Option<String>> {
    let Some(bytes) = p::optional_data(fields, number)? else {
        return Ok(None);
    };
    if bytes.is_empty() || bytes.len() > max {
        return Ok(None);
    }
    Ok(std::str::from_utf8(bytes)
        .ok()
        .filter(|s| !s.is_empty())
        .map(str::to_owned))
}

fn optional_sk_utf8(fields: &[p::Field], number: u32, max: usize) -> Result<Option<String>> {
    let Some(bytes) = p::optional_data(fields, number)? else {
        return Ok(None);
    };
    let inner = p::decode(bytes)?;
    optional_utf8(&inner, 1, max)
}

/// Build an exact-ID Official Account discovery request (CGI 106 `/cgi-bin/micromsg-bin/searchcontact`).
///
/// Omits `SearchScene` (field 6): WeChat rejects Official Account lookups when `SearchScene = 1`.
pub fn search_official_account_request(state: &AccountState, query: &str) -> Result<ContactRpc> {
    bounded_text(query, 512, false)?;
    Ok(ContactRpc {
        cgi: 106,
        path: "/cgi-bin/micromsg-bin/searchcontact".into(),
        body: p::message(&[
            p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
            p::bytes(2, &p::bytes(1, query.as_bytes())),
        ])?,
    })
}

/// Decode an Official Account `searchcontact` reply.
pub fn decode_official_account_search(reply: &[u8]) -> Result<OfficialAccountSearchMatch> {
    ensure!(reply.len() <= MAX_MESSAGE_BYTES, "reply too large");
    let fields = p::decode(reply)?;
    ServiceRejected::check(Service::Contact, p::base_code(&fields)?)?;
    let username = optional_sk_utf8(&fields, 2, 512)?
        .ok_or_else(|| anyhow::anyhow!("missing_search_username"))?;
    ensure!(
        !username.chars().any(char::is_control) && !username.chars().any(char::is_whitespace),
        "invalid_search_username"
    );
    let ticket = optional_utf8(&fields, 30, 65536)?.unwrap_or_default();
    ensure!(
        !ticket.chars().any(char::is_control),
        "invalid_search_ticket"
    );
    let nickname = optional_sk_utf8(&fields, 3, 512)?;
    let signature = optional_utf8(&fields, 10, 4096)?;
    let verify_flag = p::optional(&fields, 12)?
        .and_then(|_| p::scalar(&fields, 12).ok())
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(0);
    let verify_info = optional_utf8(&fields, 13, 4096)?;
    let alias = optional_utf8(&fields, 26, 256)?;
    let big_head_url = optional_utf8(&fields, 27, 4096)?;
    let small_head_url = optional_utf8(&fields, 28, 4096)?;
    let mut brand_flag = 0u32;
    let mut external_info = None;
    let mut brand_info = None;
    let mut brand_icon_url = None;
    if let Some(custom_bytes) = p::optional_data(&fields, 24)? {
        if let Ok(custom) = p::decode(custom_bytes) {
            brand_flag = p::optional(&custom, 1)?
                .and_then(|_| p::scalar(&custom, 1).ok())
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(0);
            external_info = optional_utf8(&custom, 2, 256 * 1024)?;
            brand_info = optional_utf8(&custom, 3, 64 * 1024)?;
            brand_icon_url = optional_utf8(&custom, 4, 4096)?;
        }
    }
    Ok(OfficialAccountSearchMatch {
        username,
        ticket,
        nickname,
        alias,
        signature,
        verify_flag,
        verify_info,
        brand_flag,
        external_info,
        brand_info,
        brand_icon_url,
        big_head_url,
        small_head_url,
    })
}

/// Build an Official Account follow request (CGI 137 `/cgi-bin/micromsg-bin/verifyuser`, `OpCode = 1`).
pub fn follow_official_account_request(
    state: &AccountState,
    target: &FollowOfficialAccountTarget,
) -> Result<ContactRpc> {
    let (user_fields, scene): (Vec<Vec<u8>>, u32) = match target {
        FollowOfficialAccountTarget::SearchMatch { username, ticket } => {
            bounded_text(username, 512, false)?;
            bounded_text(ticket, 65536, false)?;
            let valid_domain = match username.split_once('@') {
                None => true,
                Some((head, "stranger")) => !head.is_empty() && !head.contains('@'),
                Some(_) => false,
            };
            ensure!(
                valid_domain && !username.chars().any(char::is_whitespace),
                "invalid_official_account_input"
            );
            (
                vec![
                    p::bytes(1, username.as_bytes()),
                    p::bytes(3, ticket.as_bytes()),
                ],
                3,
            )
        }
        FollowOfficialAccountTarget::DirectId { username } => {
            bounded_text(username, 256, false)?;
            ensure!(
                !username.contains('@') && !username.chars().any(char::is_whitespace),
                "invalid_official_account_input"
            );
            (vec![p::bytes(1, username.as_bytes())], 33)
        }
    };
    let user = p::message(&user_fields)?;
    Ok(ContactRpc {
        cgi: 137,
        path: "/cgi-bin/micromsg-bin/verifyuser".into(),
        body: p::message(&[
            p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
            p::uint(2, 1),
            p::uint(3, 1),
            p::bytes(4, &user),
            p::bytes(5, b""),
            p::uint(6, 1),
            p::bytes(7, &p::varint(scene.into())),
        ])?,
    })
}

/// Decode a `verifyuser` reply for following an Official Account, preserving the
/// server-returned canonical username (field 2) when present.
pub fn decode_follow_official_account(reply: &[u8]) -> Result<FollowOfficialAccountReply> {
    ensure!(reply.len() <= MAX_MESSAGE_BYTES, "reply too large");
    let fields = p::decode(reply)?;
    let service_code = p::base_code(&fields)?;
    ServiceRejected::check(Service::Contact, service_code)?;
    let username = optional_utf8(&fields, 2, 256)?;
    if let Some(ref name) = username {
        ensure!(
            !name.chars().any(char::is_control) && !name.chars().any(char::is_whitespace),
            "invalid_follow_username"
        );
    }
    Ok(FollowOfficialAccountReply {
        service_code,
        username,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_biz_attr_sync_request_fields() {
        let encoded =
            biz_attr_sync_fields(&[0xaa, 0xbb], "gh_synthetic_oa", &[0x01, 0x02]).unwrap();
        let fields = p::decode(&encoded).unwrap();
        assert_eq!(p::data(&fields, 1).unwrap(), &[0xaa, 0xbb]);
        assert_eq!(p::data(&fields, 2).unwrap(), b"gh_synthetic_oa");
        assert_eq!(p::data(&fields, 3).unwrap(), &[0x01, 0x02]);
    }

    #[test]
    fn decodes_independent_wire_spec_biz_attr_sync_reply() {
        // Independent hand-encoded protobuf wire bytes (not produced by our encoder):
        //   f1 (BaseResponse): 0a 02 08 00 (Ret = 0)
        //   f2 (LastAttrVersion): 12 03 76 31 30 ("v10")
        //   f3 (BizAttr): 1a 15 -> f1="NickName" (0a 08 4e69636b4e616d65), f2="Demo OA" (12 07 44656d6f204f41)
        //   f3 (BizAttr): 1a 13 -> f1="ServiceType" (0a 0b 5365727669636554797065), f2="1" (12 01 31)
        let raw = hex::decode(
            "0a020800\
             1203763130\
             1a130a084e69636b4e616d65120744656d6f204f41\
             1a100a0b5365727669636554797065120131",
        )
        .unwrap();
        let reply = decode_biz_attr_sync_reply(&raw).unwrap();
        assert_eq!(reply.last_attr_version, b"v10");
        assert_eq!(reply.attributes.len(), 2);
        assert_eq!(reply.get("NickName"), Some("Demo OA"));
        assert_eq!(reply.get("ServiceType"), Some("1"));
        assert_eq!(reply.get("Alias"), None);
    }

    #[test]
    fn rejects_nonzero_service_code_and_malformed_wire() {
        // Independent BaseResponse with Ret = -13 (sign-extended varint):
        let session_rejected = hex::decode("0a0b08f3ffffffffffffffff01").unwrap();
        let err = decode_biz_attr_sync_reply(&session_rejected).unwrap_err();
        let rejected = ServiceRejected::find(&err).expect("expected ServiceRejected");
        assert_eq!(rejected.service, Service::Biz);
        assert_eq!(rejected.code, -13);
        assert!(rejected.is_session_rejected());

        let invalid = decode_biz_attr_sync_reply(&[0xff, 0xff]).unwrap_err();
        assert!(invalid.is::<BizReplyInvalid>());
    }

    #[test]
    fn skips_non_utf8_binary_attributes_without_failing_reply() {
        // Independent hand-encoded reply with BaseResponse.Ret=0, one binary attribute
        // ("Bin" -> 0xff 0xfe), and one UTF-8 attribute ("NickName" -> "Demo").
        let raw = hex::decode(
            "0a020800\
             1a090a0342696e1202fffe\
             1a100a084e69636b4e616d65120444656d6f",
        )
        .unwrap();
        let reply = decode_biz_attr_sync_reply(&raw).unwrap();
        assert_eq!(reply.attributes.len(), 1);
        assert_eq!(reply.get("NickName"), Some("Demo"));
        assert_eq!(reply.get("Bin"), None);
    }

    pub(super) fn test_state() -> AccountState {
        AccountState {
            schema: 1,
            device: crate::DeviceProfile {
                device_id: vec![1; 16],
                device_type: "UnifiedPCLinux synthetic x86_64".into(),
                client_version: -227271398,
            },
            uin: 123,
            own_username: "self".into(),
            cookie: vec![],
            session_key: vec![6; 16],
            request_key: vec![7; 24],
            response_key: vec![8; 24],
            auto_auth_key: vec![],
            key_info: vec![],
            database_password: vec![],
            auth_snapshot: crate::AuthSnapshot::default(),
            long_host: "long.weixin.qq.com".into(),
            short_host: "short.weixin.qq.com".into(),
        }
    }

    #[test]
    fn oa_search_omits_scene_and_decodes_independent_wire_reply() {
        let req = search_official_account_request(&test_state(), "demo-oa").unwrap();
        assert_eq!(
            (req.cgi, req.path.as_str()),
            (106, "/cgi-bin/micromsg-bin/searchcontact")
        );
        let req_fields = p::decode(&req.body).unwrap();
        assert!(p::optional(&req_fields, 6).unwrap().is_none());

        // Independent hand-encoded SearchContactResponse (not produced by our encoder):
        //   f1 BaseResponse: Ret=0 (0a020800)
        //   f2 UserName SKBuiltinString: "v3_abc@stranger" (12110a0f76335f61626340737472616e676572)
        //   f3 NickName SKBuiltinString: "Demo OA" (1a090a0744656d6f204f41)
        //   f10 Signature: "Brief" (52054272696566)
        //   f12 VerifyFlag: 24 (6018)
        //   f13 VerifyInfo: "Org" (6a034f7267)
        //   f24 CustomizedInfo: f1=1, f2="{\"ServiceType\":0}" (c20115080112117b225365727669636554797065223a307d)
        //   f26 Alias: "demo-oa" (d2010764656d6f2d6f61)
        //   f30 AntispamTicket: "v4_tkt@stranger" (f2010f76345f746b7440737472616e676572)
        let raw = hex::decode(
            "0a020800\
             12110a0f76335f61626340737472616e676572\
             1a090a0744656d6f204f41\
             52054272696566\
             6018\
             6a034f7267\
             c20115080112117b225365727669636554797065223a307d\
             d2010764656d6f2d6f61\
             f2010f76345f746b7440737472616e676572",
        )
        .unwrap();
        let found = decode_official_account_search(&raw).unwrap();
        assert_eq!(found.username, "v3_abc@stranger");
        assert_eq!(found.ticket, "v4_tkt@stranger");
        assert_eq!(found.nickname.as_deref(), Some("Demo OA"));
        assert_eq!(found.alias.as_deref(), Some("demo-oa"));
        assert_eq!(found.signature.as_deref(), Some("Brief"));
        assert_eq!(found.verify_flag, 24);
        assert_eq!(found.verify_info.as_deref(), Some("Org"));
        assert_eq!(found.brand_flag, 1);
        assert_eq!(found.external_info.as_deref(), Some("{\"ServiceType\":0}"));
    }

    #[test]
    fn oa_follow_encodes_both_paths_and_decodes_independent_reply() {
        let state = test_state();
        let by_search = follow_official_account_request(
            &state,
            &FollowOfficialAccountTarget::SearchMatch {
                username: "v3_abc@stranger".into(),
                ticket: "v4_tkt@stranger".into(),
            },
        )
        .unwrap();
        assert_eq!(
            (by_search.cgi, by_search.path.as_str()),
            (137, "/cgi-bin/micromsg-bin/verifyuser")
        );
        let f = p::decode(&by_search.body).unwrap();
        assert_eq!(p::scalar(&f, 2).unwrap(), 1);
        let u = p::decode(p::data(&f, 4).unwrap()).unwrap();
        assert_eq!(p::data(&u, 1).unwrap(), b"v3_abc@stranger");
        assert_eq!(p::data(&u, 3).unwrap(), b"v4_tkt@stranger");
        assert!(p::optional(&u, 2).unwrap().is_none());
        assert_eq!(p::data(&f, 7).unwrap(), [3]);

        let direct = follow_official_account_request(
            &state,
            &FollowOfficialAccountTarget::DirectId {
                username: "gh_demo".into(),
            },
        )
        .unwrap();
        let f = p::decode(&direct.body).unwrap();
        assert_eq!(p::scalar(&f, 2).unwrap(), 1);
        let u = p::decode(p::data(&f, 4).unwrap()).unwrap();
        assert_eq!(p::data(&u, 1).unwrap(), b"gh_demo");
        assert!(p::optional(&u, 3).unwrap().is_none());
        assert_eq!(p::data(&f, 7).unwrap(), [33]);

        // Independent hand-encoded VerifyUserResponse: f1 BaseResponse Ret=0, f2="gh_demo"
        let reply_raw = hex::decode("0a020800120767685f64656d6f").unwrap();
        let decoded = decode_follow_official_account(&reply_raw).unwrap();
        assert_eq!(decoded.service_code, 0);
        assert_eq!(decoded.username.as_deref(), Some("gh_demo"));
    }
}
