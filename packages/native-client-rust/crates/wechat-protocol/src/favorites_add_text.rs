//! A piece of text added to Favorites on its own, not from a chat message, as
//! the official client's `favorites::create_notes` call adds one: a text
//! favorite (type 1) whose source is the account itself.
use super::{FavoriteSourceType, Writer, MAX_ID, MAX_XML, TEXT_TYPE};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

/// A text favorite that comes from no chat. The official client gives it
/// source type 6 and, as its source ID, the MD5 of the text, so adding the
/// same text again finds the favorite that already holds it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteTextItem {
    /// The text, written as given (`<desc>`).
    pub text: String,
    /// The account's own ID (`<fromusr>`).
    pub own_username: String,
    /// When the favorite was made, in Unix seconds (`<createtime>`).
    pub created_at: u32,
}

impl FavoriteTextItem {
    /// The favorite type (`MM_FAV_ITEM_TYPE`): text.
    pub fn item_type(&self) -> u32 {
        TEXT_TYPE
    }

    /// The source type: [`FavoriteSourceType::Note`].
    pub fn source_type(&self) -> FavoriteSourceType {
        FavoriteSourceType::Note
    }

    /// The source ID: the lowercase hex MD5 of the text's UTF-8 bytes.
    pub fn source_id(&self) -> String {
        hex::encode(crate::crypto::md5(self.text.as_bytes()))
    }

    /// The `<favitem>` XML the official client sends: control fields, the
    /// text, and a source naming only the account and the time.
    pub fn xml(&self) -> Result<String> {
        ensure!(!self.text.is_empty(), "Favorite text is empty");
        ensure!(
            !self.own_username.is_empty() && self.own_username.len() <= MAX_ID,
            "Favorite source user is empty or too long"
        );
        let mut xml = Writer::default();
        xml.open("favitem", &[("type", &TEXT_TYPE.to_string())])?;
        xml.leaf("ctrlflag", "0")?;
        xml.leaf("version", "0")?;
        xml.leaf("desc", &self.text)?;
        xml.open(
            "source",
            &[
                ("sourcetype", &self.source_type().code().to_string()),
                ("sourceid", &self.source_id()),
            ],
        )?;
        xml.leaf("fromusr", &self.own_username)?;
        if self.created_at != 0 {
            xml.leaf("createtime", &self.created_at.to_string())?;
        }
        xml.close("source");
        xml.close("favitem");
        ensure!(xml.0.len() <= MAX_XML, "Favorite XML exceeds limit");
        Ok(xml.0)
    }
}
