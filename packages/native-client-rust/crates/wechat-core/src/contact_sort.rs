//! Alphabetical and pinyin-aware sort keys for contacts, groups and group members.
//!
//! Matches the official WeChat client's sort precedence:
//! - Personal `remark` uses `remark_quan_pin`, falling back directly to full
//!   in-memory Hanzi-to-pinyin derivation on `remark` when absent.
//! - Group-local `room_display_name` (when no remark is set) has no stored pinyin
//!   column in `contact.db`, so it derives pinyin directly from `room_display_name`.
//! - Otherwise `nick_name` uses `quan_pin`, falling back directly to full
//!   in-memory Hanzi-to-pinyin derivation on `nick_name` when absent.
//! - Missing labels fall back to `username`.
//!
//! Full pinyin (`quan_pin` / `remark_quan_pin` or derived full pinyin) is always
//! preferred over `pin_yin_initial` so multi-character Chinese names sort by
//! full reading (e.g. `zhangwei` before `zoe`, not `zw` after `zoe`) and leading
//! symbols/emoji stay in the `#` bucket.
//!
//! Names whose normalized key starts with a Latin letter (`a`..=`z`, including
//! Hanzi converted to pinyin and folded Latin diacritics) sort in bucket `0`
//! before digits, punctuation and symbols in bucket `1` (`#`). Equal primary
//! keys break ties deterministically by lowercased display label, then username.

use pinyin::ToPinyin;
use wechat_profile::{Contact, ContactPinyin, Group, GroupMember, RawFields, SqlValue};

/// Deterministic, totally ordered sort key for a contact, group, or member row.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct SortKey {
    bucket: u8,
    primary: String,
    secondary: String,
    id: String,
}

pub(crate) fn raw_text<'a>(fields: &'a RawFields, column: &str) -> Option<&'a str> {
    match fields.get(column) {
        Some(SqlValue::Text(value)) => Some(value.as_str()),
        _ => None,
    }
}

pub(crate) fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|text| !text.is_empty())
}

/// Fold common accented Latin letters to their base lowercase ASCII letter so
/// names like `Élodie` or `Ümit` sort in `E`/`U` rather than `#`.
fn fold_latin_base(ch: char) -> Option<char> {
    match ch {
        'À'..='Å' | 'à'..='å' | 'Ā'..='ą' => Some('a'),
        'Ç' | 'ç' | 'Ć'..='č' => Some('c'),
        'Ð' | 'ð' | 'Ď'..='đ' => Some('d'),
        'È'..='Ë' | 'è'..='ë' | 'Ē'..='ě' => Some('e'),
        'Ĝ'..='ģ' => Some('g'),
        'Ĥ'..='ħ' => Some('h'),
        'Ì'..='Ï' | 'ì'..='ï' | 'Ĩ'..='ı' => Some('i'),
        'Ĵ' | 'ĵ' => Some('j'),
        'Ķ'..='ĸ' => Some('k'),
        'Ĺ'..='ł' => Some('l'),
        'Ñ' | 'ñ' | 'Ń'..='ň' => Some('n'),
        'Ò'..='Ö' | 'Ø' | 'ò'..='ö' | 'ø' | 'Ō'..='ő' => Some('o'),
        'Ŕ'..='ř' => Some('r'),
        'Ś'..='š' => Some('s'),
        'Ţ'..='ŧ' => Some('t'),
        'Ù'..='Ü' | 'ù'..='ü' | 'Ũ'..='ű' => Some('u'),
        'Ŵ' | 'ŵ' => Some('w'),
        'Ý' | 'ý' | 'ÿ' | 'Ŷ'..='Ÿ' => Some('y'),
        'Ź'..='ž' => Some('z'),
        _ => None,
    }
}

/// Append a non-Hanzi character lowercased, with common Latin accents folded.
fn push_folded(ch: char, out: &mut String) {
    if let Some(base) = fold_latin_base(ch) {
        out.push(base);
    } else {
        out.extend(ch.to_lowercase());
    }
}

/// Derive lowercase full pinyin and initials from display text, for a name
/// with no stored pinyin. A Hanzi gives its toneless reading and that
/// reading's first letter; other characters are kept, lowercased and folded,
/// in both; whitespace is dropped.
pub(crate) fn derived_pinyin(text: &str) -> (String, String) {
    let mut full = String::with_capacity(text.len());
    let mut initials = String::new();
    for ch in text.chars() {
        if let Some(py) = ch.to_pinyin() {
            full.push_str(py.plain());
            initials.extend(py.plain().chars().next());
        } else if !ch.is_whitespace() {
            push_folded(ch, &mut full);
            push_folded(ch, &mut initials);
        }
    }
    (full, initials)
}

/// Convert either a server-supplied pinyin value or display text into a
/// space-stripped, lowercase sort string whose leading byte determines bucket.
fn normalize_primary(stored_pinyin: Option<&str>, fallback_text: &str) -> (u8, String) {
    let source = non_empty(stored_pinyin).unwrap_or_else(|| fallback_text.trim());
    let mut primary = String::with_capacity(source.len());
    for ch in source.chars() {
        if let Some(py) = ch.to_pinyin() {
            primary.push_str(py.plain());
        } else if !ch.is_whitespace() {
            push_folded(ch, &mut primary);
        }
    }
    let bucket = if primary
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_lowercase())
    {
        0
    } else {
        1
    };
    (bucket, primary)
}

