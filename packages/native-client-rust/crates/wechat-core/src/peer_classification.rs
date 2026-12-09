use crate::Core;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use ts_rs::TS;
use wechat_profile::{OpenImContactDetails, OpenImCustomLine, PeerMetadata, ProfileReader};

/// What kind of peer this is. It is separate from the chat type and from whether the peer is in your contacts.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PeerCategory {
    /// No category is established. Do not assume a personal account or a friend.
    #[default]
    Unknown,
    /// A built-in peer such as File Transfer.
    System,
    /// A group chat.
    Group,
    /// An official or business account.
    Business,
    /// A WeCom contact.
    Openim,
    /// A WeCom customer-service identity.
    OpenimCustomerService,
}

/// The family of IDs a peer's ID belongs to, worked out from the ID itself. It does not grant any
/// extra actions.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PeerNamespace {
    /// An ordinary WeChat ID, including groups ending with `@chatroom`.
    #[default]
    Wechat,
    /// An ID containing `@openim`, a WeCom contact.
    Openim,
    /// An ID containing `@kefu.openim`, a WeCom customer-service identity.
    OpenimCustomerService,
    /// A group ID containing `@im.chatroom`.
    ImChatroom,
    /// An ID ending with `@qy_u` (a person) or `@qy_g` (a group).
    Qy,
    /// An ID containing `@weclaw`.
    Weclaw,
    /// Any other ID containing `@` that matches no known family.
    Other,
}

/// Kind of business account, worked out from the numeric `businessType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PeerBusinessKind {
    /// An official account (business type 0).
    OfficialAccount,
    /// A service account (business type 1).
    ServiceAccount,
    /// An enterprise account (business type 2).
    Enterprise,
    /// An enterprise child account (business type 3).
    EnterpriseChild,
    /// A photo account (business type 5).
    PhotoAccount,
}

/// A label in one language.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PeerWording {
    /// The language of the text, as the number WeChat stores. Choose the language to show in your
    /// app.
    pub language_id: i32,
    /// The label text.
    pub text: String,
}

/// Reference to an account type for one language, from the saved WeCom application data. The label
/// of the account type is not included.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PeerApplication {
    /// The language this entry applies to, as the number WeChat stores.
    pub language_id: i32,
    /// ID of the account type for this language. Null when none is saved.
    pub account_type_id: Option<String>,
    /// True when the profile also holds the label for this account type and language. The label
    /// itself is not returned.
    pub account_type_cached: bool,
}

/// What tapping a WeCom custom profile line does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PeerOpenImAction {
    /// The action number WeCom gives the line. Null when only its details are saved.
    #[serde(rename = "type")]
    #[ts(type = "number | null")]
    pub kind: Option<i64>,
    /// Web address to open. Null when none is saved.
    pub url: Option<String>,
    /// Phone number to call. Null when none is saved.
    pub tel: Option<String>,
    /// Email address to write to. Null when none is saved.
    pub mail_to: Option<String>,
    /// Name of the Mini Program or account to open. Null when none is saved.
    pub name: Option<String>,
    /// Page to open in that Mini Program. Null when none is saved.
    pub page_path: Option<String>,
}

/// One custom line a WeCom contact's company shows on their profile, such as a job title or a
/// phone number.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PeerOpenImCustomInfo {
    /// The line's title.
    pub title: String,
    /// The line's text. A company wording the profile has saved replaces its ID.
    pub text: String,
    /// The line's icon. Null when none is saved.
    pub icon_url: Option<String>,
    /// What tapping the line does. Absent when the line has no action.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub action: Option<PeerOpenImAction>,
    /// Images shown with the line.
    pub image_urls: Vec<String>,
}

