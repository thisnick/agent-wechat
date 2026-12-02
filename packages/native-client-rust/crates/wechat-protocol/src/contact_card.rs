//! Contact-card metadata extraction and XML serialization for CGI `522`
//! (`/cgi-bin/micromsg-bin/newsendmsg`) sends.
use crate::protobuf as p;
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

/// Contact attributes serialized into a WeChat type-`42` contact-card `<msg .../>` payload.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactCardProfile {
    /// Canonical WeChat username (`wxid_*`, `gh_*`, `weixin`, etc.).
    pub username: String,
    /// Display nickname shown on the card.
    pub nickname: String,
    /// Full-resolution avatar URL advertised by the contact record, if any.
    pub big_head_url: String,
    /// Small avatar URL advertised by the contact record, if any.
    pub small_head_url: String,
    /// Gender code from `ModContact.Sex` (`0` unspecified, `1` male, `2` female).
    pub sex: u32,
    /// Anti-spam verification ticket; empty on fresh contact-card shares.
    pub antispam_ticket: String,
    /// Full pinyin of the display nickname, when present.
    pub full_py: String,
    /// Pinyin initials of the display nickname, when present.
    pub short_py: String,
    /// Public WeChat alias, when set.
    pub alias: String,
    /// Avatar availability status (`3` when an HD/avatar image is present, else `0`).
    pub image_status: u32,
    /// Card source scene (`17` for profile card share).
    pub scene: u32,
    /// Province name, when set.
    pub province: String,
    /// City name, when set.
    pub city: String,
    /// Bio/signature text, when set.
    pub signature: String,
    /// Official Account verification bitmask (`0` for personal contacts; bit `8` marks Official Accounts).
    pub cert_flag: u32,
    /// Official Account certification description, when set.
    pub cert_info: String,
    /// Official Account brand badge icon URL, when set.
    pub brand_icon_url: String,
    /// Official Account home URL, when set.
    pub brand_home_url: String,
    /// Official Account subscription configuration URL, when set.
    pub brand_subscript_config_url: String,
    /// Decimal brand flags from `CustomizedInfo.BrandFlag`, empty when zero.
    pub brand_flags: String,
    /// Region code formatted as `Country_Province_City`, empty when unset.
    pub region_code: String,
    /// Optional business name-card metadata string.
    pub biz_name_card_info: String,
}

fn sk_string(fields: &[p::Field], number: u32) -> Result<String> {
    let Some(raw) = p::optional_data(fields, number)? else {
        return Ok(String::new());
    };
    let inner = p::decode(raw)?;
    Ok(match p::optional_data(&inner, 1)? {
        Some(bytes) => std::str::from_utf8(bytes)?.to_owned(),
        None => String::new(),
    })
}

fn opt_string(fields: &[p::Field], number: u32) -> Result<String> {
    Ok(match p::optional_data(fields, number)? {
        Some(bytes) => std::str::from_utf8(bytes)?.to_owned(),
        None => String::new(),
    })
}

fn opt_u32(fields: &[p::Field], number: u32) -> Result<u32> {
    Ok(match p::optional(fields, number)? {
        Some(p::Value::Varint(v)) => u32::try_from(*v).unwrap_or(0),
        _ => 0,
    })
}

fn clean_text(raw: String, max_bytes: usize, allow_multiline: bool) -> String {
    if raw.len() > max_bytes
        || raw.chars().any(|c| {
            if allow_multiline {
                c.is_control() && !matches!(c, '\n' | '\r' | '\t')
            } else {
                c.is_control()
            }
        })
    {
        return String::new();
    }
    raw
}

