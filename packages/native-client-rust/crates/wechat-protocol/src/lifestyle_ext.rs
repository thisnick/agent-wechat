//! Lifestyle protocol codecs: receipt addresses (415/416/417/418/6663),
//! invoice autofill (1191/1180/1194), and card pack layout (1054/1164).

use crate::errors::{Service, ServiceRejected};
use crate::{protobuf as p, wire, AccountState, MAX_MESSAGE_BYTES};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

/// CGI number for `rcptinfoquery`.
pub const RCPT_QUERY_CGI: u16 = 417;
/// Short-link path for `rcptinfoquery`.
pub const RCPT_QUERY_PATH: &str = "/cgi-bin/micromsg-bin/rcptinfoquery";

/// CGI number for `rcptinfoadd`.
pub const RCPT_ADD_CGI: u16 = 415;
/// Short-link path for `rcptinfoadd`.
pub const RCPT_ADD_PATH: &str = "/cgi-bin/micromsg-bin/rcptinfoadd";

/// CGI number for `rcptinfoupdate`.
pub const RCPT_UPDATE_CGI: u16 = 418;
/// Short-link path for `rcptinfoupdate`.
pub const RCPT_UPDATE_PATH: &str = "/cgi-bin/micromsg-bin/rcptinfoupdate";

/// CGI number for `rcptinforemove`.
pub const RCPT_REMOVE_CGI: u16 = 416;
/// Short-link path for `rcptinforemove`.
pub const RCPT_REMOVE_PATH: &str = "/cgi-bin/micromsg-bin/rcptinforemove";

/// CGI number for `analysercptinfo`.
pub const RCPT_ANALYSE_CGI: u16 = 6663;
/// Short-link path for `analysercptinfo`.
pub const RCPT_ANALYSE_PATH: &str = "/cgi-bin/micromsg-bin/analysercptinfo";

/// CGI number for `autofill/getinfo`.
pub const AUTOFILL_GET_CGI: u16 = 1191;
/// Short-link path for `autofill/getinfo`.
pub const AUTOFILL_GET_PATH: &str = "/cgi-bin/mmbiz-bin/wxaapp/autofill/getinfo";

/// CGI number for `autofill/saveinfo`.
pub const AUTOFILL_SAVE_CGI: u16 = 1180;
/// Short-link path for `autofill/saveinfo`.
pub const AUTOFILL_SAVE_PATH: &str = "/cgi-bin/mmbiz-bin/wxaapp/autofill/saveinfo";

/// CGI number for `autofill/deleteinfo`.
pub const AUTOFILL_DELETE_CGI: u16 = 1194;
/// Short-link path for `autofill/deleteinfo`.
pub const AUTOFILL_DELETE_PATH: &str = "/cgi-bin/mmbiz-bin/wxaapp/autofill/deleteinfo";

/// CGI number for `getcardslayout`.
pub const CARD_PACK_LIST_CGI: u16 = 1054;
/// Short-link path for `getcardslayout`.
pub const CARD_PACK_LIST_PATH: &str = "/cgi-bin/micromsg-bin/getcardslayout";

/// CGI number for `getcardshomepage`.
pub const CARD_HOMEPAGE_CGI: u16 = 1164;
/// Short-link path for `getcardshomepage`.
pub const CARD_HOMEPAGE_PATH: &str = "/cgi-bin/mmbiz-bin/card/getcardshomepage";

const INVOICE_KEYS: [&str; 9] = [
    "invoice_info.title",
    "invoice_info.tax_number",
    "invoice_info.company_address",
    "invoice_info.telephone",
    "invoice_info.bank_name",
    "invoice_info.bank_account",
    "invoice_info.phone",
    "invoice_info.email",
    "invoice_info.type",
];

/// Shipping/receipt address record (`RcptInfoNode`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RcptAddressNode {
    /// Server-assigned numeric address ID (`0` when creating a new address).
    pub id: u32,
    /// Recipient full name.
    pub name: String,
    /// Recipient telephone number.
    pub phone: String,
    /// Province or state name.
    pub province: String,
    /// City name.
    pub city: String,
    /// District or county name.
    pub district: String,
    /// Street address detail.
    pub detail: String,
    /// Postal code.
    pub zipcode: String,
}

