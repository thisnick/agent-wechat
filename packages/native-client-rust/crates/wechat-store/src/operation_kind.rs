//! Typed account operation kinds stored in the `operations` table.
use serde::{Deserialize, Serialize};

/// Kind of an account operation stored in the `operations` table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OperationKind {
    #[serde(rename = "login")]
    Login,
    #[serde(rename = "logout")]
    Logout,
    #[serde(rename = "forget_credentials")]
    ForgetCredentials,
    #[serde(rename = "sync")]
    Sync,
    #[serde(rename = "metadata")]
    Metadata,
    #[serde(rename = "media-writeback")]
    MediaWriteback,
    #[serde(rename = "message_recall")]
    MessageRecall,
    #[serde(rename = "group_mutation")]
    GroupMutation,
    #[serde(rename = "contact_mutation")]
    ContactMutation,
    #[serde(rename = "message_forward")]
    MessageForward,
    #[serde(rename = "moment_comment")]
    MomentComment,
    #[serde(rename = "moment_post")]
    MomentPost,
}

impl OperationKind {
    /// Every known operation kind.
    pub const ALL: &'static [Self] = &[
        Self::Login,
        Self::Logout,
        Self::ForgetCredentials,
        Self::Sync,
        Self::Metadata,
        Self::MediaWriteback,
        Self::MessageRecall,
        Self::GroupMutation,
        Self::ContactMutation,
        Self::MessageForward,
        Self::MomentComment,
        Self::MomentPost,
    ];

    /// The wire and database name of this operation kind.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Login => "login",
            Self::Logout => "logout",
            Self::ForgetCredentials => "forget_credentials",
            Self::Sync => "sync",
            Self::Metadata => "metadata",
            Self::MediaWriteback => "media-writeback",
            Self::MessageRecall => "message_recall",
            Self::GroupMutation => "group_mutation",
            Self::ContactMutation => "contact_mutation",
            Self::MessageForward => "message_forward",
            Self::MomentComment => "moment_comment",
            Self::MomentPost => "moment_post",
        }
    }

    /// Parses a stored operation kind name, or `None` for an unknown kind.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "login" => Some(Self::Login),
            "logout" => Some(Self::Logout),
            "forget_credentials" => Some(Self::ForgetCredentials),
            "sync" => Some(Self::Sync),
            "metadata" => Some(Self::Metadata),
            "media-writeback" => Some(Self::MediaWriteback),
            "message_recall" => Some(Self::MessageRecall),
            "group_mutation" => Some(Self::GroupMutation),
            "contact_mutation" => Some(Self::ContactMutation),
            "message_forward" => Some(Self::MessageForward),
            "moment_comment" => Some(Self::MomentComment),
            "moment_post" => Some(Self::MomentPost),
            _ => None,
        }
    }

    /// Whether an operation of this kind reaching `state` appends
    /// `operation.updated` to the account event log. A `metadata` operation (a
    /// contact, avatar, label or group refresh or sync, which clients such as
    /// the bundled UI start often) announces only its final state; its queued
    /// and running steps stay readable through the operations route. Every
    /// other kind announces each state.
    pub fn announces(self, state: &str) -> bool {
        !matches!(self, Self::Metadata) || is_final_state(state)
    }

    /// [`Self::announces`] for a stored kind name. Unknown kinds announce every
    /// state, so future or test kinds are not silently dropped.
    pub fn name_announces(name: &str, state: &str) -> bool {
        Self::from_name(name).is_none_or(|kind| kind.announces(state))
    }
}

/// Operation states after which an operation never changes again: the same
/// set the operations table refuses to update.
const FINAL_STATES: [&str; 7] = [
    "cancelled",
    "succeeded",
    "failed",
    "expired",
    "rejected",
    "needs_login",
    "needs_review",
];

