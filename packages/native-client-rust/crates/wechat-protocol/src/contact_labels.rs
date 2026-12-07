//! Contact label (CGI 639) and deleted-contact helpers.

use crate::{
    protobuf as p, transport::MaybeSend, wire, AccountState, ContactRecord, NativeClient, Service,
    ServiceRejected, MAX_MESSAGE_BYTES,
};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::HashSet;

/// One saved contact label returned by `/cgi-bin/micromsg-bin/getcontactlabellist`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactLabel {
    /// Numeric server-assigned contact label identifier.
    pub id: u32,
    /// Human-readable label name.
    pub name: String,
}

/// Extract deduplicated numeric label IDs from field 61 of a `ContactRecord`.
pub fn label_ids(record: &ContactRecord) -> Result<Vec<u32>> {
    let f = p::decode(&record.raw)?;
    let Some(bytes) = p::optional_data(&f, 61)? else {
        return Ok(Vec::new());
    };
    let raw = std::str::from_utf8(bytes)?;
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for token in raw.split(',') {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(id) = trimmed.parse::<u32>() else {
            continue;
        };
        if id != 0 && seen.insert(id) {
            out.push(id);
            if out.len() >= 256 {
                break;
            }
        }
    }
    Ok(out)
}

/// Build a CGI 639 (`/cgi-bin/micromsg-bin/getcontactlabellist`) request body.
pub fn contact_label_list_request(state: &AccountState) -> Result<Vec<u8>> {
    p::message(&[p::bytes(
        1,
        &wire::base_request(&state.device, state.uin, 0)?,
    )])
}

/// Decode a CGI 639 (`/cgi-bin/micromsg-bin/getcontactlabellist`) response body.
pub fn decode_contact_label_list(input: &[u8]) -> Result<Vec<ContactLabel>> {
    ensure!(
        input.len() <= MAX_MESSAGE_BYTES,
        "Contact label response exceeds bound"
    );
    let f = p::decode(input)?;
    let code = p::base_code(&f)?;
    ServiceRejected::check(Service::Contact, code)?;
    let declared = p::optional(&f, 2)?
        .map(|v| match v {
            p::Value::Varint(n) => Ok(u32::try_from(*n)?),
            _ => anyhow::bail!("Invalid contact label count"),
        })
        .transpose()?;
    let mut labels = Vec::new();
    let mut seen = HashSet::new();
    let mut slot_count = 0usize;
    for field in f.iter().filter(|field| field.number == 3) {
        let p::Value::Bytes(raw) = &field.value else {
            anyhow::bail!("Invalid contact label entry");
        };
        slot_count += 1;
        ensure!(slot_count <= 4096, "Too many contact labels");
        let pair = p::decode(raw)?;
        let name = p::optional_data(&pair, 1)?
            .map(std::str::from_utf8)
            .transpose()?
            .unwrap_or_default()
            .to_owned();
        let id = u32::try_from(p::scalar(&pair, 2)?)?;
        if id == 0 || name.trim().is_empty() || name.len() > 512 {
            continue;
        }
        if seen.insert(id) {
            labels.push(ContactLabel { id, name });
        }
    }
    if let Some(count) = declared {
        ensure!(count as usize == slot_count, "Contact label count mismatch");
    }
    Ok(labels)
}

impl NativeClient {
    /// Fetch saved contact labels through CGI 639 (`/cgi-bin/micromsg-bin/getcontactlabellist`).
    pub async fn contact_labels_guarded<F>(&self, before_submit: F) -> Result<Vec<ContactLabel>>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
    {
        self.account_single_rpc_guarded(
            |state| {
                Ok((
                    639,
                    Cow::Borrowed("/cgi-bin/micromsg-bin/getcontactlabellist"),
                    contact_label_list_request(state)?,
                ))
            },
            |_, reply| decode_contact_label_list(&reply),
            before_submit,
        )
        .await
    }
}

/// Decode the identity in an authenticated DelContact (sync command 4).
pub fn decode_deleted_contact(payload: &[u8]) -> Result<String> {
    let fields = p::decode(payload)?;
    let nested = p::decode(p::data(&fields, 1)?)?;
    let username = std::str::from_utf8(p::data(&nested, 1)?)?.to_string();
    ensure!(
        !username.is_empty() && username.len() <= 512 && !username.chars().any(char::is_control),
        "Invalid deleted contact identity"
    );
    Ok(username)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_raw_wire_contact_label_list_and_filters_empty() {
        // BaseResponse { ret = 0 }, count = 1, label { name = "VIP", id = 7 }
        let raw_reply: &[u8] = &[
            0x0a, 0x02, 0x08, 0x00, // field 1: BaseResponse { ret = 0 }
            0x10, 0x01, // field 2: count = 1
            0x1a, 0x07, // field 3: label entry (len 7)
            0x0a, 0x03, b'V', b'I', b'P', // name = "VIP"
            0x10, 0x07, // id = 7
        ];
        let labels = decode_contact_label_list(raw_reply).unwrap();
        assert_eq!(
            labels,
            vec![ContactLabel {
                id: 7,
                name: "VIP".to_string(),
            }]
        );
    }

    #[test]
    fn label_ids_and_deleted_contact_roundtrip() {
        let record = ContactRecord {
            username: "wxid_friend".into(),
            nickname: None,
            remark: None,
            alias: None,
            large_avatar_url: None,
            small_avatar_url: None,
            raw: p::message(&[p::bytes(61, b" 12, 0, bad, 34 ,12 ")]).unwrap(),
        };
        assert_eq!(label_ids(&record).unwrap(), vec![12, 34]);

        let deleted = p::message(&[p::bytes(
            1,
            &p::message(&[p::bytes(1, b"wxid_removed")]).unwrap(),
        )])
        .unwrap();
        assert_eq!(decode_deleted_contact(&deleted).unwrap(), "wxid_removed");
    }
}