fn build_key(stored_pinyin: Option<&str>, fallback_text: &str, label: &str, id: &str) -> SortKey {
    let (bucket, primary) = normalize_primary(stored_pinyin, fallback_text);
    SortKey {
        bucket,
        primary,
        secondary: label.trim().to_lowercase(),
        id: id.to_owned(),
    }
}

pub(crate) fn contact_sort_key(contact: &Contact) -> SortKey {
    if let Some(remark) = non_empty(contact.remark.as_deref()) {
        let stored = non_empty(raw_text(&contact.raw_fields, "remark_quan_pin"));
        return build_key(stored, remark, &contact.label, &contact.username);
    }
    if let Some(nickname) = non_empty(contact.nickname.as_deref()) {
        let stored = non_empty(raw_text(&contact.raw_fields, "quan_pin"));
        return build_key(stored, nickname, &contact.label, &contact.username);
    }
    build_key(None, &contact.username, &contact.label, &contact.username)
}

pub(crate) fn group_sort_key(group: &Group, pinyin: Option<&ContactPinyin>) -> SortKey {
    if let Some(meta) = pinyin {
        if let Some(remark) = non_empty(meta.remark.as_deref()) {
            let stored = non_empty(meta.remark_quan_pin.as_deref());
            return build_key(stored, remark, &group.label, &group.username);
        }
        if let Some(nickname) = non_empty(meta.nick_name.as_deref()) {
            let stored = non_empty(meta.quan_pin.as_deref());
            return build_key(stored, nickname, &group.label, &group.username);
        }
    }
    build_key(None, &group.label, &group.label, &group.username)
}

