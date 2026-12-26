//! Deterministic in-memory message reminder fixture for the local simulator.
//! Stores pending reminders per simulator `(address, own_username)` instance
//! so UI scenes, journeys, and `client:dev` exercise the real daemon routes.
use anyhow::Result;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};
use wechat_protocol::message_reminders::{MessageReminderInput, PendingMessageReminder};

#[derive(Default)]
struct AccountReminders {
    next_id: u64,
    items: Vec<PendingMessageReminder>,
}

type Key = (SocketAddr, String);

fn store() -> &'static Mutex<BTreeMap<Key, AccountReminders>> {
    static STORE: OnceLock<Mutex<BTreeMap<Key, AccountReminders>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn now_unix_secs() -> u32 {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    u32::try_from(secs).unwrap_or(u32::MAX)
}

pub(crate) fn create_message_reminder(
    address: SocketAddr,
    own_username: &str,
    input: &MessageReminderInput,
) -> Result<String> {
    let mut guard = store()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let entry = guard.entry((address, own_username.to_owned())).or_default();
    entry.next_id += 1;
    let id = format!("{}@sim-nrid", entry.next_id);
    entry.items.push(PendingMessageReminder {
        id: id.clone(),
        chat: input.chat.clone(),
        chat_name: None,
        server_message_id: input.server_message_id,
        text: input.text.clone(),
        remind_at: input.remind_at,
        created_at: Some(now_unix_secs()),
    });
    Ok(id)
}

pub(crate) fn remove_message_reminder(
    address: SocketAddr,
    own_username: &str,
    id: &str,
) -> Result<()> {
    let mut guard = store()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(entry) = guard.get_mut(&(address, own_username.to_owned())) {
        entry.items.retain(|item| item.id != id);
    }
    Ok(())
}

pub(crate) fn message_reminders(
    address: SocketAddr,
    own_username: &str,
) -> Result<Vec<PendingMessageReminder>> {
    let now = now_unix_secs();
    let mut guard = store()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(entry) = guard.get_mut(&(address, own_username.to_owned())) else {
        return Ok(Vec::new());
    };
    entry.items.retain(|item| item.remind_at > now);
    Ok(entry.items.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr};

    #[test]
    fn reminder_fixture_creates_lists_and_removes_isolated_by_address() {
        let addr_a = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 41001);
        let addr_b = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 41002);
        let future = now_unix_secs() + 3600;
        let id = create_message_reminder(
            addr_a,
            "sim_alex",
            &MessageReminderInput {
                chat: "mei".into(),
                server_message_id: 9001,
                text: "Submit Q4 receipts".into(),
                remind_at: future,
            },
        )
        .unwrap();
        assert!(id.ends_with("@sim-nrid"));
        let listed_a = message_reminders(addr_a, "sim_alex").unwrap();
        assert_eq!(listed_a.len(), 1);
        assert_eq!(listed_a[0].id, id);
        assert_eq!(listed_a[0].chat, "mei");
        assert_eq!(listed_a[0].server_message_id, 9001);
        assert!(message_reminders(addr_b, "sim_alex").unwrap().is_empty());

        remove_message_reminder(addr_a, "sim_alex", &id).unwrap();
        assert!(message_reminders(addr_a, "sim_alex").unwrap().is_empty());
    }
}
