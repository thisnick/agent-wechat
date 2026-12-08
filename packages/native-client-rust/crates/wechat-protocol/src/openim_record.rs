//! The full `micromsg.OpenIMContact` record. Command 400 of both WeCom sync
//! streams and the CGI 881 reply carry it, and Linux 4.1.13.26 converts both
//! with one function (`ConvertOpenIMContactToContact`) into a whole `contact`
//! row: there is no field-by-field merge.
use super::MAX_URL_BYTES;
use super::{optional_text, reply_contact, MAX_ID_BYTES, MAX_LABEL_BYTES, MAX_TICKET_BYTES};
use crate::protobuf as p;
use anyhow::{anyhow, bail, ensure, Result};
use serde::{Deserialize, Serialize};

/// Longest custom-info JSON text accepted in one record.
pub const MAX_CUSTOM_INFO_BYTES: usize = 64 * 1024;

/// `OpenIMContactCustomInfo` (record field 12): the custom lines a WeCom
/// profile shows, as JSON text that Linux stores unchanged.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenImCustomInfo {
    /// Field 1 as sent; 0 when absent.
    pub visible: u32,
    /// Field 2: the JSON text, kept verbatim; empty when absent.
    pub detail: String,
}

/// One WeCom contact with every field the Linux converter keeps. Absent text
/// is empty and absent numbers are 0, as in the row Linux writes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenImContactRecord {
    /// Field 1: the `@openim` username.
    pub username: String,
    /// Field 2: nickname.
    pub nickname: String,
    /// Field 3: contact flags; bit 0 marks a saved contact.
    pub flag: u32,
    /// Field 4: this account's remark for the person.
    pub remark: String,
    /// Field 5: large avatar URL.
    pub large_avatar_url: String,
    /// Field 6: small avatar URL.
    pub small_avatar_url: String,
    /// Field 8: nickname pinyin initials.
    pub nickname_initials: String,
    /// Field 9: nickname full pinyin.
    pub nickname_pinyin: String,
    /// Field 10: remark pinyin initials.
    pub remark_initials: String,
    /// Field 11: remark full pinyin.
    pub remark_pinyin: String,
    /// Field 12: custom profile lines, when present.
    pub custom_info: Option<OpenImCustomInfo>,
    /// Field 13: the anti-spam ticket that adding or accepting this person needs.
    pub antispam_ticket: String,
    /// Field 14: WeCom application ID, the key for company labels.
    pub app_id: String,
    /// Field 15: sex, 1 male and 2 female; any other value is not shown.
    pub sex: u32,
    /// Field 16: wording ID of the company label.
    pub desc_wording_id: String,
    /// Field 17: the person's Channels (Finder) username.
    pub finder_username: String,
    /// Low 32 bits of field 21, which Linux stores as the extension flag.
    pub ext_flag: u32,
}

impl OpenImContactRecord {
    /// Whether field 3 marks this person as a saved contact.
    pub fn is_friend(&self) -> bool {
        self.flag & 1 != 0
    }

    /// The `contact.local_type` Linux stores: 5 for a saved WeCom contact and
    /// 6 for anyone else.
    pub fn local_type(&self) -> u32 {
        6 - (self.flag & 1)
    }
}

