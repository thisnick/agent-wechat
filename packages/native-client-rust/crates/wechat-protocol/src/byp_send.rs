//! `bypsend` (CGI 3862), the send service of WeChat ClawBot (`@weclaw`)
//! chats. Images, videos, files and voice notes are uploaded to the CDN first,
//! as for an ordinary chat; the message then carries the file ID and key.
use crate::byp_sync::CLAWBOT_SELECTOR;
use crate::media::{MediaQuality, UploadedImage, UploadedMedia, UploadedVideo};
use crate::media_send::{file_xml, MediaSendResult, SendStatus};
use crate::{protobuf as p, wire, AccountState};
use anyhow::{ensure, Context, Result};

/// The command number of `bypsend`.
pub const CGI: u16 = 3862;
/// The short-link path of `bypsend`.
pub const PATH: &str = "/cgi-bin/micromsg-bin/bypsend";
/// SILK, the only voice format this build encodes.
const VOICE_FORMAT_SILK: u64 = 4;

/// The message type of a status, such as a chat having been read.
const STATUS_MESSAGE: u64 = 51;

/// What to send to a ClawBot chat.
#[derive(Clone)]
pub enum ClawBotMessage {
    /// Plain text, which must not be empty.
    Text(String),
    /// An image whose copies share one upload.
    Image(Box<UploadedImage>),
    /// A video with its thumbnail.
    Video {
        /// The uploaded video and thumbnail.
        upload: Box<UploadedVideo>,
        /// Its length in whole seconds, at least 1.
        play_seconds: u32,
    },
    /// An ordinary file, up to the size that needs no upload reservation.
    File(Box<UploadedMedia>),
    /// A SILK voice note uploaded as [`MediaQuality::Voice`].
    Voice {
        /// The uploaded recording.
        upload: Box<UploadedMedia>,
        /// Its length in milliseconds, at least 1.
        duration_ms: u32,
    },
}

/// The request that sends one message to `destination`.
pub fn request(
    state: &AccountState,
    destination: &str,
    client_id: &str,
    message: &ClawBotMessage,
) -> Result<Vec<u8>> {
    pack(state, destination, client_id, body(state, message)?)
}

/// The request that tells the account's other devices a chat was read.
pub(crate) fn read_request(
    state: &AccountState,
    read: &crate::SessionReadNotification,
) -> Result<Vec<u8>> {
    let status = p::bytes(108, &crate::client::status_notify::read_status(read)?);
    let body = (STATUS_MESSAGE, None, status);
    pack(state, &read.peer_username, &read.client_message_id, body)
}

/// The request that tells the account's other devices a chat was marked unread,
/// or that its mark was taken away.
pub(crate) fn mark_request(
    state: &AccountState,
    mark: &crate::SessionMarkNotification,
) -> Result<Vec<u8>> {
    let status = crate::client::status_notify::mark_status(mark.mark)?;
    let body = (STATUS_MESSAGE, None, p::bytes(108, &status));
    pack(state, &mark.peer_username, &mark.client_message_id, body)
}

/// A message type, an app message's subtype, and the type's own field.
type Body = (u64, Option<u64>, Vec<u8>);

fn pack(
    state: &AccountState,
    destination: &str,
    client_id: &str,
    (kind, subtype, body): Body,
) -> Result<Vec<u8>> {
    ensure!(
        crate::byp_sync::is_clawbot_chat(destination) && !client_id.is_empty(),
        "Invalid ClawBot send"
    );
    let mut pack = vec![
        p::uint(1, kind),
        p::bytes(2, state.own_username.as_bytes()),
        p::bytes(3, destination.as_bytes()),
        p::bytes(4, client_id.as_bytes()),
        // The chat, which is the other side of a one-to-one chat.
        p::bytes(7, destination.as_bytes()),
    ];
    pack.extend(subtype.map(|subtype| p::uint(8, subtype)));
    pack.push(body);
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::uint(2, u64::from(CLAWBOT_SELECTOR)),
        p::bytes(3, &p::message(&pack)?),
    ])
}

fn body(state: &AccountState, message: &ClawBotMessage) -> Result<Body> {
    Ok(match message {
        ClawBotMessage::Text(text) => {
            ensure!(!text.is_empty(), "Empty ClawBot message");
            (1, None, p::bytes(101, &p::bytes(1, text.as_bytes())))
        }
        ClawBotMessage::Image(image) => (3, None, p::bytes(102, &image_body(image)?)),
        ClawBotMessage::Video {
            upload,
            play_seconds,
        } => (43, None, p::bytes(103, &video_body(upload, *play_seconds)?)),
        ClawBotMessage::File(upload) => {
            // `file_xml` has two top-level elements, which `sendappmsg` takes
            // as they are. Here they need one root, or ClawBot gets the XML
            // as text instead of the file.
            let xml = format!("<msg>{}</msg>", file_xml(&state.own_username, upload)?);
            (49, Some(6), p::bytes(104, &p::bytes(1, xml.as_bytes())))
        }
        ClawBotMessage::Voice {
            upload,
            duration_ms,
        } => (34, None, p::bytes(109, &voice_body(upload, *duration_ms)?)),
    })
}