/// Saved WeCom (OpenIM) details for a peer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PeerOpenIm {
    /// ID of the WeCom application the peer belongs to. Null when none is saved.
    pub app_id: Option<String>,
    /// ID of the set of labels in `wordings`. Null when none is saved.
    pub wording_id: Option<String>,
    /// Localized labels for the peer, one per language.
    pub wordings: Vec<PeerWording>,
    /// Account type references, one per language.
    pub applications: Vec<PeerApplication>,
    /// The custom lines the peer's company shows on their profile, in order. Empty when none are
    /// saved.
    pub custom_info: Vec<PeerOpenImCustomInfo>,
    /// The peer's Channels username. Null when none is saved.
    pub channels_username: Option<String>,
}

/// A contact's gender, as their saved details give it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ContactGender {
    /// Saved as 1.
    Male,
    /// Saved as 2.
    Female,
}

impl ContactGender {
    /// The gender a saved sex value names: 1 male, 2 female, nothing for any other value.
    pub(crate) fn from_code(code: u32) -> Option<Self> {
        match code {
            1 => Some(Self::Male),
            2 => Some(Self::Female),
            _ => None,
        }
    }
}

/// What kind of peer this is, worked out from the saved profile each time it is read.
/// Missing details do not mean the peer is an ordinary person or that you are not subscribed to it.
#[derive(
    Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub struct PeerClassification {
    pub category: PeerCategory,
    pub namespace: PeerNamespace,
    /// Numeric service type saved for a business account: 0 official account, 1 service account, 2
    /// enterprise, 3 enterprise child, 5 photo account. Null for other peers and when the saved
    /// values conflict.
    pub business_type: Option<i32>,
    pub business_kind: Option<PeerBusinessKind>,
    /// Saved WeCom details, present for `openim` and `openim_customer_service` peers when the
    /// profile has them. Null otherwise.
    pub open_im: Option<PeerOpenIm>,
}

fn system_peer(id: &str) -> bool {
    matches!(
        id,
        "filehelper"
            | "weixin"
            | "weibo"
            | "fmessage"
            | "floatbottle"
            | "medianote"
            | "qmessage"
            | "tmessage"
            | "masssendapp"
            | "newsapp"
            | "blogapp"
            | "qqmail"
            | "qqsync"
            | "lbsapp"
            | "shakeapp"
            | "brandsessionholder"
            | "brandservicesessionholder"
            | "appbrandcustomerservicemsg"
            | "service_officialaccounts"
            | "notifymessage"
            | "notification_messages"
            | "@placeholder_foldgroup"
            | "@opencustomerservicemsg"
            | "wa_app_kefu_message"
            | "wxzhifu"
            | "gh_22b87fa7cb3c"
            | "gh_43f2581f6fd6"
            | "gh_3dfda90e39d6"
            | "gh_25d9ac85a4bc"
            | "gh_579db1f2cf89"
    )
}

