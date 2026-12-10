//! Synthetic Group Notes (`49/53`) and a Channels contact card (`49/50`) for scenes and
//! journeys. The XML follows the compact form official clients send: the note's whole text in
//! `<title>`, with its `solitaire_info` ranges in UTF-16 code units, and the Channels account in
//! `<findernamecard>`. The link cards are in `article_fixture.rs`. The values are made up.

use crate::article_fixture::Link;

/// An app message `receive_media` can deliver, by its `kind`.
#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Fixture {
    /// The first copy of a Group Note.
    GroupNote,
    /// The next copy of the same note, with a second entry.
    GroupNoteJoined,
    /// A Channels contact card.
    ChannelsCard,
    /// A link to an Official Account article that can be read.
    ArticleLink,
    /// A link to an article whose page no longer has a body.
    ArticleLinkRemoved,
    /// A link to an article WeChat refuses to open for the account.
    ArticleLinkRefused,
    /// A link to another site, which is never read as an article.
    WebLink,
}

impl Fixture {
    /// The message XML, as `sender` sends it.
    pub(super) fn xml(self, sender: &str) -> String {
        match self {
            Self::GroupNote => group_note_xml(sender, false),
            Self::GroupNoteJoined => group_note_xml(sender, true),
            Self::ChannelsCard => channels_card_xml(sender),
            Self::ArticleLink => Link::Article.xml(sender),
            Self::ArticleLinkRemoved => Link::Removed.xml(sender),
            Self::ArticleLinkRefused => Link::Refused.xml(sender),
            Self::WebLink => Link::OtherSite.xml(sender),
        }
    }
}

/// Note ID every fixture copy shares, so a join builds on the newest copy.
const NOTE_ID: &str = "1796400000000_4321";

/// One copy of the "Weekend lunch" note that `sender` started. `joined` is the next copy, with
/// a second entry by the same member: each entry posts the whole list again.
fn group_note_xml(sender: &str, joined: bool) -> String {
    // "Weekend lunch" 0..13, "name - dish" 14..25, "Daniel ramen" 30..42,
    // "Daniel dumplings" 46..62.
    let mut title = String::from("Weekend lunch\nname - dish\n\n1. Daniel ramen");
    let mut items = format!(
        "<i><u>{sender}</u><h>0</h><s>.</s><t>1796400000</t><r>30-12</r><c>Daniel ramen</c></i>"
    );
    if joined {
        title.push_str("\n2. Daniel dumplings");
        items.push_str(&format!(
            "<i><u>{sender}</u><h>0</h><s>.</s><t>1796400060</t><r>46-16</r><c>Daniel dumplings</c></i>"
        ));
    }
    let solitaire = format!(
        "<solitaire><tt>0-13</tt><ex>14-11</ex><tl>0-0</tl><s>.</s><au>{sender}</au><hrt>1</hrt><loss>{}</loss><sid>{NOTE_ID}</sid><content><s>{}</s>{items}</content></solitaire>",
        u8::from(!joined),
        1 + usize::from(joined),
    );
    format!(
        "<msg><appmsg appid=\"\" sdkver=\"0\"><title>{title}</title><des></des><type>53</type><url></url><appattach><totallen>0</totallen></appattach><extinfo><solitaire_info><![CDATA[{solitaire}]]></solitaire_info></extinfo></appmsg><fromusername>{sender}</fromusername></msg>"
    )
}

/// A Channels account card. The avatar URL names no real image, so clients show the fallback.
fn channels_card_xml(sender: &str) -> String {
    format!(
        "<msg><appmsg appid=\"\" sdkver=\"0\"><title></title><des></des><type>50</type><url></url><appattach><totallen>0</totallen></appattach><extinfo></extinfo><findernamecard><username>v2_simulator_studio@finder</username><avatar>https://wx.qlogo.cn/finderhead/ver_1/simulator/132</avatar><nickname>Studio Acoustic</nickname><auth_job>Music creator</auth_job><auth_icon>1</auth_icon></findernamecard></appmsg><fromusername>{sender}</fromusername></msg>"
    )
}
