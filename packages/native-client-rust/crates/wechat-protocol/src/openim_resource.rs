//! WeCom company labels: CGI 453 `getopenimresource`. Linux 4.1.13.26 sends
//! the UI language, one application ID and the wording IDs it needs, with no
//! BaseRequest, and stores the reply in `openim_wording`, `openim_appid` and
//! `openim_acct_type` keyed by the language number from [`language_id`].
use super::MAX_LABEL_BYTES;
use crate::{protobuf as p, ContactRpc, Service, ServiceRejected};
use anyhow::{bail, ensure, Result};
use serde::{Deserialize, Serialize};

/// CGI and path of the company-label request.
pub const RESOURCE_CGI: (u16, &str) = (453, "/cgi-bin/micromsg-bin/getopenimresource");

const MAX_ENTRIES: usize = 4096;
const MAX_URL_BYTES: usize = 16384;

/// The language number Linux stores with each label: 1 for `zh_CN`, 2 for
/// `zh_TW` and 3 for any other language.
pub fn language_id(language: &str) -> u32 {
    match language {
        "zh_CN" => 1,
        "zh_TW" => 2,
        _ => 3,
    }
}

fn field_text(value: &str, empty: bool) -> Result<()> {
    ensure!(
        (empty || !value.is_empty())
            && value.len() <= MAX_LABEL_BYTES
            && !value.chars().any(char::is_control),
        "invalid_openim_resource_input"
    );
    Ok(())
}

/// The CGI 453 request for one application's labels in `language`.
pub fn resource_request(language: &str, app_id: &str, wording_ids: &[&str]) -> Result<ContactRpc> {
    field_text(language, false)?;
    field_text(app_id, false)?;
    ensure!(
        wording_ids.len() <= MAX_ENTRIES,
        "invalid_openim_resource_input"
    );
    let mut fields = vec![
        p::bytes(1, language.as_bytes()),
        p::bytes(2, app_id.as_bytes()),
    ];
    for id in wording_ids {
        field_text(id, false)?;
        fields.push(p::bytes(3, id.as_bytes()));
    }
    Ok(ContactRpc {
        cgi: RESOURCE_CGI.0,
        path: RESOURCE_CGI.1.into(),
        body: p::message(&fields)?,
    })
}

/// One key and value from a resource list (`OpenIMWording` or `OpenIMUrl`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenImResourceEntry {
    /// Field 1: key, such as `openim_intro_desc`.
    pub key: String,
    /// Field 2: text or URL.
    pub value: String,
}

/// Reply field 2 (`AppIdResource`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenImAppResource {
    /// Field 1: function flags.
    pub function_flag: u32,
    /// Field 2: wordings.
    pub wordings: Vec<OpenImResourceEntry>,
    /// Field 3: URLs.
    pub urls: Vec<OpenImResourceEntry>,
    /// The message as received.
    pub raw: Vec<u8>,
}

/// Reply field 3 (`AcctTypeResource`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenImAccountTypeResource {
    /// Field 1: account type ID, such as `wework`.
    pub id: String,
    /// Field 2: wordings.
    pub wordings: Vec<OpenImResourceEntry>,
    /// Field 3: URLs.
    pub urls: Vec<OpenImResourceEntry>,
    /// The message as received.
    pub raw: Vec<u8>,
}

/// One reply field 4 entry (`WordingIdResource`), a row of `openim_wording`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenImWording {
    /// Field 1: wording ID.
    pub id: String,
    /// Field 2: label text.
    pub text: String,
    /// Field 3: pinyin initials.
    pub pinyin: String,
    /// Field 4: full pinyin.
    pub quan_pin: String,
}

/// An accepted CGI 453 reply.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenImResource {
    /// Field 2, when present.
    pub app: Option<OpenImAppResource>,
    /// Field 3, when present.
    pub account_type: Option<OpenImAccountTypeResource>,
    /// Field 4 entries in reply order.
    pub wordings: Vec<OpenImWording>,
}

fn text(fields: &[p::Field], number: u32, max: usize) -> Result<String> {
    let Some(raw) = p::optional_data(fields, number)? else {
        return Ok(String::new());
    };
    ensure!(raw.len() <= max, "OpenIM resource field exceeds limit");
    Ok(std::str::from_utf8(raw)?.to_owned())
}

fn entries(fields: &[p::Field], number: u32, max: usize) -> Result<Vec<OpenImResourceEntry>> {
    let mut out = Vec::new();
    for field in fields.iter().filter(|field| field.number == number) {
        let p::Value::Bytes(raw) = &field.value else {
            bail!("Invalid OpenIM resource entry");
        };
        let entry = p::decode(raw)?;
        out.push(OpenImResourceEntry {
            key: text(&entry, 1, MAX_LABEL_BYTES)?,
            value: text(&entry, 2, max)?,
        });
        ensure!(out.len() <= MAX_ENTRIES, "OpenIM resource entry limit");
    }
    Ok(out)
}