pub(crate) fn peer_classification(id: &str, metadata: Option<&PeerMetadata>) -> PeerClassification {
    let namespace = if id.contains("@kefu.openim") {
        PeerNamespace::OpenimCustomerService
    } else if id.contains("@openim") {
        PeerNamespace::Openim
    } else if id.contains("@im.chatroom") {
        PeerNamespace::ImChatroom
    } else if id.ends_with("@qy_u") || id.ends_with("@qy_g") {
        PeerNamespace::Qy
    } else if id.contains("@weclaw") {
        PeerNamespace::Weclaw
    } else if id.contains('@') && !id.contains("@chatroom") && !id.ends_with("@stranger") {
        PeerNamespace::Other
    } else {
        PeerNamespace::Wechat
    };
    let mut classification = PeerClassification {
        namespace,
        ..Default::default()
    };
    if system_peer(id) {
        classification.category = PeerCategory::System;
    } else if id.contains("@chatroom")
        || namespace == PeerNamespace::ImChatroom
        || id.ends_with("@qy_g")
    {
        classification.category = PeerCategory::Group;
    } else if matches!(
        namespace,
        PeerNamespace::Openim | PeerNamespace::OpenimCustomerService
    ) {
        classification.category = if namespace == PeerNamespace::Openim {
            PeerCategory::Openim
        } else {
            PeerCategory::OpenimCustomerService
        };
        classification.open_im = metadata.and_then(|metadata| {
            let openim = metadata.openim.as_ref()?;
            Some(PeerOpenIm {
                app_id: openim.app_id.clone(),
                wording_id: openim.wording_id.clone(),
                wordings: openim
                    .wordings
                    .iter()
                    .filter_map(|wording| {
                        Some(PeerWording {
                            language_id: i32::try_from(wording.language_id).ok()?,
                            text: wording.wording.clone(),
                        })
                    })
                    .collect(),
                applications: openim
                    .applications
                    .iter()
                    .filter_map(|application| {
                        Some(PeerApplication {
                            language_id: i32::try_from(application.language_id).ok()?,
                            account_type_id: application.account_type_id.clone(),
                            account_type_cached: application.account_type_cached,
                        })
                    })
                    .collect(),
                custom_info: Vec::new(),
                channels_username: None,
            })
        });
    } else if namespace == PeerNamespace::Wechat && !id.contains('@') {
        if let Some(metadata) = metadata {
            let admitted = matches!(metadata.local_type, Some(0..=4))
                && metadata
                    .verify_flag
                    .and_then(|flag| u32::try_from(flag).ok())
                    .is_some_and(|flag| flag & 8 != 0);
            if admitted && (metadata.business.is_some() || metadata.contact_service_type.is_some())
            {
                classification.category = PeerCategory::Business;
                let table_type = metadata
                    .business
                    .as_ref()
                    .and_then(|business| business.service_type)
                    .and_then(|value| i32::try_from(value).ok());
                classification.business_type = match (metadata.contact_service_type, table_type) {
                    (Some(contact), Some(table)) if contact != table => None,
                    (Some(contact), _) => Some(contact),
                    (_, table) => table,
                };
                classification.business_kind = match classification.business_type {
                    Some(0) => Some(PeerBusinessKind::OfficialAccount),
                    Some(1) => Some(PeerBusinessKind::ServiceAccount),
                    Some(2) => Some(PeerBusinessKind::Enterprise),
                    Some(3) => Some(PeerBusinessKind::EnterpriseChild),
                    Some(5) => Some(PeerBusinessKind::PhotoAccount),
                    _ => None,
                };
            }
        }
    }
    classification
}

fn non_empty(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_owned())
}

fn custom_info(line: &OpenImCustomLine) -> PeerOpenImCustomInfo {
    let action = PeerOpenImAction {
        kind: line.action,
        url: non_empty(&line.url),
        tel: non_empty(&line.tel),
        mail_to: non_empty(&line.mail_to),
        name: non_empty(&line.name),
        page_path: non_empty(&line.page_path),
    };
    let empty = action.kind.is_none()
        && action.url.is_none()
        && action.tel.is_none()
        && action.mail_to.is_none()
        && action.name.is_none()
        && action.page_path.is_none();
    PeerOpenImCustomInfo {
        title: line.title.clone(),
        text: line.text.clone(),
        icon_url: non_empty(&line.icon),
        action: (!empty).then_some(action),
        image_urls: line.image_urls.clone(),
    }
}

/// Add what Linux shows from a WeCom contact's saved details: their custom profile lines and
/// Channels username. The anti-spam ticket in the same details is never copied.
pub(crate) fn add_openim_details(
    classification: &mut PeerClassification,
    details: &OpenImContactDetails,
) {
    let openim = classification.open_im.get_or_insert_with(|| PeerOpenIm {
        app_id: None,
        wording_id: None,
        wordings: Vec::new(),
        applications: Vec::new(),
        custom_info: Vec::new(),
        channels_username: None,
    });
    openim.custom_info = details.custom_lines.iter().map(custom_info).collect();
    openim.channels_username = non_empty(&details.channels_username);
}

pub(crate) fn openim_peer(id: &str) -> bool {
    id.contains("@openim") || id.contains("@kefu.openim")
}