/// A WeCom username as the sync streams name one: any non-empty identity
/// ending in `@openim`, including customer-service (`@kefu.openim`) IDs.
pub(super) fn openim_username(value: &str) -> bool {
    value.len() <= MAX_ID_BYTES
        && value
            .strip_suffix("@openim")
            .or_else(|| value.strip_suffix("@kefu.openim"))
            .is_some_and(|rest| !rest.is_empty())
        && !value.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn text(fields: &[p::Field], number: u32, max: usize) -> Result<String> {
    Ok(optional_text(fields, number, max)?.unwrap_or_default())
}

fn number(fields: &[p::Field], number: u32) -> Result<u64> {
    match p::optional(fields, number)? {
        None => Ok(0),
        Some(p::Value::Varint(value)) => Ok(*value),
        Some(_) => bail!("Invalid OpenIM number field {number}"),
    }
}

fn small(fields: &[p::Field], field: u32) -> Result<u32> {
    Ok(u32::try_from(number(fields, field)?)?)
}

fn custom_info(fields: &[p::Field]) -> Result<Option<OpenImCustomInfo>> {
    let Some(raw) = p::optional_data(fields, 12)? else {
        return Ok(None);
    };
    let info = p::decode(raw)?;
    Ok(Some(OpenImCustomInfo {
        visible: small(&info, 1)?,
        detail: text(&info, 2, MAX_CUSTOM_INFO_BYTES)?,
    }))
}

fn record(fields: &[p::Field]) -> Result<OpenImContactRecord> {
    let username = text(fields, 1, MAX_ID_BYTES)?;
    ensure!(openim_username(&username), "Invalid OpenIM identity");
    Ok(OpenImContactRecord {
        username,
        nickname: text(fields, 2, MAX_LABEL_BYTES)?,
        flag: small(fields, 3)?,
        remark: text(fields, 4, MAX_LABEL_BYTES)?,
        large_avatar_url: text(fields, 5, MAX_URL_BYTES)?,
        small_avatar_url: text(fields, 6, MAX_URL_BYTES)?,
        nickname_initials: text(fields, 8, MAX_LABEL_BYTES)?,
        nickname_pinyin: text(fields, 9, MAX_LABEL_BYTES)?,
        remark_initials: text(fields, 10, MAX_LABEL_BYTES)?,
        remark_pinyin: text(fields, 11, MAX_LABEL_BYTES)?,
        custom_info: custom_info(fields)?,
        antispam_ticket: text(fields, 13, MAX_TICKET_BYTES)?,
        app_id: text(fields, 14, MAX_LABEL_BYTES)?,
        sex: small(fields, 15)?,
        desc_wording_id: text(fields, 16, MAX_LABEL_BYTES)?,
        finder_username: text(fields, 17, MAX_LABEL_BYTES)?,
        // Linux keeps the low 32 bits of this 64-bit field.
        ext_flag: number(fields, 21)? as u32,
    })
}

/// Decode one standalone `micromsg.OpenIMContact` (a command 400 payload).
pub fn decode_contact_record(raw: &[u8]) -> Result<OpenImContactRecord> {
    record(&p::decode(raw)?)
}

/// Decode an accepted CGI 881 reply into the full record, requiring the exact
/// requested identity. A rejection is an [`crate::OpenImServiceError`].
pub fn decode_contact_reply(raw: &[u8], requested_username: &str) -> Result<OpenImContactRecord> {
    let contact = record(&reply_contact(raw, requested_username)?)?;
    if contact.username != requested_username {
        return Err(anyhow!("OpenIM contact identity mismatch"));
    }
    Ok(contact)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Hand-written from the Linux 4.1.13.26 `OpenIMContact` schema in the
    // static report (fields 1-21); values are made up. Field 3 = 1, field 12 =
    // {1: 1, 2: "{}"}, field 15 = 2, field 21 = 2^32 + 5, unknown field 19.
    const RECORD: &str = concat!(
        "0a0a616263406f70656e696d", // 1: "abc@openim"
        "1203416e6e",               // 2: "Ann"
        "1801",                     // 3: 1
        "2202526d",                 // 4: "Rm"
        "2a014c",                   // 5: "L"
        "320153",                   // 6: "S"
        "420161",                   // 8: "a"
        "4a03616e6e",               // 9: "ann"
        "520172",                   // 10: "r"
        "5a02726d",                 // 11: "rm"
        "6206080112027b7d",         // 12: {1: 1, 2: "{}"}
        "6a027631",                 // 13: "v1"
        "720477783031",             // 14: "wx01"
        "7802",                     // 15: 2
        "820103773031",             // 16: "w01"
        "8a01026631",               // 17: "f1"
        "9a01017a",                 // 19: "z" (unused by the converter)
        "a8018580808010",           // 21: 2^32 + 5
    );

    #[test]
    fn record_reads_every_field_the_converter_keeps() {
        let record = decode_contact_record(&hex::decode(RECORD).unwrap()).unwrap();
        assert_eq!(record.username, "abc@openim");
        assert_eq!(record.nickname, "Ann");
        assert_eq!(record.flag, 1);
        assert!(record.is_friend());
        assert_eq!(record.local_type(), 5);
        assert_eq!(record.remark, "Rm");
        assert_eq!(
            (
                record.large_avatar_url.as_str(),
                record.small_avatar_url.as_str()
            ),
            ("L", "S")
        );
        assert_eq!(
            (
                record.nickname_initials.as_str(),
                record.nickname_pinyin.as_str(),
                record.remark_initials.as_str(),
                record.remark_pinyin.as_str()
            ),
            ("a", "ann", "r", "rm")
        );
        assert_eq!(
            record.custom_info,
            Some(OpenImCustomInfo {
                visible: 1,
                detail: "{}".into()
            })
        );
        assert_eq!(record.antispam_ticket, "v1");
        assert_eq!(record.app_id, "wx01");
        assert_eq!(record.sex, 2);
        assert_eq!(record.desc_wording_id, "w01");
        assert_eq!(record.finder_username, "f1");
        assert_eq!(record.ext_flag, 5);
    }

    #[test]
    fn absent_fields_are_empty_and_non_friends_get_local_type_6() {
        let record =
            decode_contact_record(&hex::decode("0a0a616263406f70656e696d1802").unwrap()).unwrap();
        assert_eq!(record.flag, 2);
        assert!(!record.is_friend());
        assert_eq!(record.local_type(), 6);
        assert!(record.nickname.is_empty() && record.custom_info.is_none());
        assert_eq!(record.sex, 0);
    }

    #[test]
    fn records_need_a_wecom_identity_and_well_typed_fields() {
        // No username, an ordinary ID, and field 3 sent as bytes.
        for raw in [
            "1203416e6e",
            "0a04777869641801",
            "0a0a616263406f70656e696d1a0131",
        ] {
            assert!(
                decode_contact_record(&hex::decode(raw).unwrap()).is_err(),
                "{raw}"
            );
        }
        assert!(openim_username("x@kefu.openim"));
        assert!(!openim_username("@openim"));
    }

    #[test]
    fn the_881_reply_decodes_to_the_full_record_for_the_requested_identity() {
        let record = hex::decode(RECORD).unwrap();
        let reply = p::message(&[p::int32(1, 0), p::bytes(2, &record)]).unwrap();
        assert_eq!(
            decode_contact_reply(&reply, "abc@openim").unwrap().app_id,
            "wx01"
        );
        assert!(decode_contact_reply(&reply, "other@openim").is_err());
        let rejected = p::message(&[p::int32(1, -1)]).unwrap();
        let error = decode_contact_reply(&rejected, "abc@openim").unwrap_err();
        assert_eq!(
            error
                .downcast_ref::<crate::OpenImServiceError>()
                .unwrap()
                .service_code,
            -1
        );
    }
}
