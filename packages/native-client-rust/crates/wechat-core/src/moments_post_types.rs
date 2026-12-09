//! The Moments payloads a post or a deletion takes and returns. The job a
//! post runs as is `wechat_store::MomentPostJob`.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// A post to publish to Moments.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(rename_all = "camelCase")]
pub struct MomentPostRequest {
    /// What the post holds.
    pub content: MomentContent,
    /// Who may see it; everyone when absent, as the official composer starts.
    #[ts(optional)]
    #[serde(default)]
    pub visibility: Option<MomentVisibility>,
    /// WeChat IDs of up to 10 people to mention. Not allowed with `only_me`.
    #[ts(optional, as = "Option<Vec<String>>")]
    #[serde(default)]
    pub mentions: Vec<String>,
}

/// What a post holds. More kinds may be added; a client must accept them in
/// replies it reads back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[ts(tag = "kind", rename_all = "snake_case")]
pub enum MomentContent {
    /// Text only.
    Text {
        /// The post text; not empty.
        text: String,
    },
    /// One to nine photos (JPEG, PNG or BMP) and optional text.
    Images {
        /// The post text; may be empty.
        #[ts(optional, as = "Option<String>")]
        #[serde(default)]
        text: String,
        /// IDs of the photos uploaded with `POST /uploads`, in post order.
        sources: Vec<String>,
    },
    /// One video of more than 1 and at most 30 seconds (MP4, MOV or 3GP) and
    /// optional text.
    Video {
        /// The post text; may be empty.
        #[ts(optional, as = "Option<String>")]
        #[serde(default)]
        text: String,
        /// ID of the video uploaded with `POST /uploads`.
        source: String,
    },
}

impl MomentContent {
    /// The post text.
    pub fn text(&self) -> &str {
        match self {
            Self::Text { text } | Self::Images { text, .. } | Self::Video { text, .. } => text,
        }
    }

    /// The uploads holding the post's photos or video, in post order.
    pub fn sources(&self) -> &[String] {
        match self {
            Self::Text { .. } => &[],
            Self::Images { sources, .. } => sources,
            Self::Video { source, .. } => std::slice::from_ref(source),
        }
    }
}

/// Who may see a post: the official composer's four choices.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[ts(tag = "kind", rename_all = "snake_case")]
pub enum MomentVisibility {
    /// Everyone who may see this account's Moments.
    Everyone,
    /// Only this account.
    OnlyMe,
    /// Only these people and the contacts with these labels.
    #[serde(rename_all = "camelCase")]
    VisibleTo {
        /// WeChat IDs.
        #[serde(default)]
        users: Vec<String>,
        /// Contact label IDs, from `GET /contact-labels`.
        #[serde(default)]
        label_ids: Vec<u32>,
    },
    /// Everyone but these people and the contacts with these labels.
    #[serde(rename_all = "camelCase")]
    HiddenFrom {
        /// WeChat IDs.
        #[serde(default)]
        users: Vec<String>,
        /// Contact label IDs, from `GET /contact-labels`.
        #[serde(default)]
        label_ids: Vec<u32>,
    },
}

/// The outcome of deleting this account's own post.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MomentDeletion {
    /// The deleted post's ID.
    pub id: String,
    /// Why the profile could not be updated after WeChat deleted the post;
    /// null when it was. The next album read updates it.
    pub profile_error: Option<String>,
}