/// A contact's saved gender: from the saved WeCom details for a WeCom contact, nothing for
/// anyone else. Details this build can't read leave it unknown.
pub(crate) fn saved_gender(reader: &ProfileReader, id: &str) -> Option<ContactGender> {
    if !openim_peer(id) {
        return None;
    }
    let details = reader.openim_details(id).ok().flatten()?;
    ContactGender::from_code(details.sex)
}

impl Core {
    pub(crate) fn classify_peers(
        &self,
        account: &str,
        rows: &mut [Value],
        reader: &ProfileReader,
    ) -> Result<()> {
        let ids: Vec<_> = rows
            .iter()
            .filter(|row| row["deleted"] != true)
            .filter_map(|row| row["id"].as_str().map(str::to_owned))
            .collect();
        // Thread history can remain readable while contact metadata is unavailable.
        // Preserve those resources and report unknown category/metadata.
        let metadata = reader.peer_metadata(&ids).unwrap_or_default();
        for row in rows.iter_mut().filter(|row| row["deleted"] != true) {
            let Some(id) = row["id"].as_str() else {
                continue;
            };
            let mut classification = peer_classification(id, metadata.get(id));
            if openim_peer(id) {
                // Details this build can't read leave them out; the read goes on.
                if let Some(details) = reader.openim_details(id).ok().flatten() {
                    add_openim_details(&mut classification, &details);
                }
                if let Some(openim) = metadata.get(id).and_then(|item| item.openim.as_ref()) {
                    // A queue failure never fails the read.
                    let _ = self.refresh_stale_openim_label(account, reader, openim);
                }
            }
            row["classification"] = json!(classification);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata() -> PeerMetadata {
        PeerMetadata {
            local_type: Some(1),
            flag: Some(1),
            delete_flag: Some(0),
            verify_flag: Some(8),
            contact_service_type: None,
            business: None,
            openim: None,
        }
    }

    #[test]
    fn ordinary_contact_and_missing_metadata_do_not_claim_a_person_or_friend() {
        let metadata = metadata();
        assert_eq!(
            peer_classification("person", Some(&metadata)).category,
            PeerCategory::Unknown
        );
        assert_eq!(
            peer_classification("gh_synthetic", None).category,
            PeerCategory::Unknown
        );
        assert_eq!(
            peer_classification("weixin_synthetic", None).category,
            PeerCategory::Unknown
        );
    }

    #[test]
    fn builtins_precede_business_metadata_and_zero_is_not_an_absent_subtype() {
        let mut metadata = metadata();
        metadata.contact_service_type = Some(0);
        assert_eq!(
            peer_classification("weixin", Some(&metadata)).category,
            PeerCategory::System
        );
        let business = peer_classification("gh_synthetic", Some(&metadata));
        assert_eq!(business.category, PeerCategory::Business);
        assert_eq!(business.business_type, Some(0));
        metadata.local_type = Some(8);
        assert_eq!(
            peer_classification("gh_synthetic", Some(&metadata)).category,
            PeerCategory::Unknown
        );
        metadata.local_type = Some(1);
        metadata.verify_flag = None;
        assert_eq!(
            peer_classification("gh_synthetic", Some(&metadata)).category,
            PeerCategory::Unknown
        );
    }

    #[test]
    fn namespace_predicates_preserve_separate_routes() {
        for (id, category, namespace) in [
            ("room@chatroom", PeerCategory::Group, PeerNamespace::Wechat),
            (
                "room@im.chatroom",
                PeerCategory::Group,
                PeerNamespace::ImChatroom,
            ),
            ("room@qy_g", PeerCategory::Group, PeerNamespace::Qy),
            ("person@openim", PeerCategory::Openim, PeerNamespace::Openim),
            (
                "service@kefu.openim",
                PeerCategory::OpenimCustomerService,
                PeerNamespace::OpenimCustomerService,
            ),
            ("person@qy_u", PeerCategory::Unknown, PeerNamespace::Qy),
            ("peer@weclaw", PeerCategory::Unknown, PeerNamespace::Weclaw),
        ] {
            let classification = peer_classification(id, None);
            assert_eq!(
                (classification.category, classification.namespace),
                (category, namespace)
            );
        }
    }

    #[test]
    fn conflicting_canonical_business_types_are_reported_as_unknown_subtype() {
        let mut metadata = metadata();
        metadata.contact_service_type = Some(0);
        metadata.business = Some(wechat_profile::PeerBusinessMetadata {
            service_type: Some(1),
            accept_type: Some(0),
            child_type: Some(0),
        });
        let result = peer_classification("gh_synthetic", Some(&metadata));
        assert_eq!(result.category, PeerCategory::Business);
        assert_eq!(result.business_type, None);
    }

    #[test]
    fn wecom_details_add_custom_lines_and_channels_but_never_the_ticket() {
        let details = OpenImContactDetails {
            local_type: 5,
            sex: 1,
            channels_username: "finder-example".into(),
            antispam_ticket: "secret-ticket".into(),
            custom_lines: vec![
                OpenImCustomLine {
                    title: "Phone".into(),
                    text: "+1 555 0100".into(),
                    icon: "https://example.invalid/phone.png".into(),
                    action: Some(1),
                    tel: "+15550100".into(),
                    ..Default::default()
                },
                OpenImCustomLine {
                    title: "Title".into(),
                    text: "Engineer".into(),
                    image_urls: vec!["https://example.invalid/badge.png".into()],
                    ..Default::default()
                },
            ],
        };
        // A WeCom contact without saved company labels still gets its details.
        let mut classification = peer_classification("person@openim", None);
        add_openim_details(&mut classification, &details);
        let value = serde_json::to_value(&classification).unwrap();
        assert!(!value.to_string().contains("secret-ticket"));
        let openim = &value["openIm"];
        assert_eq!(openim["channelsUsername"], "finder-example");
        assert!(openim["appId"].is_null());
        assert_eq!(
            openim["customInfo"][0],
            json!({"title":"Phone","text":"+1 555 0100","iconUrl":"https://example.invalid/phone.png",
                "action":{"type":1,"url":null,"tel":"+15550100","mailTo":null,"name":null,"pagePath":null},
                "imageUrls":[]})
        );
        assert_eq!(
            openim["customInfo"][1],
            json!({"title":"Title","text":"Engineer","iconUrl":null,
                "imageUrls":["https://example.invalid/badge.png"]})
        );
        assert_eq!(
            ContactGender::from_code(details.sex),
            Some(ContactGender::Male)
        );
        assert_eq!(ContactGender::from_code(2), Some(ContactGender::Female));
        assert_eq!(ContactGender::from_code(0), None);
        assert_eq!(json!(ContactGender::Female), json!("female"));
    }

    #[test]
    fn openim_labels_preserve_language_and_account_type_without_inventing_a_company() {
        let mut metadata = metadata();
        metadata.openim = Some(wechat_profile::PeerOpenImMetadata {
            app_id: Some("application".into()),
            wording_id: Some("affiliation".into()),
            wordings: vec![
                wechat_profile::PeerOpenImWording {
                    language_id: 0,
                    wording: "Example".into(),
                },
                wechat_profile::PeerOpenImWording {
                    language_id: 1,
                    wording: "示例".into(),
                },
            ],
            applications: vec![wechat_profile::PeerOpenImApplication {
                language_id: 0,
                account_type_id: Some("account-type".into()),
                account_type_cached: true,
            }],
        });
        let result = peer_classification("person@openim", Some(&metadata));
        assert_eq!(result.category, PeerCategory::Openim);
        let details = result.open_im.unwrap();
        assert_eq!(details.wordings.len(), 2);
        assert_eq!(
            details.applications[0].account_type_id.as_deref(),
            Some("account-type")
        );
        assert_eq!(details.wordings[1].text, "示例");
    }
}