fn app(raw: &[u8]) -> Result<OpenImAppResource> {
    let fields = p::decode(raw)?;
    let function_flag = match p::optional(&fields, 1)? {
        None => 0,
        Some(p::Value::Varint(flag)) => u32::try_from(*flag)?,
        Some(_) => bail!("Invalid OpenIM function flag"),
    };
    Ok(OpenImAppResource {
        function_flag,
        wordings: entries(&fields, 2, MAX_LABEL_BYTES)?,
        urls: entries(&fields, 3, MAX_URL_BYTES)?,
        raw: raw.to_vec(),
    })
}

fn account_type(raw: &[u8]) -> Result<OpenImAccountTypeResource> {
    let fields = p::decode(raw)?;
    Ok(OpenImAccountTypeResource {
        id: text(&fields, 1, MAX_LABEL_BYTES)?,
        wordings: entries(&fields, 2, MAX_LABEL_BYTES)?,
        urls: entries(&fields, 3, MAX_URL_BYTES)?,
        raw: raw.to_vec(),
    })
}

/// Decode a CGI 453 reply. A non-zero code is a [`ServiceRejected`].
pub fn decode_resource(raw: &[u8]) -> Result<OpenImResource> {
    let fields = p::decode(raw)?;
    ServiceRejected::check(Service::Contact, p::base_code(&fields)?)?;
    let mut wordings = Vec::new();
    for field in fields.iter().filter(|field| field.number == 4) {
        let p::Value::Bytes(raw) = &field.value else {
            bail!("Invalid OpenIM wording");
        };
        let entry = p::decode(raw)?;
        let wording = OpenImWording {
            id: text(&entry, 1, MAX_LABEL_BYTES)?,
            text: text(&entry, 2, MAX_LABEL_BYTES)?,
            pinyin: text(&entry, 3, MAX_LABEL_BYTES)?,
            quan_pin: text(&entry, 4, MAX_LABEL_BYTES)?,
        };
        ensure!(!wording.id.is_empty(), "Invalid OpenIM wording");
        wordings.push(wording);
        ensure!(wordings.len() <= MAX_ENTRIES, "OpenIM wording limit");
    }
    Ok(OpenImResource {
        app: p::optional_data(&fields, 2)?.map(app).transpose()?,
        account_type: p::optional_data(&fields, 3)?
            .map(account_type)
            .transpose()?,
        wordings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Hand-written from the Linux 4.1.13.26 `GetOpenIMResourceReq/Resp` schema
    // in the static report; values are made up.
    #[test]
    fn the_request_sends_language_app_and_wording_ids_without_a_base_request() {
        let rpc = resource_request("zh_CN", "wx01", &["w1", "w2"]).unwrap();
        assert_eq!(
            (rpc.cgi, rpc.path.as_str()),
            (453, "/cgi-bin/micromsg-bin/getopenimresource")
        );
        assert_eq!(
            rpc.body,
            hex::decode(concat!(
                "0a057a685f434e",
                "120477783031",
                "1a027731",
                "1a027732"
            ))
            .unwrap()
        );
        assert!(resource_request("", "wx01", &[]).is_err());
        assert!(resource_request("zh_CN", "wx01", &[""]).is_err());
    }

    #[test]
    fn languages_map_to_the_numbers_linux_stores() {
        assert_eq!(
            [
                language_id("zh_CN"),
                language_id("zh_TW"),
                language_id("en")
            ],
            [1, 2, 3]
        );
    }

    #[test]
    fn the_reply_keeps_every_list_with_pinyin() {
        let raw = hex::decode(concat!(
            "0a020800",                                   // f1 BaseResponse {1: 0}
            "121308ff5312060a016b1201761a060a017512017a", // f2 {1: 10751, 2: {k, v}, 3: {u, z}}
            "1a0d0a067765776f726b12030a0161",             // f3 {1: "wework", 2: {1: "a"}}
            "220d0a0277311201431a0163220163",             // f4 {w1, "C", "c", "c"}
        ))
        .unwrap();
        let resource = decode_resource(&raw).unwrap();
        let app = resource.app.unwrap();
        assert_eq!(app.function_flag, 10751);
        assert_eq!(
            app.wordings,
            vec![OpenImResourceEntry {
                key: "k".into(),
                value: "v".into()
            }]
        );
        assert_eq!(app.urls[0].value, "z");
        let kind = resource.account_type.unwrap();
        assert_eq!(kind.id, "wework");
        assert_eq!(kind.wordings[0].key, "a");
        assert_eq!(
            resource.wordings,
            vec![OpenImWording {
                id: "w1".into(),
                text: "C".into(),
                pinyin: "c".into(),
                quan_pin: "c".into()
            }]
        );
        let rejected =
            decode_resource(&hex::decode("0a0b08ffffffffffffffffff01").unwrap()).unwrap_err();
        assert_eq!(ServiceRejected::find(&rejected).unwrap().code, -1);
    }
}
