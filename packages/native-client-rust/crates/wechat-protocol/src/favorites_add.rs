//! Adding text and web-link Favorites items (`addfavitem`, CGI 401).
use crate::errors::{Service, ServiceRejected};
use crate::{media::link_thumbnail::validate_shared_link_url, protobuf as p, wire, AccountState};
use anyhow::{ensure, Result};

/// CGI number of the add-favorite request (`addfavitem`).
pub(crate) const ADD_CGI: u16 = 401;
/// Path of the add-favorite request.
pub(crate) const ADD_PATH: &str = "/cgi-bin/micromsg-bin/addfavitem";

const MAX_TEXT_BYTES: usize = 8192;
const MAX_TITLE_BYTES: usize = 256;
const MAX_CLIENT_ID_BYTES: usize = 32;

/// Input for adding a text or web-link item to Favorites (`addfavitem`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FavoriteAddItem {
    /// A plain-text favorite (`type="1"`).
    Text {
        /// Caller-supplied numeric client identifier (1–32 ASCII digits).
        client_id: String,
        /// Plain text body (1–8192 bytes, XML-safe).
        text: String,
        /// Creation Unix timestamp in seconds.
        created: u32,
    },
    /// A web-link favorite (`type="5"`).
    Link {
        /// Caller-supplied numeric client identifier (1–32 ASCII digits).
        client_id: String,
        /// Link title (1–256 bytes, XML-safe).
        title: String,
        /// External HTTP(S) URL.
        address: String,
        /// Creation Unix timestamp in seconds.
        created: u32,
    },
}

/// Check whether `value` contains only XML 1.0 safe Unicode scalar values.
pub fn safe_xml_text(value: &str) -> bool {
    value.chars().all(|c| {
        matches!(
            c,
            '\t' | '\n'
                | '\r'
                | ' '..='\u{d7ff}'
                | '\u{e000}'..='\u{fffd}'
                | '\u{10000}'..='\u{10ffff}'
        )
    })
}

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Validate an external HTTP(S) URL for a Favorites web-link item without performing network I/O.
pub fn favorite_web_address(raw: &str) -> Result<String> {
    let scheme = raw.split_once("://").map(|(scheme, _)| scheme);
    ensure!(
        scheme.is_some_and(|value| {
            value.eq_ignore_ascii_case("https") || value.eq_ignore_ascii_case("http")
        }) && !raw.contains('\\')
            && !raw.chars().any(|c| {
                c.is_whitespace()
                    || c.is_control()
                    || matches!(
                        c,
                        '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
                    )
            })
            && safe_xml_text(raw),
        "Invalid favorite web address"
    );
    let authority = raw
        .split_once("://")
        .unwrap()
        .1
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    ensure!(
        !authority.is_empty() && !authority.contains('@'),
        "Invalid favorite web authority"
    );
    validate_shared_link_url(raw)?;
    Ok(raw.to_owned())
}

struct FavoriteXmlParts<'a> {
    kind: u64,
    header: &'a str,
    source_content: &'a str,
    footer: &'a str,
}

fn save_request(
    base: Vec<u8>,
    client_id: &str,
    own: &str,
    created: u32,
    parts: FavoriteXmlParts<'_>,
) -> Result<Vec<u8>> {
    let FavoriteXmlParts {
        kind,
        header,
        source_content,
        footer,
    } = parts;
    ensure!(
        !client_id.is_empty()
            && client_id.len() <= MAX_CLIENT_ID_BYTES
            && client_id.bytes().all(|b| b.is_ascii_digit()),
        "Invalid favorite client id"
    );
    ensure!(
        !own.is_empty() && own.len() <= MAX_TITLE_BYTES && safe_xml_text(own) && created != 0,
        "Invalid favorite source"
    );
    let user = escape_xml(own);
    let xml = format!(
        "<favitem type=\"{kind}\" version=\"1\">{header}<source sourcetype=\"6\">\
         <sourceid>{client_id}</sourceid><fromusr>{user}</fromusr><tousr>{user}</tousr>\
         {source_content}<createtime>{created}</createtime></source>{footer}</favitem>"
    );
    p::message(&[
        base,
        p::bytes(2, client_id.as_bytes()),
        p::uint(3, kind),
        p::uint(4, 6),
        p::bytes(5, client_id.as_bytes()),
        p::bytes(6, xml.as_bytes()),
    ])
}

