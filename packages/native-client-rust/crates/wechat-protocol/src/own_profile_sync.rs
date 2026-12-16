//! Pure-Rust decoders for NewSync own-profile server-push commands:
//!
//! - Command `1` (`ModUserInfo`): selective self-profile updates gated by
//!   `BitFlag` (`0x01` alias, `0x02` nickname, `0x80` person card: sex,
//!   signature, country, province, city).
//! - Command `35` (`ModUserImg`): updated self avatar URLs (`BigHeadImgUrl`,
//!   `SmallHeadImgUrl`) and `ImgMd5`.
//! - Command `44` (`UserInfoExt`): extended own-profile metadata (`SnsUserInfo`
//!   Moments cover reference, avatar URLs, `PatSuffix` and `PatSuffixVersion`)
//!   with explicit wire field presence so partial updates preserve omitted fields.
use super::{
    optional_sk_text, optional_text, optional_u32, optional_u64, OwnMomentsProfile,
    OwnProfileGender,
};
use crate::protobuf as p;
use anyhow::{bail, Result};

/// `ModUserInfo` `BitFlag` bit (`0x01`) authorizing an `Alias` update.
pub const MOD_USER_INFO_BIT_ALIAS: u32 = 0x01;
/// `ModUserInfo` `BitFlag` bit (`0x02`) authorizing a `NickName` update.
pub const MOD_USER_INFO_BIT_NICKNAME: u32 = 0x02;
/// `ModUserInfo` `BitFlag` bit (`0x80`) authorizing a person-card update
/// (`Sex`, `Signature`, `Country`, `Province`, `City`).
pub const MOD_USER_INFO_BIT_PERSON_CARD: u32 = 0x80;

/// Person-card fields updated together when `ModUserInfo.BitFlag & 0x80` is set.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ModUserInfoPersonCard {
    /// Gender (`Sex`, field 10).
    pub gender: OwnProfileGender,
    /// Country (`Country`, field 38), empty when cleared.
    pub country: String,
    /// Province or state (`Province`, field 11), empty when cleared.
    pub province: String,
    /// City (`City`, field 12), empty when cleared.
    pub city: String,
    /// Personal signature / "What's Up" (`Signature`, field 13), empty when cleared.
    pub signature: String,
}

/// Decoded NewSync command `1` (`ModUserInfo`) self-profile update.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ModUserInfoSync {
    /// Raw `BitFlag` mask (field 1).
    pub bit_flag: u32,
    /// Optional `UserName` (field 2, `SKBuiltinString_t`), empty when omitted.
    pub username: String,
    /// Updated display nickname (field 3) when `BitFlag & 0x02` and a non-empty
    /// wire `NickName` are both present.
    pub nickname: Option<String>,
    /// Updated custom WeChat ID (field 27) when `BitFlag & 0x01` and wire field 27
    /// are both present.
    pub alias: Option<String>,
    /// Updated person-card fields when `BitFlag & 0x80` is set.
    pub person_card: Option<ModUserInfoPersonCard>,
}

/// Decoded NewSync command `35` (`ModUserImg`) self-avatar update.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ModUserImgSync {
    /// Image type discriminator (`ImgType`, field 1).
    pub img_type: u32,
    /// Advertised inline image byte length (`ImgLen`, field 2).
    pub img_len: u32,
    /// Avatar hash (`ImgMd5`, field 4), empty when omitted.
    pub img_md5: String,
    /// Full-size avatar URL (`BigHeadImgUrl`, field 5), empty when omitted.
    pub big_head_img_url: String,
    /// Thumbnail avatar URL (`SmallHeadImgUrl`, field 6), empty when omitted.
    pub small_head_img_url: String,
}

