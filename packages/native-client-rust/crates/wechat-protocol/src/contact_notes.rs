//! An ordinary contact's private description and remark image, which only
//! this account sees.
//!
//! The description is an operation-log write of its own (CGI 681, command 54)
//! that names the contact and the whole new text, so it copies no other field.
//! The remark image is uploaded in pieces (CGI 575) and removed with CGI 576.
//! Both come back in the contact's record: the description in ModContact field
//! 59 and the image's address in field 60.
//!
//! The mobile upload request also has an image count and an image list (fields
//! 8 and 9). This build leaves them out; WeChat accepts one image without them.
use super::*;
use crate::protobuf as p;
use crate::transport::{CertificateNameMismatch, HttpMethod, HttpRequest, HttpTransport};
use anyhow::{bail, ensure, Result};
use std::time::Duration;

/// Longest contact description accepted for submission, in UTF-8 bytes. This
/// is this library's own limit; WeChat's is not known.
pub const MAX_CONTACT_DESCRIPTION_BYTES: usize = 4096;
/// Bytes of a remark image sent in one request: one MMTLS record with its
/// framing, as for the smaller avatar upload pieces.
pub const CONTACT_REMARK_IMAGE_PIECE_BYTES: usize = 60 * 1024;
/// Largest remark image accepted for upload or download.
pub const MAX_CONTACT_REMARK_IMAGE_BYTES: usize = 8 * 1024 * 1024;

/// The host WeChat names in a remark image's address. Its HTTPS certificate is
/// not valid for this name.
const REMARK_IMAGE_HOST: &str = "snsvideo.c2c.wechat.com";
/// The host that serves the same path over verified HTTPS.
const REMARK_IMAGE_HTTPS_HOST: &str = "snsvideo.hk.wechat.com";
const IMAGE_UNAVAILABLE: &str = "contact_remark_image_unavailable";

fn note_contact(username: &str) -> Result<()> {
    ordinary_identity(username)?;
    ensure!(!username.contains('@'), "ordinary_contact_required");
    Ok(())
}

/// Check a contact description: at most [`MAX_CONTACT_DESCRIPTION_BYTES`], no
/// outer whitespace, and no control characters except line breaks (`\n`) and tabs.
pub fn validate_contact_description(description: &str) -> Result<()> {
    ensure!(
        description.len() <= MAX_CONTACT_DESCRIPTION_BYTES
            && description.trim() == description
            && !description
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\t')),
        "invalid_contact_input"
    );
    Ok(())
}

/// Build the description write for an ordinary contact: operation-log command
/// 54 with the username and the whole new text. An empty text clears it.
pub fn contact_description_request(username: &str, description: &str) -> Result<ContactRpc> {
    note_contact(username)?;
    validate_contact_description(description)?;
    let payload = p::message(&[
        p::bytes(1, username.as_bytes()),
        p::bytes(2, description.as_bytes()),
    ])?;
    let item = p::message(&[p::uint(1, 54), p::bytes(2, &p::buffer(&payload))])?;
    Ok(ContactRpc {
        cgi: 681,
        path: "/cgi-bin/micromsg-bin/oplog".into(),
        body: p::bytes(1, &p::message(&[p::uint(1, 1), p::bytes(2, &item)])?),
    })
}

/// Build the upload request for the piece of `image` that starts at `offset`,
/// at most [`CONTACT_REMARK_IMAGE_PIECE_BYTES`] long. Every piece of one upload
/// carries the same `client_id`; send them in order, each after WeChat accepts
/// the one before.
pub fn contact_remark_image_piece_request(
    state: &AccountState,
    username: &str,
    client_id: &str,
    image: &[u8],
    offset: usize,
) -> Result<ContactRpc> {
    note_contact(username)?;
    bounded(client_id, 256, false)?;
    ensure!(
        image.len() <= MAX_CONTACT_REMARK_IMAGE_BYTES && offset < image.len(),
        "image_size_limit"
    );
    let end = image.len().min(offset + CONTACT_REMARK_IMAGE_PIECE_BYTES);
    let piece = &image[offset..end];
    Ok(ContactRpc {
        cgi: 575,
        path: "/cgi-bin/micromsg-bin/uploadcardimg".into(),
        body: p::message(&[
            p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
            p::bytes(2, client_id.as_bytes()),
            p::uint(3, image.len() as u64),
            p::uint(4, offset as u64),
            p::uint(5, piece.len() as u64),
            p::bytes(6, &p::buffer(piece)),
            p::bytes(7, username.as_bytes()),
        ])?,
    })
}

/// WeChat's answer to one accepted piece of a remark image.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ContactRemarkImagePieceReply {
    /// The position WeChat reports; 0 when it sends none.
    pub start_pos: u64,
    /// The saved image's address, sent once the upload is complete. Treat it
    /// as private: whoever has it can fetch the image.
    pub url: Option<String>,
}

