//! Shared Calls Protocol v3 JSON contracts and binary `WXCM` v3 media framing.
//!
//! Kept free of database, OpenSSL, and wire-protocol dependencies so both the
//! daemon (`wechat-core`) and client applications (`wx`, desktop Tauri) share
//! one contract definition.

pub mod call_types;
pub mod pcm_envelope;
pub mod video_sps;

/// Sender budget shared by the native camera encoder and daemon at 15 fps.
pub fn video_send_kbps(width: u16, height: u16) -> u32 {
    let pixels = u32::from(width.min(1920)) * u32::from(height.min(1080));
    (pixels * 500 / (640 * 480)).max(500)
}