/// Presence-preserving Moments header fields decoded from `UserInfoExt.SnsUserInfo`.
///
/// Only fields explicitly present on the wire are populated as `Some(...)`, so
/// partial `SnsUserInfo` pushes (such as privacy toggles without cover fields)
/// leave existing cover metadata untouched.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct UserInfoExtMomentsSync {
    /// `SnsUserInfo.SnsFlag` (field 1) when present on wire.
    pub sns_flag: Option<u32>,
    /// `SnsUserInfo.SnsBGImgID` (field 2) when present on wire (`Some("")` clears).
    pub sns_bg_img_id: Option<String>,
    /// `SnsUserInfo.SnsBGObjectID` (field 3) when present on wire.
    pub sns_bg_object_id: Option<u64>,
    /// `SnsUserInfo.SnsFlagEx` (field 4) when present on wire.
    pub sns_flag_ex: Option<u32>,
    /// `SnsUserInfo.SnsPrivacyRecent` (field 5) when present on wire.
    pub sns_privacy_recent: Option<u32>,
}

/// Decoded NewSync command `44` (`UserInfoExt`) self-profile extension update.
///
/// Only fields explicitly present on the wire are set to `Some(...)`, so
/// status-only or partial pushes leave omitted own-profile fields untouched.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct UserInfoExtSync {
    /// Moments header metadata (`SnsUserInfo`, field 1) when present on wire.
    pub moments: Option<UserInfoExtMomentsSync>,
    /// Full-size avatar URL (`BigHeadImgUrl`, field 9) when present and non-empty.
    pub big_head_img_url: Option<String>,
    /// Thumbnail avatar URL (`SmallHeadImgUrl`, field 10) when present and non-empty.
    pub small_head_img_url: Option<String>,
    /// Pat / "Tickle" suffix (`PatSuffix`, field 38) when present on wire
    /// (`Some("")` clears the suffix).
    pub pat_suffix: Option<String>,
    /// Pat suffix version counter (`PatSuffixVersion`, field 39) when present on wire.
    pub pat_suffix_version: Option<u32>,
}

fn optional_present_text(fields: &[p::Field], number: u32) -> Result<Option<String>> {
    match p::optional_data(fields, number)? {
        None => Ok(None),
        Some(raw) => Ok(Some(std::str::from_utf8(raw)?.to_owned())),
    }
}

fn optional_present_u32(fields: &[p::Field], number: u32) -> Result<Option<u32>> {
    match p::optional(fields, number)? {
        None => Ok(None),
        Some(p::Value::Varint(v)) => Ok(Some(*v as u32)),
        _ => bail!("own_profile_unavailable"),
    }
}

fn optional_present_u64(fields: &[p::Field], number: u32) -> Result<Option<u64>> {
    match p::optional(fields, number)? {
        None => Ok(None),
        Some(p::Value::Varint(v)) => Ok(Some(*v)),
        _ => bail!("own_profile_unavailable"),
    }
}

pub(super) fn decode_sns_user_info(raw: &[u8]) -> Result<OwnMomentsProfile> {
    let sns = p::decode(raw)?;
    Ok(OwnMomentsProfile {
        sns_flag: optional_u32(&sns, 1)?,
        sns_bg_img_id: optional_text(&sns, 2)?,
        sns_bg_object_id: optional_u64(&sns, 3)?,
        sns_flag_ex: optional_u32(&sns, 4)?,
        sns_privacy_recent: optional_u32(&sns, 5)?,
    })
}

fn decode_sns_user_info_sync(raw: &[u8]) -> Result<UserInfoExtMomentsSync> {
    let sns = p::decode(raw)?;
    Ok(UserInfoExtMomentsSync {
        sns_flag: optional_present_u32(&sns, 1)?,
        sns_bg_img_id: optional_present_text(&sns, 2)?,
        sns_bg_object_id: optional_present_u64(&sns, 3)?,
        sns_flag_ex: optional_present_u32(&sns, 4)?,
        sns_privacy_recent: optional_present_u32(&sns, 5)?,
    })
}