/// Whether an operation in `state` has finished.
fn is_final_state(state: &str) -> bool {
    FINAL_STATES.contains(&state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Operation, Store};
    use serde_json::Value;

    #[test]
    fn operation_kind_names_match_serde_and_round_trip() {
        let mut seen = std::collections::BTreeSet::new();
        for kind in OperationKind::ALL {
            assert_eq!(serde_json::to_value(kind).unwrap(), kind.as_str());
            assert!(seen.insert(kind.as_str()), "{}", kind.as_str());
            assert_eq!(OperationKind::from_name(kind.as_str()), Some(*kind));
            let parsed: OperationKind = serde_json::from_value(kind.as_str().into()).unwrap();
            assert_eq!(parsed, *kind);
        }
        assert_eq!(OperationKind::from_name("unknown"), None);
        assert!(!OperationKind::Metadata.announces("queued"));
        assert!(!OperationKind::Metadata.announces("running"));
        assert!(OperationKind::Metadata.announces("succeeded"));
        assert!(OperationKind::Metadata.announces("failed"));
        assert!(OperationKind::Login.announces("running"));
        assert!(OperationKind::Sync.announces("queued"));
        assert!(OperationKind::name_announces("unknown", "running"));
    }

    #[test]
    fn metadata_operations_announce_only_their_final_state() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(&temp.path().join("data")).unwrap();
        store.create_account("test").unwrap();
        let operation_events = |store: &Store| {
            store
                .events("test", 0, 100)
                .unwrap()
                .into_iter()
                .map(|e| {
                    (
                        e.data["id"].as_str().unwrap().to_owned(),
                        e.data["state"].as_str().unwrap().to_owned(),
                    )
                })
                .collect::<Vec<_>>()
        };

        let mut meta = Operation {
            id: "meta-1".into(),
            account_id: "test".into(),
            kind: OperationKind::Metadata.as_str().into(),
            state: "queued".into(),
            result: Value::Null,
            created_at: "2026-01-01T00:00:00Z".into(),
            updated_at: "2026-01-01T00:00:00Z".into(),
        };
        store.save_operation(&meta).unwrap();
        meta.state = "running".into();
        meta.updated_at = "2026-01-01T00:00:01Z".into();
        store.save_operation(&meta).unwrap();
        // Queued and running stay readable (GET /account-operations/{id})
        // but are not announced.
        let stored = store.operation("test", "meta-1").unwrap();
        assert_eq!(stored.state, "running");
        assert!(operation_events(&store).is_empty());
        // Its final state is announced, so a caller that started it hears back.
        meta.state = "succeeded".into();
        meta.updated_at = "2026-01-01T00:00:02Z".into();
        store.save_operation(&meta).unwrap();
        assert_eq!(
            operation_events(&store),
            [("meta-1".into(), "succeeded".into())]
        );

        // An interrupted metadata operation's recovery to `failed` is
        // announced too.
        let mut interrupted = meta.clone();
        interrupted.id = "meta-2".into();
        interrupted.state = "running".into();
        store.save_operation(&interrupted).unwrap();
        assert_eq!(store.recover_interrupted_operations("test").unwrap(), 1);
        let recovered = store.operation("test", "meta-2").unwrap();
        assert_eq!(recovered.state, "failed");
        assert_eq!(recovered.result["code"], "operation_interrupted");
        assert_eq!(
            operation_events(&store)[1],
            ("meta-2".into(), "failed".into())
        );

        // Non-metadata operations still emit `operation.updated`.
        store
            .save_operation(&Operation {
                id: "sync-1".into(),
                account_id: "test".into(),
                kind: OperationKind::Sync.as_str().into(),
                state: "running".into(),
                result: Value::Null,
                created_at: "2026-01-01T00:00:02Z".into(),
                updated_at: "2026-01-01T00:00:02Z".into(),
            })
            .unwrap();
        let events = store.events("test", 0, 100).unwrap();
        assert_eq!(events.len(), 3);
        assert_eq!(events[2].kind, "operation.updated");
        assert_eq!(events[2].data["id"], "sync-1");
        assert_eq!(events[2].data["kind"], "sync");
    }
}
