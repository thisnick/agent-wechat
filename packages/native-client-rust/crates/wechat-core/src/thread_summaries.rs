use crate::Core;
use anyhow::Result;
use serde_json::{json, Value};
use wechat_profile::ProfileReader;

/// The session row the official client keeps for its folded chats
/// ("Minimized Groups"). It is not a chat, so chat lists leave it out.
pub(crate) const FOLD_HOLDER: &str = "@placeholder_foldgroup";

/// Keep only the chats whose saved fold setting is `folded`, reading it 200
/// chats at a time. A chat whose setting is unknown counts as unfolded. A
/// failed read fails the page rather than leaving chats out of it.
pub(crate) fn retain_folded(
    reader: &ProfileReader,
    rows: Vec<Value>,
    folded: bool,
) -> Result<Vec<Value>> {
    let mut kept = Vec::with_capacity(rows.len());
    for chunk in rows.chunks(200) {
        let ids: Vec<_> = chunk
            .iter()
            .filter_map(|row| row["id"].as_str().map(str::to_owned))
            .collect();
        let saved = reader.thread_folded(&ids)?;
        kept.extend(
            chunk
                .iter()
                .filter(|row| {
                    let id = row["id"].as_str().unwrap_or_default();
                    saved.get(id).copied().flatten().unwrap_or(false) == folded
                })
                .cloned(),
        );
    }
    Ok(kept)
}

impl Core {
    /// Chat rows from one page of saved sessions. `kind` is the caller's
    /// reading of a chat ID.
    pub(crate) fn thread_rows(
        &self,
        account: &str,
        threads: &[wechat_profile::Thread],
        generation: &str,
        kind: impl Fn(&str) -> &'static str,
    ) -> Result<Vec<Value>> {
        let ids: Vec<_> = threads.iter().map(|t| t.username.clone()).collect();
        let read_versions = self.store.read_versions(account, &ids)?;
        let row = |thread: &wechat_profile::Thread| {
            let id = &thread.username;
            let read_version = read_versions.get(id).map_or("0", String::as_str);
            Ok(json!({
                "id": id,
                "peerId": id,
                "accountId": account,
                "kind": kind(id),
                "displayName": thread.label,
                "unreadCount": thread.unread_count,
                "markedUnread": thread.marked_unread(),
                "badgeCount": thread.badge_count(),
                "readStateVersion": Self::read_state_hash(id, generation, read_version)?,
                "history": {"coverage": "partial", "localCount": null},
                "version": generation,
            }))
        };
        threads.iter().map(row).collect()
    }

