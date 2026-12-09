//! The payload type of each consumer event kind, for the TypeScript contracts
//! and the `interfaces/http/events.txt` listing. The kinds themselves are
//! `wechat_store::EventKind`; a payload type names its kind through
//! `wechat_store::EventPayload`, so this table cannot pair a type with the
//! wrong kind.
use schemars::JsonSchema;
use ts_rs::TS;
use wechat_store::{EventAudience, EventKind, EventPayload};

/// One consumer kind's payload type.
pub(crate) struct Payload {
    pub(crate) kind: EventKind,
    /// The type's TypeScript name.
    pub(crate) type_name: String,
    /// The type's JSON schema as the daemon sends it, with its definitions.
    #[cfg(test)]
    pub(crate) schema: fn() -> serde_json::Value,
}

fn payload<T: EventPayload + TS + JsonSchema>() -> Payload {
    Payload {
        kind: T::KIND,
        type_name: T::name(),
        #[cfg(test)]
        schema: schema::<T>,
    }
}

#[cfg(test)]
fn schema<T: JsonSchema>() -> serde_json::Value {
    schemars::generate::SchemaSettings::draft2020_12()
        .with(|settings| settings.contract = schemars::generate::Contract::Serialize)
        .into_generator()
        .into_root_schema_for::<T>()
        .to_value()
}

/// The payload type of every consumer kind, in the order of `EventKind::ALL`.
pub(crate) fn payloads() -> Vec<Payload> {
    vec![
        payload::<wechat_core::MessageCommittedEvent>(),
        payload::<wechat_core::MessageUpdatedEvent>(),
        payload::<wechat_store::MessageRecalledEvent>(),
        payload::<wechat_core::ThreadUpdatedEvent>(),
        payload::<wechat_store::ThreadReadStateEvent>(),
        payload::<wechat_core::GroupUpdatedEvent>(),
        payload::<wechat_core::ContactUpdatedEvent>(),
        payload::<wechat_core::ContactsUpdatedEvent>(),
        payload::<wechat_core::FriendRequestUpdatedEvent>(),
        payload::<wechat_core::ContactLabelsUpdatedEvent>(),
        payload::<wechat_store::AccountUpdatedEvent>(),
        payload::<wechat_core::AccountConnectionEvent>(),
        payload::<wechat_store::AccountSettingsUpdatedEvent>(),
        payload::<wechat_store::OperationUpdatedEvent>(),
        payload::<wechat_store::SendUpdatedEvent>(),
        payload::<wechat_store::JobUpdatedEvent>(),
        payload::<wechat_store::MediaReadyEvent>(),
        payload::<wechat_core::FavoritesSyncEvent>(),
        payload::<wechat_store::StickerCollectionsChangedEvent>(),
        payload::<wechat_store::MetadataChangedEvent>(),
        payload::<wechat_core::MomentNotice>(),
        payload::<wechat_core::MomentNoticeRemoved>(),
    ]
}

fn quoted(kinds: impl Iterator<Item = EventKind>) -> Vec<String> {
    kinds.map(|kind| format!("\"{}\"", kind.as_str())).collect()
}

/// TypeScript declarations of the payload types and the types only they use,
/// which `contracts::typescript` appends.
/// `MomentNotice`, `MomentNoticeRemoved`, `AccountSettings` and
/// `NativeSendIntent` (the TypeScript name of a text send's record) are
/// declared with the routes that return them.
pub(crate) fn declarations() -> Vec<String> {
    let mut declarations = vec![
        EventKind::decl(),
        wechat_core::MessageDirection::decl(),
        wechat_core::MessageChange::decl(),
        wechat_store::ThreadReadEffect::decl(),
        wechat_store::ProfileProjection::decl(),
        wechat_core::ConnectionState::decl(),
        wechat_core::RenewalOutcome::decl(),
        wechat_core::RenewalReport::decl(),
        wechat_core::FavoritesReport::decl(),
        wechat_store::StickerCollectionId::decl(),
        wechat_store::MetadataKind::decl(),
    ];
    let payloads = payloads();
    for payload in &payloads {
        if !matches!(
            payload.type_name.as_str(),
            "MomentNotice" | "MomentNoticeRemoved"
        ) {
            declarations.push(payload_decl(&payload.type_name));
        }
    }
    declarations
}