/// Invoice title entry stored under the `invoice_info` autofill group.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InvoiceTitleItem {
    /// Group ID assigned by the server (`0` when creating a new entry).
    pub id: u32,
    /// Title type string (`"0"` organization or `"1"` individual).
    pub title_type: String,
    /// Legal entity or personal title.
    pub title: String,
    /// Tax registration number.
    #[serde(default)]
    pub tax_number: String,
    /// Registered company address.
    #[serde(default)]
    pub company_address: String,
    /// Registered company telephone.
    #[serde(default)]
    pub telephone: String,
    /// Bank name.
    #[serde(default)]
    pub bank_name: String,
    /// Bank account number.
    #[serde(default)]
    pub bank_account: String,
    /// Optional delivery email address.
    #[serde(default)]
    pub email: String,
}

/// One card or category entry decoded from the WeChat card pack responses.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CardPackEntry {
    /// Card or homepage element identifier.
    pub card_id: String,
    /// Primary display title.
    pub title: String,
    /// Secondary subtitle or skip wording.
    pub subtitle: String,
    /// Brand display name (defaults to `"WeChat Cards"` for homepage elements).
    pub brand_name: String,
    /// Category label (defaults to `"Card Category"` or `"Coupon"`).
    pub card_type: String,
}

fn opt_str(fields: &[p::Field], tag: u32) -> Result<Option<String>> {
    Ok(p::optional_data(fields, tag)?
        .and_then(|b| std::str::from_utf8(b).ok())
        .map(str::to_owned))
}

fn opt_u64(fields: &[p::Field], tag: u32) -> Result<Option<u64>> {
    match p::optional(fields, tag)? {
        Some(p::Value::Varint(v)) => Ok(Some(*v)),
        _ => Ok(None),
    }
}

fn repeated_bytes(fields: &[p::Field], tag: u32) -> Vec<&[u8]> {
    fields
        .iter()
        .filter_map(|f| match (f.number == tag, &f.value) {
            (true, p::Value::Bytes(b)) => Some(b.as_slice()),
            _ => None,
        })
        .collect()
}

fn check_base_at(fields: &[p::Field], base_tag: u32) -> Result<()> {
    let base = p::decode(p::data(fields, base_tag)?)?;
    let code = p::scalar(&base, 1)? as u32 as i32;
    ServiceRejected::check(Service::Lifestyle, code)
}

fn sk_string(value: &str) -> Result<Vec<u8>> {
    p::message(&[p::bytes(1, value.as_bytes())])
}

fn decode_sk_or_utf8(bytes: &[u8]) -> Option<String> {
    if let Ok(fields) = p::decode(bytes) {
        if let Ok(Some(inner)) = p::optional_data(&fields, 1) {
            if let Ok(s) = std::str::from_utf8(inner) {
                return Some(s.to_owned());
            }
        }
    }
    std::str::from_utf8(bytes).ok().map(str::to_owned)
}

fn double_field(tag: u32, value: f64) -> Vec<u8> {
    let mut out = p::varint((u64::from(tag) << 3) | 1);
    out.extend_from_slice(&value.to_le_bytes());
    out
}

fn encode_rcpt_node(node: &RcptAddressNode) -> Result<Vec<u8>> {
    let mut fields = vec![
        p::bytes(2, &sk_string("CN")?),
        p::bytes(3, &sk_string(node.province.trim())?),
        p::bytes(4, &sk_string(node.city.trim())?),
        p::bytes(5, &sk_string(node.district.trim())?),
        p::bytes(6, &sk_string(node.zipcode.trim())?),
        p::bytes(7, &sk_string(node.detail.trim())?),
        p::bytes(8, &sk_string(node.name.trim())?),
        p::bytes(9, &sk_string(node.phone.trim())?),
    ];
    if node.id != 0 {
        fields.push(p::uint(1, u64::from(node.id)));
    }
    p::message(&fields)
}