/// Every copy of an uploaded image shares one file ID and key, so the message
/// names them once and gives the size of each copy.
fn image_body(image: &UploadedImage) -> Result<Vec<u8>> {
    let (standard, thumbnail) = (&image.standard, &image.thumbnail);
    ensure!(
        [Some(thumbnail), image.original.as_ref()]
            .into_iter()
            .flatten()
            .all(|copy| {
                copy.descriptor.file_id == standard.descriptor.file_id
                    && copy.descriptor.aes_key == standard.descriptor.aes_key
            }),
        "Image copies require one shared upload"
    );
    let main = image.original.as_ref().unwrap_or(standard);
    let original_bytes = image.original.as_ref().map_or(0, |v| v.plaintext_bytes);
    let (width, height) = dimensions(thumbnail)?;
    p::message(&[
        p::bytes(1, key(standard).as_bytes()),
        p::uint(2, 1),
        p::bytes(3, standard.descriptor.file_id.as_bytes()),
        p::uint(4, original_bytes.into()),
        p::uint(5, standard.plaintext_bytes.into()),
        p::uint(6, thumbnail.plaintext_bytes.into()),
        p::uint(7, height.into()),
        p::uint(8, width.into()),
        p::bytes(9, main.md5.as_bytes()),
        p::uint(15, 0),
    ])
}

fn video_body(video: &UploadedVideo, play_seconds: u32) -> Result<Vec<u8>> {
    ensure!(play_seconds > 0, "Invalid video play duration");
    let (main, thumbnail) = (&video.video, &video.thumbnail);
    let (width, height) = dimensions(thumbnail)?;
    p::message(&[
        p::bytes(1, key(main).as_bytes()),
        p::bytes(2, main.descriptor.file_id.as_bytes()),
        p::uint(3, 0),
        p::uint(4, main.plaintext_bytes.into()),
        p::uint(5, play_seconds.into()),
        p::bytes(6, key(thumbnail).as_bytes()),
        p::bytes(7, thumbnail.descriptor.file_id.as_bytes()),
        p::uint(8, thumbnail.plaintext_bytes.into()),
        p::uint(9, width.into()),
        p::uint(10, height.into()),
        p::bytes(11, main.md5.as_bytes()),
        p::bytes(12, &[]),
        p::bytes(13, main.md5.as_bytes()),
    ])
}

fn voice_body(upload: &UploadedMedia, duration_ms: u32) -> Result<Vec<u8>> {
    ensure!(
        duration_ms > 0 && upload.descriptor.quality == MediaQuality::Voice,
        "Invalid ClawBot voice note"
    );
    p::message(&[
        p::uint(1, VOICE_FORMAT_SILK),
        p::uint(2, duration_ms.into()),
        p::uint(3, upload.plaintext_bytes.into()),
        p::bytes(5, key(upload).as_bytes()),
        p::bytes(6, upload.descriptor.file_id.as_bytes()),
        p::bytes(7, &[]),
    ])
}

fn key(upload: &UploadedMedia) -> String {
    hex::encode(&upload.descriptor.aes_key)
}

fn dimensions(thumbnail: &UploadedMedia) -> Result<(u32, u32)> {
    thumbnail
        .width
        .zip(thumbnail.height)
        .filter(|(width, height)| (1..=8192).contains(width) && (1..=8192).contains(height))
        .context("Invalid thumbnail dimensions")
}

/// Read a reply: a result code and the server's ID for the message. It repeats
/// neither the chat nor the client ID, so the exchange itself ties it to its
/// request.
pub fn response(raw: &[u8]) -> Result<MediaSendResult> {
    let fields = p::decode(raw)?;
    let code = p::base_code(&fields)?;
    if code != 0 {
        return Ok(MediaSendResult {
            status: SendStatus::Rejected,
            service_code: code,
            server_message_id: None,
            client_id_matches: None,
        });
    }
    let id = p::scalar(&fields, 2)?;
    ensure!(id != 0, "Accepted ClawBot send has no server ID");
    Ok(MediaSendResult {
        status: SendStatus::ServerAccepted,
        service_code: 0,
        server_message_id: Some(id.to_string()),
        client_id_matches: Some(true),
    })
}

impl From<MediaSendResult> for crate::TextSendResult {
    fn from(sent: MediaSendResult) -> Self {
        let accepted = sent.status == SendStatus::ServerAccepted;
        Self {
            accepted,
            outer_code: sent.service_code,
            item_code: None,
            server_message_id: sent.server_message_id,
            returned_destination_matches: accepted,
            returned_client_id_matches: accepted,
        }
    }
}

#[cfg(test)]
#[path = "byp_send_tests.rs"]
pub(crate) mod tests;