/// The kind-discriminated event types and the kind lists, written out in full
/// with their doc comments and `export`, for the end of the contracts.
pub(crate) fn typed_events() -> String {
    let entries: Vec<String> = payloads()
        .iter()
        .map(|payload| format!("  \"{}\": {};", payload.kind.as_str(), payload.type_name))
        .collect();
    let audience = |wanted: EventAudience| {
        quoted(
            EventKind::ALL
                .iter()
                .copied()
                .filter(move |kind| kind.audience() == wanted),
        )
        .join(", ")
    };
    [
        format!(
            "/** The data of each documented event kind. */\nexport type NativeEventDataMap = {{\n{}\n}};",
            entries.join("\n")
        ),
        "/** An event kind documented for consumers, with a typed payload. */\nexport type NativeConsumerEventKind = keyof NativeEventDataMap;".into(),
        "/** An event kind kept for diagnosis. Its data is untyped and may change or disappear without notice. */\nexport type NativeDiagnosticEventKind = Exclude<EventKind, NativeConsumerEventKind>;".into(),
        "/** A `NativeEvent` of consumer kind `K`, with its typed data. */\nexport type NativeEventOf<K extends NativeConsumerEventKind> = Omit<NativeEvent, \"kind\" | \"data\"> & { kind: K; data: NativeEventDataMap[K] };".into(),
        "/** A `NativeEvent` of a kind this SDK knows, which narrows on `kind`. */\nexport type NativeKnownEvent = { [K in NativeConsumerEventKind]: NativeEventOf<K> }[NativeConsumerEventKind] | (Omit<NativeEvent, \"kind\"> & { kind: NativeDiagnosticEventKind });".into(),
        format!(
            "/** Every consumer event kind. */\nexport const NATIVE_CONSUMER_EVENT_KINDS = [{}] as const;",
            audience(EventAudience::Consumer)
        ),
        format!(
            "/** Every diagnostic event kind. */\nexport const NATIVE_DIAGNOSTIC_EVENT_KINDS = [{}] as const;",
            audience(EventAudience::Diagnostic)
        ),
    ]
    .join("\n")
        + "\n"
}

/// The declaration of the payload type named `name`.
fn payload_decl(name: &str) -> String {
    match name {
        "MessageCommittedEvent" => wechat_core::MessageCommittedEvent::decl(),
        "MessageUpdatedEvent" => wechat_core::MessageUpdatedEvent::decl(),
        "MessageRecalledEvent" => wechat_store::MessageRecalledEvent::decl(),
        "ThreadUpdatedEvent" => wechat_core::ThreadUpdatedEvent::decl(),
        "ThreadReadStateEvent" => wechat_store::ThreadReadStateEvent::decl(),
        "GroupUpdatedEvent" => wechat_core::GroupUpdatedEvent::decl(),
        "ContactUpdatedEvent" => wechat_core::ContactUpdatedEvent::decl(),
        "ContactsUpdatedEvent" => wechat_core::ContactsUpdatedEvent::decl(),
        "FriendRequestUpdatedEvent" => wechat_core::FriendRequestUpdatedEvent::decl(),
        "ContactLabelsUpdatedEvent" => wechat_core::ContactLabelsUpdatedEvent::decl(),
        "AccountUpdatedEvent" => wechat_store::AccountUpdatedEvent::decl(),
        "AccountConnectionEvent" => wechat_core::AccountConnectionEvent::decl(),
        "AccountSettingsUpdatedEvent" => wechat_store::AccountSettingsUpdatedEvent::decl(),
        "OperationUpdatedEvent" => wechat_store::OperationUpdatedEvent::decl(),
        "SendUpdatedEvent" => wechat_store::SendUpdatedEvent::decl(),
        "JobUpdatedEvent" => wechat_store::JobUpdatedEvent::decl(),
        "MediaReadyEvent" => wechat_store::MediaReadyEvent::decl(),
        "FavoritesSyncEvent" => wechat_core::FavoritesSyncEvent::decl(),
        "StickerCollectionsChangedEvent" => wechat_store::StickerCollectionsChangedEvent::decl(),
        "MetadataChangedEvent" => wechat_store::MetadataChangedEvent::decl(),
        other => panic!("declare the payload type {other} in payload_decl"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_consumer_kind_has_one_payload_type_and_no_diagnostic_kind_has_one() {
        let payloads = payloads();
        let consumer: Vec<EventKind> = EventKind::ALL
            .iter()
            .copied()
            .filter(|kind| kind.audience() == EventAudience::Consumer)
            .collect();
        let typed: Vec<EventKind> = payloads.iter().map(|payload| payload.kind).collect();
        assert_eq!(
            typed, consumer,
            "list each consumer kind's payload in EventKind order"
        );
    }

    /// A text send's record is declared once in TypeScript, as the routes'
    /// `NativeSendIntent`; the store type must keep the same fields.
    #[test]
    fn a_text_send_record_matches_the_route_contract() {
        let intent = wechat_store::SendIntent {
            id: "send".into(),
            account_id: "one".into(),
            destination: "peer".into(),
            state: "accepted".into(),
            client_id: "client".into(),
            server_id: Some("1".into()),
            local_message_id: Some("message".into()),
            error_code: Some("code".into()),
            created_at: "2026-01-01T00:00:00Z".into(),
        };
        let value = serde_json::to_value(&intent).unwrap();
        let contract: crate::contracts::NativeSendIntent =
            serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(contract).unwrap(), value);
        assert_eq!(wechat_store::SendIntent::name(), "NativeSendIntent");
    }
}
