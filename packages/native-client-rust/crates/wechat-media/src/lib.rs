//! Bounded media inspection shared by native transport and official profiles.
//! Inspection retains source bytes, including application trailers. Explicit
//! sticker preparation returns a separately validated output and previews.
//! WXGF inspection reads the container (versions 0 to 5) the way the official
//! client does and checks the first frame's HEVC framing without an external
//! decoder; preview decoding produces that frame as a still only, without
//! animation or alpha, and the original stays WXGF.

pub mod channels;
mod image;
#[cfg(not(target_arch = "wasm32"))]
mod sticker_archive;
#[cfg(not(target_arch = "wasm32"))]
mod sticker_export;
#[cfg(not(target_arch = "wasm32"))]
mod sticker_video;
mod stickers;
mod video;
mod wxgf;
mod wxgf_container;

pub use image::ImageInspection;
#[cfg(not(target_arch = "wasm32"))]
pub use sticker_archive::*;
#[cfg(not(target_arch = "wasm32"))]
pub use sticker_export::*;
#[cfg(not(target_arch = "wasm32"))]
pub use sticker_video::{prepare_sticker, prepare_sticker_file};
pub use stickers::*;
pub use video::{inspect_video_container, inspect_video_reader};
#[cfg(not(target_arch = "wasm32"))]
pub use wxgf::wxgf_preview;
pub use wxgf_container::{wxgf_hevc_still, WxgfHevcStill};

pub const MAX_IMAGE_BYTES: usize = 16 * 1024 * 1024;
/// Native ordinary-file plaintext limit, shared by transport and local storage.
pub const MAX_FILE_BYTES: usize = 512 * 1024 * 1024;
/// Outgoing video source limit, shared by normal preparation and the unchanged
/// original upload. It matches the ordinary-file limit; the prepared normal
/// playback copy keeps its own smaller output limit.
pub const MAX_VIDEO_SOURCE_BYTES: usize = MAX_FILE_BYTES;

#[derive(Debug)]
pub struct DecodedImage {
    pub bytes: Vec<u8>,
    pub inspection: ImageInspection,
}

/// Inspect the retained source. For WXGF, reads the container and checks the first
/// frame's HEVC framing, and reports container dimensions without invoking an
/// external decoder; `frames` is 1 because only the first frame is previewed.
pub fn inspect_image(bytes: &[u8]) -> anyhow::Result<ImageInspection> {
    if bytes.starts_with(b"wxgf") {
        return wxgf::inspect_wxgf(bytes);
    }
    image::inspect_standard_image(bytes)
}
