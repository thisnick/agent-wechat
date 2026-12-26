//! What can be forwarded to a WeChat ClawBot chat: one by one, whatever goes
//! out as text, an image, a video or a file its send service takes.
use super::*;
use crate::runtime::clawbot_send::{ensure_supported, file_fits};
use wechat_protocol::byp_sync::is_clawbot_chat;

/// Refuse a planned forward the ClawBot chat would not take whole, before any
/// of it is sent.
pub(super) fn ensure_forward_supported(
    destination: &str,
    steps: &[ForwardStepPlan],
    messages: &[(String, wechat_profile::Message)],
) -> Result<()> {
    if !is_clawbot_chat(destination) {
        return Ok(());
    }
    let size = |id: &str| {
        let (_, message) = messages.iter().find(|(source, _)| source == id)?;
        let content = message.content.text.as_deref()?;
        file_bytes(message.peer.as_deref(), message.sender.as_deref(), content)
    };
    let supported = steps.iter().all(|step| match &step.payload {
        ForwardStepPayload::Text { .. } => true,
        ForwardStepPayload::Media {
            kind: MediaKind::File,
            source_message_id,
            ..
        } => size(source_message_id).is_some_and(file_fits),
        ForwardStepPayload::Media { .. } => true,
        ForwardStepPayload::ContactCard { .. }
        | ForwardStepPayload::Location { .. }
        | ForwardStepPayload::AppMsg { .. }
        | ForwardStepPayload::Sticker { .. } => false,
    });
    ensure_supported(destination, supported)
}

/// The size a file message gives for its file.
fn file_bytes(peer: Option<&str>, sender: Option<&str>, content: &str) -> Option<u64> {
    let xml = strip_group_sender_prefix(peer, sender, content).trim();
    let doc = parse_xml_bounded(xml, MAX_FORWARD_APP_MSG_XML_BYTES)?;
    let app = xml_child(doc.root_element(), "appmsg")?;
    xml_field(xml_child(app, "appattach")?, "totallen")?
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_message_gives_its_size_in_a_group_too() {
        let file = |attach: &str| {
            format!("<msg><appmsg><type>6</type><appattach>{attach}</appattach></appmsg></msg>")
        };
        let sized = file("<totallen>42</totallen>");
        assert_eq!(file_bytes(Some("friend"), None, &sized), Some(42));
        let in_group = format!("mei:\n{sized}");
        let group = file_bytes(Some("room@chatroom"), Some("mei"), &in_group);
        assert_eq!(group, Some(42));
        // Without a size, whether the file fits is not known.
        assert_eq!(file_bytes(Some("friend"), None, &file("")), None);
    }
}