/// Build an `addfavitem` request (`AddFavItemRequest`, CGI 401).
pub fn add_request(state: &AccountState, item: &FavoriteAddItem) -> Result<Vec<u8>> {
    let base = p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?);
    match item {
        FavoriteAddItem::Text {
            client_id,
            text,
            created,
        } => {
            ensure!(
                text.len() <= MAX_TEXT_BYTES && !text.trim().is_empty() && safe_xml_text(text),
                "Invalid favorite text"
            );
            save_request(
                base,
                client_id,
                &state.own_username,
                *created,
                FavoriteXmlParts {
                    kind: 1,
                    header: &format!("<desc>{}</desc>", escape_xml(text)),
                    source_content: "",
                    footer: "",
                },
            )
        }
        FavoriteAddItem::Link {
            client_id,
            title,
            address,
            created,
        } => {
            ensure!(
                !title.trim().is_empty() && title.len() <= MAX_TITLE_BYTES && safe_xml_text(title),
                "Invalid favorite title"
            );
            let address = favorite_web_address(address)?;
            let title = escape_xml(title);
            let address = escape_xml(&address);
            save_request(
                base,
                client_id,
                &state.own_username,
                *created,
                FavoriteXmlParts {
                    kind: 5,
                    header: &format!("<title>{title}</title>"),
                    source_content: &format!("<link>{address}</link>"),
                    footer: &format!(
                        "<weburlitem><pagetitle>{title}</pagetitle><clean_url>{address}</clean_url></weburlitem>"
                    ),
                },
            )
        }
    }
}

/// Decode an `addfavitem` response (`AddFavItemResponse`) and return the new favorite ID.
pub fn decode_add_reply(raw: &[u8]) -> Result<u32> {
    let fields = p::decode(raw)?;
    let code = p::base_code(&fields)?;
    ServiceRejected::check(Service::Favorites, code)?;
    let id = match p::optional(&fields, 2)? {
        Some(p::Value::Varint(v)) => u32::try_from(*v)?,
        _ => 0,
    };
    ensure!(id != 0, "Missing new favorite id");
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AuthSnapshot, DeviceProfile};

    fn test_state() -> AccountState {
        AccountState {
            schema: 1,
            device: DeviceProfile {
                device_id: b"0123456789abcdef".to_vec(),
                device_type: "UnifiedPCLinux x86_64".into(),
                client_version: -227271398,
            },
            uin: 42,
            own_username: "wxid_alice".into(),
            cookie: vec![],
            session_key: vec![1; 16],
            request_key: vec![2; 24],
            response_key: vec![3; 24],
            auto_auth_key: vec![4; 16],
            key_info: vec![],
            database_password: vec![],
            auth_snapshot: AuthSnapshot::default(),
            long_host: "long.weixin.qq.com".into(),
            short_host: "short.weixin.qq.com".into(),
        }
    }

    #[test]
    fn add_text_and_link_requests_encode_expected_fields() {
        let state = test_state();
        let text_req = add_request(
            &state,
            &FavoriteAddItem::Text {
                client_id: "1700000001".into(),
                text: "hello <world> & friends".into(),
                created: 1_700_000_001,
            },
        )
        .unwrap();
        let fields = p::decode(&text_req).unwrap();
        assert_eq!(p::scalar(&fields, 3).unwrap(), 1);
        assert_eq!(p::scalar(&fields, 4).unwrap(), 6);
        let xml = std::str::from_utf8(p::data(&fields, 6).unwrap()).unwrap();
        assert!(xml.contains("<desc>hello &lt;world&gt; &amp; friends</desc>"));

        let link_req = add_request(
            &state,
            &FavoriteAddItem::Link {
                client_id: "1700000002".into(),
                title: "Example".into(),
                address: "https://example.com/a?x=1&y=2".into(),
                created: 1_700_000_002,
            },
        )
        .unwrap();
        let fields = p::decode(&link_req).unwrap();
        assert_eq!(p::scalar(&fields, 3).unwrap(), 5);
        let xml = std::str::from_utf8(p::data(&fields, 6).unwrap()).unwrap();
        assert!(xml.contains("<clean_url>https://example.com/a?x=1&amp;y=2</clean_url>"));
    }

    #[test]
    fn reject_invalid_urls_and_decode_add_reply() {
        assert!(favorite_web_address("javascript:alert(1)").is_err());
        assert!(favorite_web_address("https://user@example.com").is_err());

        let ok_raw: &[u8] = &[0x0a, 0x02, 0x08, 0x00, 0x10, 0x63];
        assert_eq!(decode_add_reply(ok_raw).unwrap(), 99);

        let err_raw: &[u8] = &[
            0x0a, 0x0b, 0x08, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01, 0x10,
            0x00,
        ];
        assert!(decode_add_reply(err_raw).is_err());
    }
}
