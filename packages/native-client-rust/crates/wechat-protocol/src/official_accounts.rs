//! Official Accounts protocol operations (`bizattrsync`).
//!
//! Each request uses the signed-in account's authenticated session and returns
//! only decoded public attributes or a typed error.

use crate::{
    errors::{Service, ServiceRejected},
    protobuf as p, wire, AccountState, MAX_MESSAGE_BYTES,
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
}