pub(crate) fn member_sort_key(member: &GroupMember) -> SortKey {
    if let Some(remark) = non_empty(member.contact.remark.as_deref()) {
        let stored = non_empty(raw_text(&member.contact.raw_fields, "remark_quan_pin"));
        return build_key(stored, remark, &member.label, &member.username);
    }
    if let Some(room_display) = non_empty(member.room_display_name.as_deref()) {
        // `contact.db` stores pinyin for `nick_name`, never for a room-local alias.
        return build_key(None, room_display, &member.label, &member.username);
    }
    if let Some(nickname) = non_empty(member.contact.nickname.as_deref()) {
        let stored = non_empty(raw_text(&member.contact.raw_fields, "quan_pin"));
        return build_key(stored, nickname, &member.label, &member.username);
    }
    build_key(None, &member.username, &member.label, &member.username)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_contact(
        username: &str,
        nickname: Option<&str>,
        remark: Option<&str>,
        quan_pin: Option<&str>,
        pin_yin_initial: Option<&str>,
        remark_quan_pin: Option<&str>,
        remark_pin_yin_initial: Option<&str>,
    ) -> Contact {
        let mut raw_fields = RawFields::new();
        for (col, val) in [
            ("quan_pin", quan_pin),
            ("pin_yin_initial", pin_yin_initial),
            ("remark_quan_pin", remark_quan_pin),
            ("remark_pin_yin_initial", remark_pin_yin_initial),
        ] {
            if let Some(v) = val {
                raw_fields.insert(col.into(), SqlValue::Text(v.into()));
            }
        }
        let label = remark
            .filter(|s| !s.is_empty())
            .or_else(|| nickname.filter(|s| !s.is_empty()))
            .unwrap_or(username)
            .to_owned();
        Contact {
            username: username.into(),
            local_id: "1".into(),
            label,
            nickname: nickname.map(str::to_owned),
            remark: remark.map(str::to_owned),
            alias: None,
            local_type: Some(1),
            is_group: false,
            raw_fields,
        }
    }

    #[test]
    fn interleaves_latin_and_chinese_pinyin_before_non_letters() {
        let mut contacts = [
            mk_contact("wx_star", Some("⭐ VIP"), None, None, None, None, None),
            mk_contact("wx_num", Some("123 Support"), None, None, None, None, None),
            mk_contact("wx_hash", Some("#general"), None, None, None, None, None),
            mk_contact(
                "wx_z",
                Some("张伟"),
                None,
                Some("zhangwei"),
                Some("ZW"),
                None,
                None,
            ),
            mk_contact("wx_c", Some("陈明"), None, None, None, None, None),
            mk_contact(
                "wx_b_lat",
                Some("Bob"),
                None,
                Some("Bob"),
                Some("BOB"),
                None,
                None,
            ),
            mk_contact(
                "wx_b_zh",
                Some("鲍勃"),
                None,
                Some("baobo"),
                Some("BB"),
                None,
                None,
            ),
            mk_contact("wx_e", Some("Élodie"), None, None, None, None, None),
            mk_contact("wx_a", Some("alice"), None, None, None, None, None),
        ];
        contacts.sort_by_key(contact_sort_key);
        let ordered: Vec<_> = contacts.iter().map(|c| c.username.as_str()).collect();
        assert_eq!(
            ordered,
            vec![
                "wx_a",     // alice
                "wx_b_zh",  // baobo (stored quan_pin)
                "wx_b_lat", // bob
                "wx_c",     // chenming (fallback pinyin)
                "wx_e",     // elodie (diacritic folded)
                "wx_z",     // zhangwei
                "wx_hash",  // #general (# bucket)
                "wx_num",   // 123support (# bucket)
                "wx_star",  // ⭐vip (# bucket)
            ]
        );
    }

    #[test]
    fn remark_takes_precedence_and_ignores_stale_nickname_pinyin() {
        // Server-supplied remark_quan_pin wins; when missing, fallback derives
        // pinyin from the remark itself rather than falling back to nickname quan_pin.
        let mut contacts = [
            mk_contact(
                "wx_1",
                Some("Alice"),
                Some("张明"),
                Some("Alice"),
                Some("ALICE"),
                None,
                None,
            ),
            mk_contact(
                "wx_2",
                Some("Zoe"),
                Some("安娜"),
                Some("Zoe"),
                Some("ZOE"),
                Some("anna"),
                Some("AN"),
            ),
            mk_contact(
                "wx_3",
                Some("Ben"),
                None,
                Some("Ben"),
                Some("BEN"),
                None,
                None,
            ),
        ];
        contacts.sort_by_key(contact_sort_key);
        let ordered: Vec<_> = contacts.iter().map(|c| c.username.as_str()).collect();
        assert_eq!(ordered, vec!["wx_2", "wx_3", "wx_1"]);
    }

    #[test]
    fn server_quan_pin_overrides_polyphone_fallback() {
        // Surname 曾 is read "zeng" (WeChat server quan_pin), not default "ceng".
        let mut contacts = [
            mk_contact(
                "wx_d",
                Some("Daniel"),
                None,
                Some("Daniel"),
                None,
                None,
                None,
            ),
            mk_contact(
                "wx_zeng",
                Some("曾先生"),
                None,
                Some("zengxiansheng"),
                Some("ZXS"),
                None,
                None,
            ),
        ];
        contacts.sort_by_key(contact_sort_key);
        let ordered: Vec<_> = contacts.iter().map(|c| c.username.as_str()).collect();
        assert_eq!(ordered, vec!["wx_d", "wx_zeng"]);
    }

    #[test]
    fn member_sort_uses_room_display_name_pinyin_over_nickname_quan_pin() {
        let member_with_room_alias = GroupMember {
            username: "wx_alias".into(),
            local_id: "1".into(),
            label: "阿强".into(),
            room_display_name: Some("阿强".into()),
            contact: mk_contact(
                "wx_alias",
                Some("Zoe"),
                None,
                Some("Zoe"),
                Some("ZOE"),
                None,
                None,
            ),
        };
        let member_bob = GroupMember {
            username: "wx_bob".into(),
            local_id: "2".into(),
            label: "Bob".into(),
            room_display_name: None,
            contact: mk_contact("wx_bob", Some("Bob"), None, Some("Bob"), None, None, None),
        };
        let mut members = [member_bob, member_with_room_alias];
        members.sort_by_key(member_sort_key);
        let ordered: Vec<_> = members.iter().map(|m| m.username.as_str()).collect();
        assert_eq!(ordered, vec!["wx_alias", "wx_bob"]);
    }

    #[test]
    fn space_stripping_aligns_stored_quan_pin_and_fallback() {
        let stored = mk_contact(
            "wx_1",
            Some("John Doe"),
            None,
            Some("JohnDoe"),
            None,
            None,
            None,
        );
        let fallback = mk_contact("wx_2", Some("John Doe"), None, None, None, None, None);
        assert_eq!(
            contact_sort_key(&stored).primary,
            contact_sort_key(&fallback).primary
        );
    }

    #[test]
    fn missing_quan_pin_derives_full_pinyin_instead_of_using_initials() {
        // Without quan_pin, "张伟" must derive "zhangwei" (sorting before "Zoe"),
        // not use pin_yin_initial "ZW" (which would sort after "Zoe").
        // And "⭐ VIP" with pin_yin_initial "VIP" must stay in bucket # rather than V.
        let mut contacts = [
            mk_contact(
                "wx_star",
                Some("⭐ VIP"),
                None,
                None,
                Some("VIP"),
                None,
                None,
            ),
            mk_contact(
                "wx_zoe",
                Some("Zoe"),
                None,
                Some("Zoe"),
                Some("ZOE"),
                None,
                None,
            ),
            mk_contact("wx_zw", Some("张伟"), None, None, Some("ZW"), None, None),
        ];
        contacts.sort_by_key(contact_sort_key);
        let ordered: Vec<_> = contacts.iter().map(|c| c.username.as_str()).collect();
        assert_eq!(ordered, vec!["wx_zw", "wx_zoe", "wx_star"]);
    }
}