/// Extract contact-card fields from a raw protobuf-encoded `ModContact` message.
pub fn decode_contact_card_profile(raw_mod_contact: &[u8]) -> Result<ContactCardProfile> {
    ensure!(
        raw_mod_contact.len() <= crate::MAX_MESSAGE_BYTES,
        "ModContact exceeds bound"
    );
    let fields = p::decode(raw_mod_contact)?;
    let username = sk_string(&fields, 1)?;
    ensure!(
        !username.is_empty()
            && username.len() <= 256
            && !username
                .chars()
                .any(|c| c.is_control() || c.is_whitespace()),
        "Invalid contact card username"
    );

    let nickname = clean_text(sk_string(&fields, 2)?, 4096, false);
    let short_py = clean_text(sk_string(&fields, 3)?, 512, false);
    let full_py = clean_text(sk_string(&fields, 4)?, 512, false);
    let sex = opt_u32(&fields, 5)?;
    let img_flag = opt_u32(&fields, 9)?;
    let province = clean_text(opt_string(&fields, 19)?, 256, false);
    let city = clean_text(opt_string(&fields, 20)?, 256, false);
    let signature = clean_text(opt_string(&fields, 21)?, 4096, true);
    let has_hd_head = opt_u32(&fields, 23)?;
    let cert_flag = opt_u32(&fields, 24)?;
    let cert_info = clean_text(opt_string(&fields, 25)?, 4096, true);
    let alias = clean_text(opt_string(&fields, 30)?, 256, false);
    let country = clean_text(opt_string(&fields, 38)?, 128, false);
    let big_head_url = clean_text(opt_string(&fields, 39)?, 4096, false);
    let small_head_url = clean_text(opt_string(&fields, 40)?, 4096, false);

    let (brand_flags, brand_icon_url) = match p::optional_data(&fields, 42)? {
        Some(raw_custom) => {
            let custom = p::decode(raw_custom)?;
            let flag = opt_u32(&custom, 1)?;
            let icon = clean_text(opt_string(&custom, 4)?, 4096, false);
            (
                if flag > 0 {
                    flag.to_string()
                } else {
                    String::new()
                },
                icon,
            )
        }
        None => (String::new(), String::new()),
    };

    let image_status = if img_flag > 0 {
        img_flag
    } else if has_hd_head > 0 || !big_head_url.is_empty() || !small_head_url.is_empty() {
        3
    } else {
        0
    };

    let region_parts: Vec<&str> = [country.as_str(), province.as_str(), city.as_str()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect();
    let region_code = region_parts.join("_");

    Ok(ContactCardProfile {
        username,
        nickname,
        big_head_url,
        small_head_url,
        sex,
        antispam_ticket: String::new(),
        full_py,
        short_py,
        alias,
        image_status,
        scene: 17,
        province,
        city,
        signature,
        cert_flag,
        cert_info,
        brand_icon_url,
        brand_home_url: String::new(),
        brand_subscript_config_url: String::new(),
        brand_flags,
        region_code,
        biz_name_card_info: String::new(),
    })
}

fn escape_xml_attr(value: &str, out: &mut String) {
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            '\t' => out.push_str("&#9;"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
}

fn push_attr(out: &mut String, name: &str, value: &str) {
    out.push(' ');
    out.push_str(name);
    out.push_str("=\"");
    escape_xml_attr(value, out);
    out.push('"');
}

/// Serialize a [`ContactCardProfile`] into the `<msg .../>` XML payload expected
/// by WeChat's type-`42` contact-card send handler.
pub fn contact_card_xml(profile: &ContactCardProfile) -> Result<String> {
    ensure!(
        !profile.username.is_empty()
            && profile.username.len() <= 256
            && !profile
                .username
                .chars()
                .any(|c| c.is_control() || c.is_whitespace()),
        "Invalid contact card username"
    );
    ensure!(
        !profile.username.ends_with("@openim") && !profile.username.ends_with("@kefu.openim"),
        "OpenIM contact cards require dedicated OpenIM card metadata"
    );

    let sex = profile.sex.to_string();
    let image_status = profile.image_status.to_string();
    let scene = if profile.scene > 0 {
        profile.scene.to_string()
    } else {
        "17".to_owned()
    };
    let cert_flag = profile.cert_flag.to_string();

    let mut out = String::with_capacity(512);
    out.push_str("<?xml version=\"1.0\"?>\n<msg");
    push_attr(&mut out, "bigheadimgurl", &profile.big_head_url);
    push_attr(&mut out, "smallheadimgurl", &profile.small_head_url);
    push_attr(&mut out, "username", &profile.username);
    push_attr(&mut out, "nickname", &profile.nickname);
    push_attr(&mut out, "sex", &sex);
    push_attr(&mut out, "antispamticket", &profile.antispam_ticket);
    push_attr(&mut out, "fullpy", &profile.full_py);
    push_attr(&mut out, "shortpy", &profile.short_py);
    push_attr(&mut out, "alias", &profile.alias);
    push_attr(&mut out, "imagestatus", &image_status);
    push_attr(&mut out, "scene", &scene);
    push_attr(&mut out, "province", &profile.province);
    push_attr(&mut out, "city", &profile.city);
    push_attr(&mut out, "sign", &profile.signature);
    push_attr(&mut out, "certflag", &cert_flag);
    push_attr(&mut out, "certinfo", &profile.cert_info);
    push_attr(&mut out, "brandIconUrl", &profile.brand_icon_url);
    push_attr(&mut out, "brandHomeUrl", &profile.brand_home_url);
    push_attr(
        &mut out,
        "brandSubscriptConfigUrl",
        &profile.brand_subscript_config_url,
    );
    push_attr(&mut out, "brandFlags", &profile.brand_flags);
    push_attr(&mut out, "regionCode", &profile.region_code);
    push_attr(&mut out, "biznamecardinfo", &profile.biz_name_card_info);
    out.push_str(" />");
    ensure!(out.len() <= 64 * 1024, "Contact card XML exceeds bound");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sk(s: &str) -> Vec<u8> {
        p::message(&[p::bytes(1, s.as_bytes())]).unwrap()
    }

    #[test]
    fn decodes_personal_and_official_account_mod_contact_and_serializes_xml() {
        let custom = p::message(&[
            p::uint(1, 2),
            p::bytes(4, b"https://example.invalid/brand.png"),
        ])
        .unwrap();
        let mod_contact = p::message(&[
            p::bytes(1, &sk("gh_example")),
            p::bytes(2, &sk("Example News")),
            p::bytes(3, &sk("EN")),
            p::bytes(4, &sk("ExampleNews")),
            p::uint(5, 0),
            p::uint(9, 3),
            p::bytes(19, b"New York"),
            p::bytes(20, b"New York"),
            p::bytes(21, b"Daily \"top\" <updates> & more"),
            p::uint(23, 1),
            p::uint(24, 24),
            p::bytes(25, b"Official News Account\nLine 2"),
            p::bytes(30, b"ExampleNewsID"),
            p::bytes(38, b"US"),
            p::bytes(39, b"https://example.invalid/0"),
            p::bytes(40, b"https://example.invalid/132"),
            p::bytes(42, &custom),
        ])
        .unwrap();

        let profile = decode_contact_card_profile(&mod_contact).unwrap();
        assert_eq!(profile.username, "gh_example");
        assert_eq!(profile.nickname, "Example News");
        assert_eq!(profile.alias, "ExampleNewsID");
        assert_eq!(profile.cert_flag, 24);
        assert_eq!(profile.brand_flags, "2");
        assert_eq!(profile.brand_icon_url, "https://example.invalid/brand.png");
        assert_eq!(profile.region_code, "US_New York_New York");
        assert_eq!(profile.image_status, 3);
        assert_eq!(profile.scene, 17);
        assert!(profile.antispam_ticket.is_empty());

        let xml = contact_card_xml(&profile).unwrap();
        assert!(xml.starts_with("<?xml version=\"1.0\"?>\n<msg "));
        assert!(xml.contains("username=\"gh_example\""));
        assert!(xml.contains("certflag=\"24\""));
        assert!(xml.contains("certinfo=\"Official News Account&#10;Line 2\""));
        assert!(xml.contains("sign=\"Daily &quot;top&quot; &lt;updates&gt; &amp; more\""));
        assert!(xml.contains("antispamticket=\"\""));
        assert!(xml.contains("regionCode=\"US_New York_New York\""));
        assert!(xml.ends_with(" />"));
    }

    #[test]
    fn rejects_invalid_or_openim_usernames() {
        let bad = ContactCardProfile {
            username: "bad user".into(),
            ..Default::default()
        };
        assert!(contact_card_xml(&bad).is_err());
        for unsupported in ["worker@openim", "support@kefu.openim"] {
            let openim = ContactCardProfile {
                username: unsupported.into(),
                ..Default::default()
            };
            assert!(contact_card_xml(&openim).is_err());
        }
    }
}
