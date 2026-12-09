//! The kinds of event the account event log records, and the one way to
//! append each of them.
//!
//! Every event's `kind` is an [`EventKind`]. A consumer kind carries a typed
//! payload, a type that implements [`EventPayload`] and is listed in
//! `interfaces/http/events.txt`; a diagnostic kind carries untyped data in a
//! [`Diagnostic`] and may change without notice. The kind strings on the wire
//! are the serde names below.
use anyhow::Result;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;

/// Who an event kind is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventAudience {
    /// Documented and stable: its payload type is listed and changes only
    /// with a changeset.
    Consumer,
    /// Reports what the daemon did, for diagnosis. Its data is untyped and may
    /// change or disappear without notice.
    Diagnostic,
}

/// Declares [`EventKind`] from one list, so each kind's wire name, audience
/// and documentation cannot drift apart.
macro_rules! event_kinds {
    ($($(#[doc = $doc:literal])+ $variant:ident = $name:literal, $audience:ident;)+) => {
        /// Kind of an entry in the account event log, the `kind` of a `NativeEvent`.
        #[derive(
            Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, ts_rs::TS,
            schemars::JsonSchema,
        )]
        pub enum EventKind {
            $($(#[doc = $doc])+ #[serde(rename = $name)] $variant,)+
        }

        impl EventKind {
            /// Every kind, in declaration order.
            pub const ALL: &'static [EventKind] = &[$(Self::$variant),+];

            /// The kind's name on the wire.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $name,)+
                }
            }

            /// Whether the kind is documented for consumers or only diagnostic.
            pub const fn audience(self) -> EventAudience {
                match self {
                    $(Self::$variant => EventAudience::$audience,)+
                }
            }
        }
    };
}

event_kinds! {
    /// A message was saved in the profile: received, sent from this account
    /// on any device, or found again during catch-up. Announced once per
    /// message.
    MessageCommitted = "message.committed", Consumer;
    /// A saved message changed after it was announced. `change` says why when
    /// the daemon knows.
    MessageUpdated = "message.updated", Consumer;
    /// A message was recalled, by its sender or by this account.
    MessageRecalled = "message.recalled", Consumer;
    /// A chat's entry in the chat list changed, such as its pin, fold or
    /// mute setting. Read the chat again.
    ThreadUpdated = "thread.updated", Consumer;
    /// Messages in a chat were marked read, here or on another device.
    ThreadReadState = "thread.read-state", Consumer;
    /// A group's details, settings or members changed.
    GroupUpdated = "group.updated", Consumer;
    /// A contact changed: an edit made here, a deletion, or a change from
    /// WeChat Work contacts.
    ContactUpdated = "contact.updated", Consumer;
    /// A contact's record changed in a sync from WeChat.
    ContactsUpdated = "contacts.updated", Consumer;
    /// A friend request arrived, changed or was answered.
    FriendRequestUpdated = "friend_request.updated", Consumer;
    /// The account's contact labels were fetched and saved again.
    ContactLabelsUpdated = "contacts.labels.updated", Consumer;
    /// The account's sign-in or connection state changed.
    AccountUpdated = "account.updated", Consumer;
    /// The connection to WeChat changed: a session was renewed, or the
    /// account needs to sign in again.
    AccountConnection = "account.connection", Consumer;
    /// The account's daemon settings were changed.
    AccountSettingsUpdated = "account.settings_updated", Consumer;
    /// An operation moved to a new state.
    OperationUpdated = "operation.updated", Consumer;
    /// A send moved to a new state.
    SendUpdated = "send.updated", Consumer;
    /// A media job moved to a new state or reported progress.
    JobUpdated = "job.updated", Consumer;
    /// An attachment's bytes became available to read.
    MediaReady = "media.ready", Consumer;
    /// A Favorites sync run finished.
    FavoritesSync = "favorites.sync", Consumer;
    /// The saved stickers or the added sticker packs changed.
    StickerCollectionsChanged = "sticker-collections.changed", Consumer;
    /// Contact, group, sticker or avatar details fetched from WeChat were
    /// saved in the profile.
    MetadataChanged = "metadata.changed", Consumer;
    /// A Moments notice (a like, comment or reply on a post) was saved.
    MomentNoticeCommitted = "moment_notice.committed", Consumer;
    /// A Moments notice was removed.
    MomentNoticeRemoved = "moment_notice.removed", Consumer;
    /// The persistent connection to WeChat connected, was notified or is
    /// reconnecting.
    AccountPush = "account.push", Diagnostic;
    /// A sync command was examined and needed no change, or this build skips
    /// it.
    AccountControlObserved = "account.control_observed", Diagnostic;
    /// A batch of sync commands was received and is waiting to be projected.
    SyncReceived = "sync.received", Diagnostic;
    /// The sync checkpoint was saved in the profile.
    SyncCommitted = "sync.committed", Diagnostic;
    /// Sync commands could not be projected into the profile.
    ProjectionBlocked = "projection.blocked", Diagnostic;
    /// A group refresh is held because its details cannot be fetched.
    GroupRefreshBlocked = "group.refresh_blocked", Diagnostic;
    /// Progress of a contact sync.
    ContactsSync = "contacts.sync", Diagnostic;
    /// Progress of a WeChat Work contact sync.
    ContactsOpenimSync = "contacts.openim_sync", Diagnostic;
    /// A WeChat Work contact detail job changed state.
    ContactsOpenimJob = "contacts.openim_job", Diagnostic;
    /// A saved attachment was checked against the profile and repaired if
    /// needed.
    MediaWritebackExamined = "media.writeback_examined", Diagnostic;
    /// An automatic download was queued, or could not be.
    MediaAutoDownload = "media.auto-download", Diagnostic;
    /// The saved sign-in was written to the profile.
    CredentialsProjected = "credentials.projected", Diagnostic;
    /// The profile needs attention before it can be recovered.
    ProfileRecoveryPending = "profile.recovery-pending", Diagnostic;
    /// A profile database was converted to WAL journaling.
    ProfileWalConversion = "profile.wal-conversion", Diagnostic;
    /// A profile database was left in its journal mode.
    ProfileWalConversionSkipped = "profile.wal-conversion-skipped", Diagnostic;
}

