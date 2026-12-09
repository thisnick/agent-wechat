//! Starring and blocking an ordinary contact, as Linux 4.1.13.26 does: one
//! operation-log write (CGI 681, opcode 2, `OpModContact`) carrying the
//! contact's complete current `ModContact` with one `contact.flag` bit
//! changed. Linux builds both from the same full-contact writer it uses for
//! a remark; WeCom (`@openim`) people use [`crate::openim::OpenImOplog`]
//! instead, and groups can't be starred or blocked.
use super::*;
use crate::protobuf as p;
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

/// A contact setting kept as one `contact.flag` bit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContactMark {
    /// Starred (Linux `SetContactStar`): bit `0x40`.
    Star,
    /// Blocked, on the blacklist (Linux `SetContactBlacklist`): bit `0x08`.
    Block,
}

impl ContactMark {
    /// The `contact.flag` bit that holds this setting.
    pub fn bit(self) -> u32 {
        match self {
            Self::Star => 0x40,
            Self::Block => 0x08,
        }
    }
}

/// The current `contact.flag` of a fresh exact lookup, checked as a
/// full-contact write needs it: a complete snapshot of an ordinary saved
/// contact whose flags WeChat sent whole.
fn ordinary_contact_flag(record: &ContactRecord) -> Result<u32> {
    ordinary_identity(&record.username)?;
    ensure!(!record.username.contains('@'), "ordinary_contact_required");
    ensure!(
        wire::decode_contact_record(&record.raw)?.username == record.username,
        "contact_identity_mismatch"
    );
    let fields = p::decode(&record.raw)?;
    for number in 1..=14 {
        ensure!(
            p::optional(&fields, number)?.is_some(),
            "contact_snapshot_incomplete"
        );
    }
    ensure!(
        p::scalar(&fields, 7)? == u64::from(u32::MAX)
            && !controlled_contact_fields(&record.raw)?.contains(&8),
        "contact_flags_unresolved"
    );
    let flag = u32::try_from(p::scalar(&fields, 8)?)?;
    ensure!(flag & 1 != 0, "ordinary_contact_required");
    Ok(flag)
}

/// Build Linux's star or block write for an ordinary contact: the complete
/// `ModContact` from `record`, which must be WeChat's current copy, with only
/// the setting's bit in field 8 changed. Every other field is copied byte for
/// byte. `None` when the bit already matches, so nothing needs sending.
pub fn contact_mark_request(
    record: &ContactRecord,
    mark: ContactMark,
    on: bool,
) -> Result<Option<ContactRpc>> {
    let flag = ordinary_contact_flag(record)?;
    let new_flag = (flag & !mark.bit()) | if on { mark.bit() } else { 0 };
    if new_flag == flag {
        return Ok(None);
    }
    let payload = p::rewrite_fields(&record.raw, |number| {
        (number == 8).then(|| p::uint(8, new_flag.into()))
    })?;
    let item = p::message(&[p::uint(1, 2), p::bytes(2, &p::buffer(&payload))])?;
    Ok(Some(ContactRpc {
        cgi: 681,
        path: "/cgi-bin/micromsg-bin/oplog".into(),
        body: p::bytes(1, &p::message(&[p::uint(1, 1), p::bytes(2, &item)])?),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up complete `ModContact` for "peer", written out by hand rather
    /// than with our encoder: fields 1-4 empty strings except the username,
    /// 5 = 0, 6 = an empty buffer, 7 = 0xffffffff, 8 = `flag`, 9 = 0, 10-12
    /// empty strings, 13 = 0, 14 = 0.
    fn record(flag: &str) -> ContactRecord {
        let raw = hex::decode(format!(
            "0a060a047065657212020a001a020a0022020a00280032040800120038ffffffff0f40{flag}\
             480052020a005a020a0062020a0068007000"
        ))
        .unwrap();
        wire::decode_contact_record(&raw).unwrap()
    }

    /// The whole oplog request, also by hand: `{1: {1: 1, 2: {1: 2, 2: {1:
    /// len, 2: record}}}}`.
    fn request(flag: &str) -> Vec<u8> {
        hex::decode(format!(
            "0a420801123e0802123a083612360a060a047065657212020a001a020a0022020a00\
             280032040800120038ffffffff0f40{flag}480052020a005a020a0062020a0068007000"
        ))
        .unwrap()
    }

    #[test]
    fn star_and_block_change_only_their_bit_in_field_8() {
        let star = contact_mark_request(&record("01"), ContactMark::Star, true)
            .unwrap()
            .unwrap();
        assert_eq!(
            (star.cgi, star.path.as_str()),
            (681, "/cgi-bin/micromsg-bin/oplog")
        );
        assert_eq!(star.body, request("41"));
        let block = contact_mark_request(&record("01"), ContactMark::Block, true)
            .unwrap()
            .unwrap();
        assert_eq!(block.body, request("09"));
        // Unstarring clears the bit; an unchanged bit sends nothing.
        let unstar = contact_mark_request(&record("41"), ContactMark::Star, false)
            .unwrap()
            .unwrap();
        assert_eq!(unstar.body, request("01"));
        assert!(contact_mark_request(&record("41"), ContactMark::Star, true)
            .unwrap()
            .is_none());
        assert!(
            contact_mark_request(&record("01"), ContactMark::Block, false)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn only_saved_ordinary_contacts_with_whole_flags_are_written() {
        let error = contact_mark_request(&record("00"), ContactMark::Star, true)
            .err()
            .unwrap();
        assert_eq!(error.to_string(), "ordinary_contact_required");
        for username in ["room@chatroom", "a@openim"] {
            let mut other = record("01");
            other.username = username.into();
            assert!(contact_mark_request(&other, ContactMark::Block, true).is_err());
        }
    }
}