fn decode_rcpt_node(nb: &[u8]) -> Option<RcptAddressNode> {
    let nf = p::decode(nb).ok()?;
    let read_sk = |t: u32| {
        p::optional_data(&nf, t)
            .ok()
            .flatten()
            .and_then(decode_sk_or_utf8)
            .unwrap_or_default()
    };
    Some(RcptAddressNode {
        id: opt_u64(&nf, 1).ok().flatten().unwrap_or(0) as u32,
        province: read_sk(3),
        city: read_sk(4),
        district: read_sk(5),
        zipcode: read_sk(6),
        detail: read_sk(7),
        name: read_sk(8),
        phone: read_sk(9),
    })
}

fn decode_rcpt_list(fields: &[p::Field], list_tag: u32) -> Vec<RcptAddressNode> {
    let mut out = Vec::new();
    if let Ok(Some(lb)) = p::optional_data(fields, list_tag) {
        if let Ok(lf) = p::decode(lb) {
            for nb in repeated_bytes(&lf, 2) {
                if let Some(node) = decode_rcpt_node(nb) {
                    out.push(node);
                }
            }
        }
    }
    out
}

/// Encode `RcptInfoQueryRequest` (`rcptinfoquery`, CGI 417).
pub fn encode_rcpt_query_request(state: &AccountState, timestamp: u32) -> Result<Vec<u8>> {
    let base = wire::base_request(&state.device, state.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        p::uint(2, u64::from(timestamp)),
        p::uint(5, 0),
    ])
}

/// Decode `RcptInfoQueryResponse` (`rcptinfoquery`, CGI 417): list at tag 1, `BaseResponse` at tag 3.
pub fn decode_rcpt_query_response(raw: &[u8]) -> Result<Vec<RcptAddressNode>> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Lifestyle reply too large");
    let fields = p::decode(raw)?;
    check_base_at(&fields, 3)?;
    Ok(decode_rcpt_list(&fields, 1))
}

/// Encode `RcptInfoAddRequest` (`rcptinfoadd`, CGI 415).
pub fn encode_rcpt_add_request(state: &AccountState, node: &RcptAddressNode) -> Result<Vec<u8>> {
    let base = wire::base_request(&state.device, state.uin, 0)?;
    p::message(&[p::bytes(1, &base), p::bytes(2, &encode_rcpt_node(node)?)])
}

/// Decode `RcptInfoAddResponse` (`rcptinfoadd`, CGI 415): list at tag 1, `BaseResponse` at tag 2.
pub fn decode_rcpt_add_response(raw: &[u8]) -> Result<Vec<RcptAddressNode>> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Lifestyle reply too large");
    let fields = p::decode(raw)?;
    check_base_at(&fields, 2)?;
    Ok(decode_rcpt_list(&fields, 1))
}

/// Encode `RcptInfoUpdateRequest` (`rcptinfoupdate`, CGI 418).
pub fn encode_rcpt_update_request(state: &AccountState, node: &RcptAddressNode) -> Result<Vec<u8>> {
    encode_rcpt_add_request(state, node)
}

/// Decode `RcptInfoUpdateResponse` (`rcptinfoupdate`, CGI 418): list at tag 1, `BaseResponse` at tag 2.
pub fn decode_rcpt_update_response(raw: &[u8]) -> Result<Vec<RcptAddressNode>> {
    decode_rcpt_add_response(raw)
}

/// Encode `RcptInfoRemoveRequest` (`rcptinforemove`, CGI 416).
pub fn encode_rcpt_remove_request(state: &AccountState, id: u32) -> Result<Vec<u8>> {
    let base = wire::base_request(&state.device, state.uin, 0)?;
    p::message(&[p::bytes(1, &base), p::uint(2, u64::from(id))])
}

/// Decode `RcptInfoRemoveResponse` (`rcptinforemove`, CGI 416): list at tag 2, `BaseResponse` at tag 3.
pub fn decode_rcpt_remove_response(raw: &[u8]) -> Result<Vec<RcptAddressNode>> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Lifestyle reply too large");
    let fields = p::decode(raw)?;
    check_base_at(&fields, 3)?;
    Ok(decode_rcpt_list(&fields, 2))
}

/// Encode `AnalyseRcptInfoRequest` (`analysercptinfo`, CGI 6663).
pub fn encode_rcpt_analyse_request(state: &AccountState, raw_text: &str) -> Result<Vec<u8>> {
    let trimmed = raw_text.trim();
    ensure!(!trimmed.is_empty(), "Address text must not be empty");
    let base = wire::base_request(&state.device, state.uin, 0)?;
    p::message(&[p::bytes(1, &base), p::bytes(2, trimmed.as_bytes())])
}