    /// Enrich only the returned page, using the same profile snapshot as its
    /// catalog rows. No network refresh, media retrieval or new stored records.
    pub(crate) fn thread_summaries(
        &self,
        account: &str,
        rows: &mut [Value],
        reader: &ProfileReader,
        own: Option<&str>,
    ) -> Result<()> {
        self.classify_peers(account, rows, reader)?;
        let ids: Vec<_> = rows
            .iter()
            .filter(|r| r["deleted"] != true)
            .filter_map(|r| r["id"].as_str().map(str::to_owned))
            .collect();
        let muted = reader.thread_muted(&ids).unwrap_or_default();
        let pinned = reader.thread_pinned(&ids).unwrap_or_default();
        let folded = reader.thread_folded(&ids).unwrap_or_default();
        let unresolved = self.store.runtime_keys(
            account,
            &ids.iter()
                .flat_map(|id| {
                    [
                        format!("contact-notifications-unresolved:{id}"),
                        format!("contact-pinning-unresolved:{id}"),
                    ]
                })
                .collect::<Vec<_>>(),
        )?;
        let mut latest = reader.latest_messages(&ids, own).ok().and_then(|messages| {
            let (ids, messages): (Vec<_>, Vec<_>) = messages.into_iter().unzip();
            let senders: Vec<_> = messages
                .iter()
                .map(|message| message.sender.clone())
                .collect();
            self.normalize_thread_previews(account, messages, own, reader)
                .ok()
                .map(|normalized| {
                    ids.into_iter()
                        .zip(senders.into_iter().zip(normalized))
                        .collect::<std::collections::BTreeMap<_, _>>()
                })
        });
        let rooms: Vec<_> = ids
            .iter()
            .filter(|id| id.ends_with("@chatroom"))
            .cloned()
            .collect();
        let mut avatar_members = reader.group_avatar_members(&rooms).unwrap_or_default();
        let senders: std::collections::BTreeSet<_> = latest
            .iter()
            .flatten()
            .filter_map(|(_, (sender, _))| sender.clone())
            .filter(|sender| !sender.is_empty())
            .collect();
        let senders: Vec<_> = senders.into_iter().collect();
        let saved_senders = reader.contacts_by_usernames(&senders).unwrap_or_default();
        for row in rows.iter_mut().filter(|r| r["deleted"] != true) {
            let Some(id) = row["id"].as_str().map(str::to_owned) else {
                continue;
            };
            row["muted"] = if unresolved.contains(&format!("contact-notifications-unresolved:{id}"))
            {
                Value::Null
            } else {
                json!(muted.get(&id).copied().flatten())
            };
            row["pinned"] = if unresolved.contains(&format!("contact-pinning-unresolved:{id}")) {
                Value::Null
            } else {
                json!(pinned.get(&id).copied().flatten())
            };
            row["folded"] = json!(folded.get(&id).copied().flatten());
            let members = avatar_members.remove(&id).unwrap_or_default();
            row["avatarMembers"] = json!(members
                .iter()
                .map(|m| json!({"id":m.username,"displayName":m.label}))
                .collect::<Vec<_>>());
            // Omitted means unavailable, null means the readable local history
            // has no messages. A cache gap must not masquerade as an empty chat.
            if let Some(latest) = &mut latest {
                row["lastMessage"] = if let Some((sender, message)) = latest.remove(&id) {
                    let sender_name = sender.as_deref().and_then(|sender| {
                        members
                            .iter()
                            .find(|m| m.username == sender)
                            .map(|m| m.label.clone())
                            .or_else(|| saved_senders.get(sender).map(|c| c.label.clone()))
                    });
                    match message {
                        Ok(message) => message_summary(&message, sender_name.as_deref()),
                        Err(_) => continue,
                    }
                } else {
                    Value::Null
                };
            }
        }
        Ok(())
    }
}

/// One line of plain text for a normalized message, as the chat list shows it.
pub(crate) fn preview_text(message: &Value) -> String {
    let summary = message_summary(message, None);
    summary["text"].as_str().unwrap_or("Message").to_owned()
}

