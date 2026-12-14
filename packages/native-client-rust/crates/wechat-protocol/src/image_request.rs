//! Image submission and optional photo group metadata.
use super::*;

/// One member of a merged photo display. Each photo is still a separate send.
#[derive(Clone, Copy, Debug)]
pub struct ImageGroup {
    id: uuid::Uuid,
    count: u8,
}

impl std::str::FromStr for ImageGroup {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self> {
        let (id, count) = value
            .split_once(':')
            .ok_or_else(|| anyhow::anyhow!("Expected UUID:COUNT"))?;
        let parsed = uuid::Uuid::parse_str(id)?;
        ensure!(
            parsed.get_version_num() == 4
                && parsed.get_variant() == uuid::Variant::RFC4122
                && parsed.hyphenated().to_string() == id,
            "Expected a lowercase UUID v4"
        );
        ensure!(
            matches!(count.as_bytes(), [b'3'..=b'9']),
            "Expected 3 to 9 photos"
        );
        Ok(Self {
            id: parsed,
            count: count.parse()?,
        })
    }
}

impl ImageGroup {
    fn field(self) -> Vec<u8> {
        let xml = format!("<extcommoninfo><groupinfo><type>1</type><id>{}</id><count>{}</count></groupinfo></extcommoninfo>", self.id, self.count);
        p::bytes(56, xml.as_bytes())
    }
}

/// Build a submission for the uploaded image copies, including an original when present.
pub fn image_send_request(
    state: &AccountState,
    destination: &str,
    client_id: &str,
    image: &UploadedImage,
) -> Result<Vec<u8>> {
    image_request(state, destination, client_id, image, None)
}

pub(crate) fn image_request(
    state: &AccountState,
    destination: &str,
    client_id: &str,
    image: &UploadedImage,
    group: Option<ImageGroup>,
) -> Result<Vec<u8>> {
    clean(destination, 512)?;
    clean(client_id, 4096)?;
    if let Some(original) = &image.original {
        descriptor(original, MediaQuality::Original)?;
        ensure!(
            original.descriptor.aes_key == image.standard.descriptor.aes_key,
            "Image main variants require one shared key"
        );
    }
    descriptor(&image.standard, MediaQuality::Standard)?;
    descriptor(&image.thumbnail, MediaQuality::Thumbnail)?;
    let main = image.original.as_ref().unwrap_or(&image.standard);
    let original_id = image
        .original
        .as_ref()
        .map(|v| v.descriptor.file_id.as_bytes())
        .unwrap_or(&[]);
    let original_bytes = image
        .original
        .as_ref()
        .map(|v| v.plaintext_bytes)
        .unwrap_or(0);
    let thumbnail = &image.thumbnail;
    let width = thumbnail
        .width
        .ok_or_else(|| anyhow::anyhow!("Missing thumbnail width"))?;
    let height = thumbnail
        .height
        .ok_or_else(|| anyhow::anyhow!("Missing thumbnail height"))?;
    ensure!(
        width > 0 && width <= 8192 && height > 0 && height <= 8192,
        "Invalid thumbnail dimensions"
    );
    let sk = |s: &[u8]| p::bytes(1, s);
    let mut fields = vec![
        p::bytes(1, &base_request(&state.device, state.uin, 0)?),
        p::bytes(2, &sk(client_id.as_bytes())),
        p::bytes(3, &sk(state.own_username.as_bytes())),
        p::bytes(4, &sk(destination.as_bytes())),
        p::uint(5, thumbnail.plaintext_bytes as u64),
        p::uint(6, 0),
        p::uint(7, thumbnail.plaintext_bytes as u64),
        p::bytes(8, &p::buffer(&[])),
        p::uint(9, 3),
        p::uint(11, u64::from(image.original.is_some())),
        p::int32(12, 2),
        p::int32(13, 0),
        p::bytes(15, original_id),
        p::bytes(16, image.standard.descriptor.file_id.as_bytes()),
        p::bytes(17, hex::encode(&main.descriptor.aes_key).as_bytes()),
        p::int32(18, 1),
        p::int32(19, original_bytes as i32),
        p::int32(20, image.standard.plaintext_bytes as i32),
        p::bytes(21, thumbnail.descriptor.file_id.as_bytes()),
        p::int32(22, thumbnail.plaintext_bytes as i32),
        p::int32(23, height as i32),
        p::int32(24, width as i32),
        p::bytes(25, hex::encode(&thumbnail.descriptor.aes_key).as_bytes()),
        p::bytes(27, hex32(&main.md5)?.as_bytes()),
        p::uint(28, 0),
        p::uint(30, 0),
        p::uint(36, 0),
        p::uint(41, 0),
    ];
    if let Some(group) = group {
        fields.push(group.field());
    }
    p::message(&fields)
}