/// Decode `AnalyseRcptInfoResponse` (`analysercptinfo`, CGI 6663): `BaseResponse` at tag 1.
pub fn decode_rcpt_analyse_response(raw: &[u8]) -> Result<Option<RcptAddressNode>> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Lifestyle reply too large");
    let fields = p::decode(raw)?;
    check_base_at(&fields, 1)?;
    Ok(p::optional_data(&fields, 2)?.and_then(decode_rcpt_node))
}

/// Parse invoice title entries from the JSON payload returned by `autofill/getinfo`.
pub fn parse_invoice_items_from_json(raw: &str) -> Vec<InvoiceTitleItem> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(arr) = val.get("invoice_info").and_then(|v| v.as_array()) {
        for obj in arr {
            if let Ok(item) = parse_one_invoice_obj(obj) {
                out.push(item);
            }
        }
    }
    if out.is_empty() {
        if let Some(groups) = val.get("user_info_list").and_then(|v| v.as_array()) {
            for g in groups {
                let gkey = g.get("group_key").and_then(|v| v.as_str()).unwrap_or("");
                if !gkey.is_empty() && gkey != "invoice_info" {
                    continue;
                }
                if let Some(list) = g.get("group_info_list").and_then(|v| v.as_array()) {
                    if list
                        .iter()
                        .any(|x| x.get("key").is_some() && x.get("value").is_some())
                    {
                        if let Some(item) = parse_kv_invoice_group(g, list) {
                            out.push(item);
                        }
                    } else {
                        for item_obj in list {
                            if let Ok(item) = parse_one_invoice_obj(item_obj) {
                                out.push(item);
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

fn parse_kv_invoice_group(
    group_obj: &serde_json::Value,
    list: &[serde_json::Value],
) -> Option<InvoiceTitleItem> {
    let mut flat = serde_json::Map::new();
    if let Some(gid) = group_obj.get("group_id").or_else(|| group_obj.get("id")) {
        flat.insert("group_id".into(), gid.clone());
    }
    for entry in list {
        let Some(raw_key) = entry.get("key").and_then(|v| v.as_str()).map(str::trim) else {
            continue;
        };
        let key = raw_key.strip_prefix("invoice_info.").unwrap_or(raw_key);
        let Some(val) = entry.get("value").and_then(|v| v.as_str()).map(str::trim) else {
            continue;
        };
        if !key.is_empty() {
            flat.insert(key.to_owned(), serde_json::Value::String(val.to_owned()));
        }
    }
    parse_one_invoice_obj(&serde_json::Value::Object(flat)).ok()
}

fn parse_one_invoice_obj(v: &serde_json::Value) -> Result<InvoiceTitleItem> {
    let str_key = |k: &str| {
        v.get(k)
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_owned()
    };
    let title = str_key("title");
    ensure!(!title.is_empty(), "Invoice title must not be empty");
    let id = v
        .get("group_id")
        .or_else(|| v.get("id"))
        .and_then(|x| x.as_u64())
        .unwrap_or(0) as u32;
    let title_type = v
        .get("type")
        .or_else(|| v.get("title_type"))
        .and_then(|x| {
            x.as_str()
                .map(str::to_owned)
                .or_else(|| x.as_u64().map(|n| n.to_string()))
        })
        .unwrap_or_else(|| "0".to_owned());
    let first_non_empty = |a: &str, b: &str| {
        let v = str_key(a);
        if v.is_empty() {
            str_key(b)
        } else {
            v
        }
    };
    Ok(InvoiceTitleItem {
        id,
        title_type,
        title,
        tax_number: first_non_empty("taxNumber", "tax_number"),
        company_address: first_non_empty("companyAddress", "company_address"),
        telephone: str_key("telephone"),
        bank_name: first_non_empty("bankName", "bank_name"),
        bank_account: first_non_empty("bankAccount", "bank_account"),
        email: str_key("email"),
    })
}

/// Encode `GetUserAutoFillInfoRequest` (`autofill/getinfo`, CGI 1191) for invoice titles.
pub fn encode_autofill_get_invoice_request(
    state: &AccountState,
    app_id: &str,
    get_all: bool,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&state.device, state.uin, 0)?;
    let mut fields = vec![
        p::bytes(1, &base),
        p::bytes(2, app_id.as_bytes()),
        p::uint(3, u64::from(get_all)),
    ];
    if !get_all {
        for key in INVOICE_KEYS {
            fields.push(p::bytes(4, key.as_bytes()));
        }
    }
    fields.push(p::uint(5, 2));
    fields.push(p::uint(6, 1));
    p::message(&fields)
}

/// Decode `GetUserAutoFillInfoResponse` (`autofill/getinfo`, CGI 1191).
pub fn decode_autofill_get_invoice_response(
    raw: &[u8],
) -> Result<(Vec<InvoiceTitleItem>, Option<String>)> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Lifestyle reply too large");
    let fields = p::decode(raw)?;
    check_base_at(&fields, 1)?;
    let raw_json = opt_str(&fields, 2)?.filter(|s| !s.is_empty());
    let items = raw_json
        .as_deref()
        .map(parse_invoice_items_from_json)
        .unwrap_or_default();
    Ok((items, raw_json))
}

/// Encode `SaveUserAutoFillInfoRequest` (`autofill/saveinfo`, CGI 1180) for an invoice title.
pub fn encode_autofill_save_invoice_request(
    state: &AccountState,
    app_id: &str,
    item: &InvoiceTitleItem,
) -> Result<Vec<u8>> {
    ensure!(
        !item.title.trim().is_empty() && item.title.len() <= 200,
        "Invalid invoice title"
    );
    let payload = serde_json::json!({
        "user_info_list": [{
            "group_key": "invoice_info",
            "group_id": item.id,
            "group_info_list": [
                { "key": "type", "value": item.title_type },
                { "key": "title", "value": item.title.trim() },
                { "key": "tax_number", "value": item.tax_number.trim() },
                { "key": "company_address", "value": item.company_address.trim() },
                { "key": "telephone", "value": item.telephone.trim() },
                { "key": "bank_name", "value": item.bank_name.trim() },
                { "key": "bank_account", "value": item.bank_account.trim() },
                { "key": "email", "value": item.email.trim() },
            ],
        }]
    })
    .to_string();
    let base = wire::base_request(&state.device, state.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        p::bytes(2, app_id.as_bytes()),
        p::bytes(3, payload.as_bytes()),
        p::uint(4, 2),
        p::uint(5, 1),
    ])
}

/// Decode `SaveUserAutoFillInfoResponse` (`autofill/saveinfo`, CGI 1180).
pub fn decode_autofill_save_invoice_response(raw: &[u8]) -> Result<()> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Lifestyle reply too large");
    let fields = p::decode(raw)?;
    check_base_at(&fields, 1)
}

/// Encode `DeleteUserAutoFillInfoRequest` (`autofill/deleteinfo`, CGI 1194).
pub fn encode_autofill_delete_invoice_request(
    state: &AccountState,
    app_id: &str,
    group_id: u32,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&state.device, state.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        p::bytes(2, app_id.as_bytes()),
        p::bytes(3, b"invoice_info"),
        p::uint(4, u64::from(group_id)),
        p::uint(5, 2),
        p::uint(7, 1),
    ])
}

/// Decode `DeleteUserAutoFillInfoResponse` (`autofill/deleteinfo`, CGI 1194).
pub fn decode_autofill_delete_invoice_response(raw: &[u8]) -> Result<()> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Lifestyle reply too large");
    let fields = p::decode(raw)?;
    check_base_at(&fields, 1)
}