/// Decode the reply to one [`contact_remark_image_piece_request`]. A refusal
/// is a [`ServiceRejected`].
pub fn decode_contact_remark_image_piece(reply: &[u8]) -> Result<ContactRemarkImagePieceReply> {
    let fields = p::decode(reply)?;
    ServiceRejected::check(Service::Contact, p::base_code(&fields)?)?;
    let start_pos = match p::optional(&fields, 2)? {
        Some(p::Value::Varint(value)) => *value,
        None => 0,
        _ => bail!("contact_remark_image_update_failed"),
    };
    let url = std::str::from_utf8(p::optional_data(&fields, 5)?.unwrap_or_default())
        .map_err(|_| anyhow::anyhow!("contact_remark_image_update_failed"))?;
    let url = (!url.is_empty()).then(|| url.to_owned());
    Ok(ContactRemarkImagePieceReply { start_pos, url })
}

/// Build the request that removes a contact's remark image.
pub fn delete_contact_remark_image_request(
    state: &AccountState,
    username: &str,
) -> Result<ContactRpc> {
    note_contact(username)?;
    Ok(ContactRpc {
        cgi: 576,
        path: "/cgi-bin/micromsg-bin/deletecardimg".into(),
        body: p::message(&[
            p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
            p::bytes(2, username.as_bytes()),
        ])?,
    })
}

/// Check the reply to a [`delete_contact_remark_image_request`]. A refusal is
/// a [`ServiceRejected`].
pub fn decode_contact_remark_image_delete(reply: &[u8]) -> Result<()> {
    ServiceRejected::check(Service::Contact, p::base_code(&p::decode(reply)?)?)
}

/// Download a contact's remark image from the address in its record, always
/// over HTTPS with a verified certificate, whatever scheme the address has.
///
/// The host WeChat names (`snsvideo.c2c.wechat.com`) presents a certificate
/// for other names. When that check fails, the same path is requested from
/// `snsvideo.hk.wechat.com`, whose certificate is valid. Nothing is sent to a
/// host that fails the check, and there is no plain HTTP fallback.
///
/// Every failure is `contact_remark_image_unavailable`; an address outside
/// WeChat's image hosts fails without a request. The caller's [`HttpTransport`]
/// must verify certificates, must not follow redirects and is responsible for
/// network boundaries.
pub async fn download_contact_remark_image_async(
    address: &str,
    http: &dyn HttpTransport,
) -> Result<Vec<u8>> {
    let mut url = crate::media::validate_sticker_url(address)
        .map_err(|error| error.context(IMAGE_UNAVAILABLE))?;
    // An `http` address may name port 80; the HTTPS request uses its default.
    ensure!(
        url.set_port(None).is_ok() && url.set_scheme("https").is_ok(),
        IMAGE_UNAVAILABLE
    );
    match fetch(url.clone(), http).await {
        Err(error)
            if url.host_str() == Some(REMARK_IMAGE_HOST)
                && error.downcast_ref::<CertificateNameMismatch>().is_some() =>
        {
            url.set_host(Some(REMARK_IMAGE_HTTPS_HOST))?;
            fetch(url, http).await
        }
        result => result,
    }
}

async fn fetch(url: url::Url, http: &dyn HttpTransport) -> Result<Vec<u8>> {
    let response = http
        .send(HttpRequest {
            method: HttpMethod::Get,
            url,
            headers: vec![("Accept-Encoding".into(), "identity".into())],
            body: Vec::new(),
            timeout: Duration::from_secs(30),
            max_response_bytes: MAX_CONTACT_REMARK_IMAGE_BYTES,
        })
        .await
        .map_err(|error| error.context(IMAGE_UNAVAILABLE))?;
    let length = response
        .content_length()
        .map_err(|_| anyhow::anyhow!(IMAGE_UNAVAILABLE))?;
    ensure!(
        response.status == 200
            && !response.body.is_empty()
            && response.body.len() <= MAX_CONTACT_REMARK_IMAGE_BYTES
            && length.is_none_or(|n| n == response.body.len() as u64)
            && response
                .header_values("content-encoding")
                .into_iter()
                .all(|v| v.trim().eq_ignore_ascii_case("identity")),
        IMAGE_UNAVAILABLE
    );
    let image = crate::media::inspect_image(&response.body)
        .map_err(|error| error.context(IMAGE_UNAVAILABLE))?;
    ensure!(
        ["image/jpeg", "image/png"].contains(&image.content_type.as_str()),
        IMAGE_UNAVAILABLE
    );
    Ok(response.body)
}

#[cfg(test)]
#[path = "contact_notes_tests.rs"]
mod tests;
