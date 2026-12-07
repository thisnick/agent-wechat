//! Parse verified business contacts once for downstream projection and display.
use crate::{protobuf as p, wire::ContactRecord};
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

/// The retained business contact data from an authenticated record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BusinessContactMetadata {
    /// Explicit service subtype; absence is not proof of a public account.
    pub service_type: Option<i32>,
    /// Connector message type flag from external info.
    pub accept_type: i32,
    /// Enterprise child type identifier.
    pub child_type: i32,
    /// Brand flag from `CustomizedInfo` field 1.
    pub brand_flag: u32,
    /// Enterprise home URL, when present.
    pub home_url: String,
    /// Raw JSON `ExternalInfo` string (`CustomizedInfo` field 2).
    pub external_info: String,
    /// Raw `BrandInfo` string (`CustomizedInfo` field 3).
    pub brand_info: String,
    /// Brand icon URL (`CustomizedInfo` field 4).
    pub brand_icon_url: String,
    /// Brand list string (`ModContact` field 41).
    pub brand_list: String,
    /// Enterprise parent organization identifier, when present.
    pub belong: String,
}

const MAX_BUSINESS_TEXT: usize = 256 * 1024;

fn string(fields: &[p::Field], number: u32) -> Result<String> {
    let Some(bytes) = p::optional_data(fields, number)? else {
        return Ok(String::new());
    };
    if bytes.len() > MAX_BUSINESS_TEXT {
        bail!("business_metadata_capacity_exceeded");
    }
    Ok(std::str::from_utf8(bytes)?.to_owned())
}

/// Ordinary contact updates carry a complete business record when admitted by
/// the incoming verification flag (`ModContact` field 24 bit `0x8`).
/// Missing optional metadata uses its defaults.
pub fn business_contact_metadata(
    record: &ContactRecord,
) -> Result<Option<BusinessContactMetadata>> {
    let fields = p::decode(&record.raw)?;
    let verify = match p::optional(&fields, 24)? {
        Some(p::Value::Varint(value)) => u32::try_from(*value)?,
        Some(_) => bail!("invalid_business_metadata"),
        None => return Ok(None),
    };
    if verify & 8 == 0 {
        return Ok(None);
    }
    let mut patch = BusinessContactMetadata {
        service_type: None,
        accept_type: 0,
        child_type: 0,
        brand_flag: 0,
        home_url: String::new(),
        external_info: String::new(),
        brand_info: String::new(),
        brand_icon_url: String::new(),
        brand_list: string(&fields, 41)?,
        belong: String::new(),
    };
    if let Some(bytes) = p::optional_data(&fields, 42)? {
        let customized = p::decode(bytes)?;
        patch.brand_flag = match p::optional(&customized, 1)? {
            Some(p::Value::Varint(value)) => u32::try_from(*value)?,
            Some(_) => bail!("invalid_business_metadata"),
            None => 0,
        };
        patch.external_info = string(&customized, 2)?;
        patch.brand_info = string(&customized, 3)?;
        patch.brand_icon_url = string(&customized, 4)?;
    }
    if let Ok(serde_json::Value::Object(object)) = serde_json::from_str(&patch.external_info) {
        let integer = |object: &serde_json::Map<String, serde_json::Value>, key| {
            object
                .get(key)
                .and_then(serde_json::Value::as_i64)
                .and_then(|value| i32::try_from(value).ok())
                .unwrap_or(0)
        };
        patch.service_type = object
            .get("ServiceType")
            .and_then(serde_json::Value::as_i64)
            .and_then(|value| i32::try_from(value).ok());
        patch.accept_type = integer(&object, "ConnectorMsgType");
        if let Some(serde_json::Value::Object(enterprise)) = object.get("EnterpriseBizInfo") {
            patch.child_type = integer(enterprise, "child_type");
            patch.belong = enterprise
                .get("belong")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .into();
            patch.home_url = enterprise
                .get("home_url")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .into();
        }
    }
    Ok(Some(patch))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_verified_business_metadata_and_skips_unverified_records() {
        let unverified = ContactRecord {
            username: "gh_example".into(),
            nickname: None,
            remark: None,
            alias: None,
            large_avatar_url: None,
            small_avatar_url: None,
            raw: p::message(&[p::uint(24, 0)]).unwrap(),
        };
        assert_eq!(business_contact_metadata(&unverified).unwrap(), None);

        let ext_json = r#"{"ServiceType":1,"ConnectorMsgType":2,"EnterpriseBizInfo":{"child_type":3,"belong":"corp_a","home_url":"https://example.invalid"}}"#;
        let customized = p::message(&[
            p::uint(1, 7),
            p::bytes(2, ext_json.as_bytes()),
            p::bytes(3, b"brand"),
            p::bytes(4, b"https://icon.invalid"),
        ])
        .unwrap();
        let verified = ContactRecord {
            username: "gh_example".into(),
            nickname: None,
            remark: None,
            alias: None,
            large_avatar_url: None,
            small_avatar_url: None,
            raw: p::message(&[
                p::uint(24, 8),
                p::bytes(41, b"list"),
                p::bytes(42, &customized),
            ])
            .unwrap(),
        };
        let meta = business_contact_metadata(&verified).unwrap().unwrap();
        assert_eq!(meta.service_type, Some(1));
        assert_eq!(meta.accept_type, 2);
        assert_eq!(meta.child_type, 3);
        assert_eq!(meta.brand_flag, 7);
        assert_eq!(meta.belong, "corp_a");
        assert_eq!(meta.home_url, "https://example.invalid");
        assert_eq!(meta.brand_list, "list");
    }
}