/// Encode `GetCardsLayoutRequest` (`getcardslayout`, CGI 1054).
pub fn encode_cards_layout_request(
    state: &AccountState,
    latitude: f64,
    longitude: f64,
    scene: u32,
    layout_buff: &[u8],
) -> Result<Vec<u8>> {
    let base = wire::base_request(&state.device, state.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        double_field(2, latitude),
        double_field(3, longitude),
        p::uint(4, u64::from(scene.max(1))),
        p::bytes(5, layout_buff),
    ])
}

/// Encode `GetCardsHomePageLayoutRequest` (`getcardshomepage`, CGI 1164).
pub fn encode_cards_homepage_request(
    state: &AccountState,
    latitude: f64,
    longitude: f64,
    buff: &[u8],
    red_buff: &[u8],
) -> Result<Vec<u8>> {
    let base = wire::base_request(&state.device, state.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        double_field(2, latitude),
        double_field(3, longitude),
        p::bytes(4, buff),
        p::bytes(5, red_buff),
    ])
}

fn decode_card_primary_element(bytes: &[u8]) -> Option<CardPackEntry> {
    let ef = p::decode(bytes).ok()?;
    let title = opt_str(&ef, 2).ok().flatten()?;
    if title.is_empty() {
        return None;
    }
    let id = opt_u64(&ef, 1).ok().flatten().unwrap_or(0);
    let subtitle = opt_str(&ef, 4).ok().flatten().unwrap_or_default();
    Some(CardPackEntry {
        card_id: format!("home_{id}"),
        title,
        subtitle,
        brand_name: "WeChat Cards".to_owned(),
        card_type: "Card Category".to_owned(),
    })
}