/// The typed payload of a consumer event kind.
pub trait EventPayload: Serialize {
    /// The kind this payload is announced as.
    const KIND: EventKind;
}

/// What can be appended to the event log: an [`EventPayload`], or the data
/// of a diagnostic kind in a [`Diagnostic`].
pub trait EventData: Serialize {
    /// The kind recorded with the data.
    fn kind(&self) -> EventKind;
}

impl<T: EventPayload> EventData for T {
    fn kind(&self) -> EventKind {
        T::KIND
    }
}

/// The untyped data of a diagnostic event kind.
pub struct Diagnostic {
    kind: EventKind,
    data: Value,
}

impl Diagnostic {
    /// Data for `kind`, which must be a diagnostic kind: a consumer kind is
    /// appended through its payload type.
    pub fn new(kind: EventKind, data: Value) -> Self {
        debug_assert_eq!(
            kind.audience(),
            EventAudience::Diagnostic,
            "{} has a payload type",
            kind.as_str()
        );
        Self { kind, data }
    }
}

impl Serialize for Diagnostic {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.data.serialize(serializer)
    }
}

impl EventData for Diagnostic {
    fn kind(&self) -> EventKind {
        self.kind
    }
}

/// Inserts one event without trimming the log and returns its sequence
/// number, one above the highest. Every write to the `events` table goes
/// through here, so the kind is always an [`EventKind`].
pub(crate) fn insert_event(
    db: &Connection,
    data: &impl EventData,
    created_at: &str,
) -> Result<i64> {
    db.execute(
        "INSERT INTO events(kind,data_json,created_at) VALUES(?1,?2,?3)",
        params![
            data.kind().as_str(),
            serde_json::to_string(data)?,
            created_at
        ],
    )?;
    Ok(db.last_insert_rowid())
}

/// [`insert_event`] stamped with the current time.
pub(crate) fn insert_event_now(db: &Connection, data: &impl EventData) -> Result<i64> {
    insert_event(db, data, &chrono::Utc::now().to_rfc3339())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_names_match_serde_and_are_unique() {
        let mut seen = std::collections::BTreeSet::new();
        for kind in EventKind::ALL {
            assert_eq!(serde_json::to_value(kind).unwrap(), kind.as_str());
            assert!(
                seen.insert(kind.as_str()),
                "{} is listed twice",
                kind.as_str()
            );
            let parsed: EventKind = serde_json::from_value(kind.as_str().into()).unwrap();
            assert_eq!(parsed, *kind);
        }
    }

    #[test]
    fn diagnostic_data_is_written_unchanged_with_its_kind() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE events(sequence INTEGER PRIMARY KEY,kind TEXT NOT NULL,data_json TEXT NOT NULL,created_at TEXT NOT NULL)",
        )
        .unwrap();
        let data = Diagnostic::new(
            EventKind::AccountPush,
            serde_json::json!({"state":"connected"}),
        );
        assert_eq!(insert_event(&db, &data, "t").unwrap(), 1);
        assert_eq!(insert_event(&db, &data, "t").unwrap(), 2);
        let (kind, json): (String, String) = db
            .query_row(
                "SELECT kind,data_json FROM events WHERE sequence=2",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(kind, "account.push");
        assert_eq!(json, r#"{"state":"connected"}"#);
    }
}