fn message_summary(message: &Value, sender_name: Option<&str>) -> Value {
    let kind = message["type"].as_i64().unwrap_or(0);
    let app = message["appMessageType"].as_i64();
    let structured = (!message["recall"].is_object())
        .then(|| serde_json::from_value::<crate::MessageSummary>(message["summary"].clone()).ok())
        .flatten();
    let owned_text: Option<String>;
    let text = if message["recall"].is_object() {
        message["recall"]["replacementText"]
            .as_str()
            .filter(|text| !text.is_empty())
            .unwrap_or("Message recalled")
    } else if let Some(summary) = structured
        .as_ref()
        .filter(|summary| !matches!(summary, crate::MessageSummary::Pat { .. }))
    {
        owned_text = Some(summary.fallback_thread_text());
        owned_text.as_deref().unwrap_or("Message")
    } else {
        match (kind, app) {
            (1, _) | (49, Some(1 | 17 | 57 | 74 | 87)) => {
                message["body"].as_str().unwrap_or("Message")
            }
            (49, Some(app))
                if app == i64::from(crate::group_notes::SUBTYPE)
                    || app == i64::from(crate::pats::PAT_APP_SUBTYPE) =>
            {
                message["body"].as_str().unwrap_or("Message")
            }
            (3, _) => "Photo",
            (34, _) => "Voice message",
            (42 | 66 | 67, _) => "Shared contact",
            (43 | 62, _) => "Video",
            (47, _) | (49, Some(8)) => "Sticker",
            (48, _) => "Location",
            (50, _) => "Call",
            (49, Some(6)) => "File",
            (49, Some(19)) => "Chat history",
            (49, Some(40))
                if message["body"]
                    .as_str()
                    .is_some_and(|body| body.starts_with("[Chat History")) =>
            {
                "Chat history"
            }
            (49, _) if message["link"].is_object() => message["link"]["title"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("Shared link"),
            (49, _) => "Shared content",
            (10000, _) => message["body"]
                .as_str()
                .and_then(crate::profile::plain_system_notice)
                .unwrap_or("System message"),
            (10002, _) => "System message",
            _ => "Message",
        }
    };
    let mut text: String = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(160)
        .collect();
    if text.is_empty() {
        text = "Message".into();
    }
    let sender_name = message["senderId"].as_str().and(sender_name);
    let mut out = json!({
        "id":message["id"],"senderId":message["senderId"],"senderName":sender_name,
        "direction":message["direction"],"type":message["type"],
        "text":text,"createdAt":message["createdAt"]
    });
    if let Some(summary) = structured {
        if let Ok(value) = serde_json::to_value(summary.bounded_for_thread_preview()) {
            out["summary"] = value;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unexpanded_big_xml_forwarded_stub_summarizes_as_chat_history() {
        let message = json!({
            "id": "m40",
            "type": 49,
            "appMessageType": 40,
            "body": "[Chat History] Team\n[Chat History unavailable]",
            "senderId": "wxid_alice",
            "direction": "incoming"
        });
        let summary = message_summary(&message, Some("Alice"));
        assert_eq!(summary["text"], "Chat history");
    }
    #[test]
    fn list_and_detail_derive_pin_state_and_unresolved_work_does_not_replace_saved_flags() {
        let temp = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let profile = temp.path().join("account");
        let password = [42u8; 32];
        let (_, keys, _) = wechat_profile::initialize_profile(&profile, &password).unwrap();
        for (relative, sql) in [
            (
                "contact/contact.db",
                "INSERT INTO contact(id,username,flag,local_type,delete_flag,is_in_chat_room)VALUES(1,'peer',2561,1,0,0),(2,'other',1,1,0,0),(3,'room@chatroom',2050,2,0,1);",
            ),
            (
                "session/session.db",
                "INSERT INTO SessionTable(username,unread_count,is_hidden,sort_timestamp,last_timestamp)VALUES('peer',0,0,100,100),('other',0,0,101,101),('room@chatroom',0,0,102,102);",
            ),
        ] {
            let db = rusqlite::Connection::open(profile.join("db_storage").join(relative)).unwrap();
            assert_eq!(
                unsafe { rusqlite::ffi::sqlite3_key(db.handle(), password.as_ptr().cast(), 32) },
                0
            );
            db.execute_batch("PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;").unwrap();
            db.execute_batch(sql).unwrap();
        }
        let store = std::sync::Arc::new(crate::Store::open(&temp.path().join("data")).unwrap());
        store.attach("one", &profile, true).unwrap();
        let key_path = temp.path().join("keys.json");
        keys.write_new(&key_path).unwrap();
        store.set_keys_file("one", &key_path).unwrap();
        let core = Core::new(store, None).unwrap();
        let detail = |name| core.catalog_item("one", "threads", name).unwrap();
        let page = core
            .catalog_page("one", "threads", None, &Default::default())
            .unwrap();
        for (name, expected) in [("peer", true), ("other", false), ("room@chatroom", true)] {
            let listed = page["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|thread| thread["id"] == name)
                .unwrap();
            assert_eq!(listed["pinned"], expected);
            assert_eq!(detail(name)["pinned"], expected);
        }
        assert_eq!(detail("peer")["muted"], true);
        core.store
            .put_runtime("one", "contact-pinning-unresolved:peer", b"receipt")
            .unwrap();
        assert!(detail("peer")["pinned"].is_null());
        assert_eq!(detail("peer")["muted"], true);
        assert_eq!(detail("other")["pinned"], false);
        let reader = core.profile_reader("one").unwrap();
        assert_eq!(
            reader.thread_pinned(&["peer".into()]).unwrap()["peer"],
            Some(true)
        );
        let mut unknown = vec![
            json!({"id":"missing"}),
            json!({"id":"removed","deleted":true}),
        ];
        core.thread_summaries("one", &mut unknown, &reader, Some("synthetic_self"))
            .unwrap();
        assert_eq!(unknown[0].get("pinned"), Some(&Value::Null));
        assert!(unknown[1].get("pinned").is_none());
        core.store
            .clear_runtime("one", "contact-pinning-unresolved:peer")
            .unwrap();
        assert_eq!(detail("peer")["pinned"], true);
    }

    #[test]
    fn summary_is_bounded_plain_text_and_never_exposes_media_xml_or_recalled_text() {
        let base = json!({"id":"one","senderId":"peer","direction":"incoming","type":1,"body":"hello\n  world","createdAt":"now"});
        assert_eq!(message_summary(&base, Some("Peer"))["text"], "hello world");
        let shared = json!({"type":49,"appMessageType":1,"body":"https://example.invalid/shared"});
        assert_eq!(
            message_summary(&shared, None)["text"],
            "https://example.invalid/shared"
        );
        let mut message = base;
        message["body"] = json!("👋".repeat(200));
        assert_eq!(
            message_summary(&message, None)["text"]
                .as_str()
                .unwrap()
                .chars()
                .count(),
            160
        );
        message["type"] = json!(47);
        message["body"] = json!("<msg><emoji secret='not a preview'/></msg>");
        assert_eq!(message_summary(&message, None)["text"], "Sticker");
        message["type"] = json!(49);
        message["appMessageType"] = json!(8);
        assert_eq!(message_summary(&message, None)["text"], "Sticker");
        message["recall"] = json!({"observedAt":"now"});
        assert_eq!(message_summary(&message, None)["text"], "Message recalled");
        message["recall"]["replacementText"] = json!("You recalled a message");
        assert_eq!(
            message_summary(&message, None)["text"],
            "You recalled a message"
        );
        message["recall"]["replacementText"] = json!("");
        assert_eq!(message_summary(&message, None)["text"], "Message recalled");
        message["recall"] = Value::Null;
        for (kind, expected) in [
            (3, "Photo"),
            (34, "Voice message"),
            (43, "Video"),
            (10000, "System message"),
        ] {
            message["type"] = json!(kind);
            assert_eq!(message_summary(&message, None)["text"], expected);
        }
        message["type"] = json!(10000);
        for expected in [
            "\"Eve\" changed the group name to \"Sprint -> Q2\"",
            "\"<Ada>\" changed the group name to \"Book <club>\"",
            "You changed the group name to \"Sprint -> Q2\"",
        ] {
            message["body"] = json!(expected);
            assert_eq!(message_summary(&message, None)["text"], expected);
        }
        for raw in [
            "<sysmsg type=\"unknown\"><k>v</k></sysmsg>",
            "You invited Ada <_wc_custom_link_ href=\"x\">Undo</_wc_custom_link_>",
            "You recalled a message <a href=\"weixin://revoke_edit\">Edit</a>",
        ] {
            message["body"] = json!(raw);
            assert_eq!(message_summary(&message, None)["text"], "System message");
        }
    }

    #[test]
    fn recall_omits_summary_and_active_summary_is_bounded_on_thread_previews() {
        let huge_text = "x".repeat(400);
        let active = json!({
            "id": "m87",
            "type": 49,
            "appMessageType": 87,
            "body": format!("[Group announcement]\n{huge_text}"),
            "summary": { "kind": "group_announcement", "text": huge_text },
            "senderId": "wxid_alice",
            "direction": "incoming"
        });
        let preview = message_summary(&active, Some("Alice"));
        assert_eq!(
            preview["summary"]["text"].as_str().unwrap().chars().count(),
            240
        );

        let recalled = json!({
            "id": "m87",
            "type": 10000,
            "body": "[Message recalled]",
            "summary": { "kind": "group_announcement", "text": "secret" },
            "recall": { "replacementText": "Alice recalled a message" },
            "senderId": "wxid_alice",
            "direction": "incoming"
        });
        let recalled_preview = message_summary(&recalled, Some("Alice"));
        assert_eq!(recalled_preview["text"], "Alice recalled a message");
        assert!(recalled_preview.get("summary").is_none());
    }
}