fn extract_card_entries_from_json(val: &serde_json::Value, out: &mut Vec<CardPackEntry>) {
    match val {
        serde_json::Value::Array(arr) => {
            for item in arr.iter().take(60) {
                extract_card_entries_from_json(item, out);
            }
        }
        serde_json::Value::Object(obj) => {
            let card_id = obj
                .get("card_id")
                .or_else(|| obj.get("card_tp_id"))
                .or_else(|| obj.get("cardId"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let title = obj
                .get("title")
                .or_else(|| obj.get("card_name"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if (!card_id.is_empty() || !title.is_empty()) && out.len() < 60 {
                let subtitle = obj
                    .get("sub_title")
                    .or_else(|| obj.get("subtitle"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_owned();
                let brand_name = obj
                    .get("brand_name")
                    .or_else(|| obj.get("brandName"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_owned();
                let card_type = obj
                    .get("card_type_name")
                    .or_else(|| obj.get("card_type"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("Coupon")
                    .trim()
                    .to_owned();
                out.push(CardPackEntry {
                    card_id: card_id.to_owned(),
                    title: if title.is_empty() {
                        card_id.to_owned()
                    } else {
                        title.to_owned()
                    },
                    subtitle,
                    brand_name,
                    card_type,
                });
            }
            for key in [
                "card_list",
                "expiring_list",
                "member_card_list",
                "nearby_list",
                "general_list",
                "list",
                "items",
            ] {
                if let Some(child) = obj.get(key) {
                    extract_card_entries_from_json(child, out);
                }
            }
        }
        _ => {}
    }
}

/// Decode `GetCardsLayoutResponse` (CGI 1054) or `GetCardsHomePageLayoutResponse` (CGI 1164).
pub fn decode_card_pack_response(raw: &[u8]) -> Result<Vec<CardPackEntry>> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Lifestyle reply too large");
    let f = p::decode(raw)?;
    check_base_at(&f, 1)?;
    let mut out = Vec::new();
    if let Some(json_str) = opt_str(&f, 2)? {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&json_str) {
            extract_card_entries_from_json(&val, &mut out);
        }
    }
    if let Some(home_bytes) = p::optional_data(&f, 4)? {
        if let Ok(hf) = p::decode(home_bytes) {
            for eb in repeated_bytes(&hf, 1) {
                if let Some(entry) = decode_card_primary_element(eb) {
                    if !out.iter().any(|c| c.title == entry.title) {
                        out.push(entry);
                    }
                }
            }
        }
    }
    if let Some(sec_bytes) = p::optional_data(&f, 6)? {
        if let Ok(sf) = p::decode(sec_bytes) {
            for sc in repeated_bytes(&sf, 1) {
                if let Ok(scf) = p::decode(sc) {
                    for eb in repeated_bytes(&scf, 2) {
                        if let Some(entry) = decode_card_primary_element(eb) {
                            if !out.iter().any(|c| c.title == entry.title) {
                                out.push(entry);
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
#[path = "payments_lifestyle_tests.rs"]
mod tests;