/// Decode a NewSync command `1` (`ModUserInfo`) payload using the official
/// `BitFlag` gating rules (`0x01` alias, `0x02` nickname, `0x80` person card).
pub fn decode_mod_user_info_sync(raw: &[u8]) -> Result<ModUserInfoSync> {
    let ui = p::decode(raw)?;
    let bit_flag = optional_u32(&ui, 1)?;
    let username = optional_sk_text(&ui, 2)?;
    let alias = if bit_flag & MOD_USER_INFO_BIT_ALIAS != 0 {
        optional_present_text(&ui, 27)?
    } else {
        None
    };
    let nickname = if bit_flag & MOD_USER_INFO_BIT_NICKNAME != 0 {
        match p::optional_data(&ui, 3)? {
            Some(buf) => {
                let inner = p::decode(buf)?;
                optional_present_text(&inner, 1)?.filter(|v| !v.is_empty())
            }
            None => None,
        }
    } else {
        None
    };
    let person_card = if bit_flag & MOD_USER_INFO_BIT_PERSON_CARD != 0 {
        Some(ModUserInfoPersonCard {
            gender: OwnProfileGender::from_wire(optional_u32(&ui, 10)?),
            province: optional_text(&ui, 11)?,
            city: optional_text(&ui, 12)?,
            signature: optional_text(&ui, 13)?,
            country: optional_text(&ui, 38)?,
        })
    } else {
        None
    };
    Ok(ModUserInfoSync {
        bit_flag,
        username,
        nickname,
        alias,
        person_card,
    })
}

/// Decode a NewSync command `35` (`ModUserImg`) payload.
pub fn decode_mod_user_img_sync(raw: &[u8]) -> Result<ModUserImgSync> {
    let fields = p::decode(raw)?;
    Ok(ModUserImgSync {
        img_type: optional_u32(&fields, 1)?,
        img_len: optional_u32(&fields, 2)?,
        img_md5: optional_text(&fields, 4)?,
        big_head_img_url: optional_text(&fields, 5)?,
        small_head_img_url: optional_text(&fields, 6)?,
    })
}

