//! What can be forwarded to a WeChat ClawBot chat: one by one, whatever goes
//! out as text, an image, a video or a file its send service takes.
use super::*;
use crate::runtime::clawbot_send::{ensure_supported, file_fits};

/// Refuse a planned forward the ClawBot chat would not take whole, before any
/// of it is sent.
pub(super) fn ensure_forward_supported(
    destination: &str,
    steps: &[ForwardStepPlan],
    messages: &[(String, wechat_profile::Message)],
) -> Result<()> {
    let size = |id: &str| {
        let (_, message) = messages.iter().find(|(source, _)| source == id)?;
        file_bytes(message)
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
fn file_bytes(message: &wechat_profile::Message) -> Option<u64> {
    let content = strip_group_sender_prefix(
        message.peer.as_deref(),
        message.sender.as_deref(),
        message.content.text.as_deref()?,
    );
    let doc = parse_xml_bounded(content.trim(), MAX_FORWARD_APP_MSG_XML_BYTES)?;
    let app = xml_child(doc.root_element(), "appmsg")?;
    xml_field(xml_child(app, "appattach")?, "totallen")?
        .parse()
        .ok()
}