/// Decode a NewSync command `44` (`UserInfoExt`) payload, preserving explicit
/// wire presence on every own-profile extension field.
pub fn decode_user_info_ext_sync(raw: &[u8]) -> Result<UserInfoExtSync> {
    let ext = p::decode(raw)?;
    let moments = p::optional_data(&ext, 1)?
        .map(decode_sns_user_info_sync)
        .transpose()?;
    let big_head_img_url = optional_present_text(&ext, 9)?.filter(|v| !v.is_empty());
    let small_head_img_url = optional_present_text(&ext, 10)?.filter(|v| !v.is_empty());
    let pat_suffix = optional_present_text(&ext, 38)?;
    let pat_suffix_version = optional_present_u32(&ext, 39)?;
    Ok(UserInfoExtSync {
        moments,
        big_head_img_url,
        small_head_img_url,
        pat_suffix,
        pat_suffix_version,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_hand_written_mod_user_info_nickname_only_and_ignores_ungated_fields() {
        // Hand-assembled protobuf wire fixture (not produced by our encoder) from the
        // protobuf2 ModUserInfo schema:
        //   f1 (0x08) = 0x02 (BitFlag = NickName only)
        //   f2 (0x12) = { f1 (0x0a) = "wxid_a" }
        //   f3 (0x1a) = { f1 (0x0a) = "Ada" }
        //   f10 (0x50) = 2 (Sex = Female — MUST be ignored since 0x80 is unset)
        //   f13 (0x6a) = "ignored" (Signature — MUST be ignored since 0x80 is unset)
        //   f27 (0xda 0x01) = "ignored_id" (Alias — MUST be ignored since 0x01 is unset)
        let wire: &[u8] = &[
            0x08, 0x02, // f1 = 2
            0x12, 0x08, 0x0a, 0x06, b'w', b'x', b'i', b'd', b'_', b'a', // f2 = "wxid_a"
            0x1a, 0x05, 0x0a, 0x03, b'A', b'd', b'a', // f3 = "Ada"
            0x50, 0x02, // f10 = 2
            0x6a, 0x07, b'i', b'g', b'n', b'o', b'r', b'e', b'd', // f13 = "ignored"
            0xda, 0x01, 0x0a, b'i', b'g', b'n', b'o', b'r', b'e', b'd', b'_', b'i',
            b'd', // f27 = "ignored_id"
        ];
        let parsed = decode_mod_user_info_sync(wire).unwrap();
        assert_eq!(parsed.bit_flag, MOD_USER_INFO_BIT_NICKNAME);
        assert_eq!(parsed.username, "wxid_a");
        assert_eq!(parsed.nickname.as_deref(), Some("Ada"));
        assert_eq!(parsed.alias, None);
        assert_eq!(parsed.person_card, None);

        // Empty SKBuiltinString_t for NickName (0x1a 0x00) never wipes existing nickname.
        let empty_nick: &[u8] = &[0x08, 0x02, 0x1a, 0x00];
        let parsed_empty = decode_mod_user_info_sync(empty_nick).unwrap();
        assert_eq!(parsed_empty.nickname, None);
    }

    #[test]
    fn decodes_hand_written_mod_user_info_person_card_and_alias() {
        // Hand-assembled protobuf2 wire fixture (not produced by our encoder):
        //   f1 (0x08) = 0x81 (varint 0x81 0x01: Alias | PersonCard)
        //   f10 (0x50) = 1 (Male)
        //   f11 (0x5a) = "CA"
        //   f12 (0x62) = "SF"
        //   f13 (0x6a) = "Hi"
        //   f27 (0xda 0x01) = "ada_id"
        //   f38 (0xb2 0x02) = "US"
        let wire: &[u8] = &[
            0x08, 0x81, 0x01, // f1 = 0x81
            0x50, 0x01, // f10 = 1
            0x5a, 0x02, b'C', b'A', // f11 = "CA"
            0x62, 0x02, b'S', b'F', // f12 = "SF"
            0x6a, 0x02, b'H', b'i', // f13 = "Hi"
            0xda, 0x01, 0x06, b'a', b'd', b'a', b'_', b'i', b'd', // f27 = "ada_id"
            0xb2, 0x02, 0x02, b'U', b'S', // f38 = "US"
        ];
        let parsed = decode_mod_user_info_sync(wire).unwrap();
        assert_eq!(parsed.bit_flag, 0x81);
        assert_eq!(parsed.username, "");
        assert_eq!(parsed.nickname, None);
        assert_eq!(parsed.alias.as_deref(), Some("ada_id"));
        assert_eq!(
            parsed.person_card,
            Some(ModUserInfoPersonCard {
                gender: OwnProfileGender::Male,
                country: "US".into(),
                province: "CA".into(),
                city: "SF".into(),
                signature: "Hi".into(),
            })
        );
    }

    #[test]
    fn decodes_hand_written_mod_user_img_wire_fixture() {
        // Hand-assembled protobuf2 ModUserImg wire fixture (not produced by our encoder):
        //   f1 (0x08) = 1 (ImgType)
        //   f2 (0x10) = 3 (ImgLen)
        //   f3 (0x1a) = [0xff, 0xd8, 0xff] (ImgBuf — validated as bytes, ignored)
        //   f4 (0x22) = "abcd" (ImgMd5)
        //   f5 (0x2a) = "https://b/0" (BigHeadImgUrl)
        //   f6 (0x32) = "https://s/1" (SmallHeadImgUrl)
        let wire: &[u8] = &[
            0x08, 0x01, // f1 = 1
            0x10, 0x03, // f2 = 3
            0x1a, 0x03, 0xff, 0xd8, 0xff, // f3 = bytes
            0x22, 0x04, b'a', b'b', b'c', b'd', // f4 = "abcd"
            0x2a, 0x0b, b'h', b't', b't', b'p', b's', b':', b'/', b'/', b'b', b'/',
            b'0', // f5 = "https://b/0"
            0x32, 0x0b, b'h', b't', b't', b'p', b's', b':', b'/', b'/', b's', b'/',
            b'1', // f6 = "https://s/1"
        ];
        let parsed = decode_mod_user_img_sync(wire).unwrap();
        assert_eq!(parsed.img_type, 1);
        assert_eq!(parsed.img_len, 3);
        assert_eq!(parsed.img_md5, "abcd");
        assert_eq!(parsed.big_head_img_url, "https://b/0");
        assert_eq!(parsed.small_head_img_url, "https://s/1");
    }

    #[test]
    fn decodes_hand_written_user_info_ext_preserving_explicit_presence() {
        // Hand-assembled protobuf2 UserInfoExt wire fixture (not produced by our encoder):
        //   f1 (0x0a) = SnsUserInfo { f1 (0x08) = 1, f2 (0x12) = "https://c", f3 (0x18) = 42 }
        //   f9 (0x4a) = "https://big"
        //   f10 (0x52) = "" (empty string -> filtered to None so it does not wipe stored URL)
        //   f38 (0xb2 0x02) = "" (explicit empty PatSuffix -> Some("") clears Tickle)
        //   f39 (0xb8 0x02) = 7 (PatSuffixVersion)
        let wire: &[u8] = &[
            0x0a, 0x0f, 0x08, 0x01, 0x12, 0x09, b'h', b't', b't', b'p', b's', b':', b'/', b'/',
            b'c', 0x18, 0x2a, // f1 = SnsUserInfo
            0x4a, 0x0b, b'h', b't', b't', b'p', b's', b':', b'/', b'/', b'b', b'i',
            b'g', // f9 = "https://big"
            0x52, 0x00, // f10 = ""
            0xb2, 0x02, 0x00, // f38 = ""
            0xb8, 0x02, 0x07, // f39 = 7
        ];
        let parsed = decode_user_info_ext_sync(wire).unwrap();
        assert_eq!(
            parsed.moments,
            Some(UserInfoExtMomentsSync {
                sns_flag: Some(1),
                sns_bg_img_id: Some("https://c".into()),
                sns_bg_object_id: Some(42),
                sns_flag_ex: None,
                sns_privacy_recent: None,
            })
        );
        assert_eq!(parsed.big_head_img_url.as_deref(), Some("https://big"));
        assert_eq!(parsed.small_head_img_url, None);
        assert_eq!(parsed.pat_suffix.as_deref(), Some(""));
        assert_eq!(parsed.pat_suffix_version, Some(7));

        // Partial SnsUserInfo carrying only SnsFlag (f1=1) leaves cover fields None.
        let privacy_only: &[u8] = &[0x0a, 0x02, 0x08, 0x01];
        let partial = decode_user_info_ext_sync(privacy_only).unwrap();
        assert_eq!(
            partial.moments,
            Some(UserInfoExtMomentsSync {
                sns_flag: Some(1),
                sns_bg_img_id: None,
                sns_bg_object_id: None,
                sns_flag_ex: None,
                sns_privacy_recent: None,
            })
        );

        // Status-only UserInfoExt (f30 = ExtStatus) leaves all profile fields None.
        let status_only: &[u8] = &[0xf0, 0x01, 0x05];
        let empty = decode_user_info_ext_sync(status_only).unwrap();
        assert_eq!(empty, UserInfoExtSync::default());
    }

    #[test]
    fn rejects_malformed_sync_payloads() {
        assert!(decode_mod_user_info_sync(b"private-profile-update").is_err());
        assert!(decode_mod_user_img_sync(b"not-a-protobuf").is_err());
        assert!(decode_user_info_ext_sync(b"\xffprivate-extended-info").is_err());
    }
}
