//! Local voice advertisements are distinct from returned selected capabilities.
//! A fresh offer advertises only the supported Opus17 bit. The server's selected
//! codec number, packet format and channel flags require separate admission.

use crate::{crypto, protobuf as p};
use anyhow::{ensure, Result};
use zeroize::Zeroizing;

/// Vcodec1 decode size tier for 640-wide pictures (engine capability field 12, `u32SwVcodec1Dec`).
pub const VCODEC1_DECODE_TIER_640: u32 = 8;

/// Rewrite engine capability field 12 (`u32SwVcodec1Dec`) to `tier` while preserving every
/// other field and its order. Appends field 12 if it was omitted.
pub fn engine_capability_with_vcodec1_decode_tier(
    engine_capability: &[u8],
    tier: u32,
) -> Result<Vec<u8>> {
    ensure!(!engine_capability.is_empty(), "Missing engine capability");
    let parsed = p::decode(engine_capability)?;
    let existing = p::optional(&parsed, 12)?;
    ensure!(
        matches!(existing, None | Some(p::Value::Varint(_))),
        "Invalid Vcodec1 decode tier wire type in engine capability"
    );
    let encoded_tier = p::uint(12, u64::from(tier));
    let out = if existing.is_some() {
        p::rewrite_fields(engine_capability, |number| {
            (number == 12).then(|| encoded_tier.clone())
        })?
    } else {
        let mut appended = Vec::with_capacity(engine_capability.len() + encoded_tier.len());
        appended.extend_from_slice(engine_capability);
        appended.extend_from_slice(&encoded_tier);
        appended
    };
    ensure!(out.len() <= crate::MAX_MESSAGE_BYTES, "Message too large");
    Ok(out)
}

/// Advertised standard video codec capabilities for an engine capability offer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoOfferOptions {
    /// Advertise standard H.265/HEVC (`Vcodec2` `0x10` and `HW265` `0x04`; HD offers also include
    /// `MixVcodec2` `0x40` and HD capability fields 13–14, 17–18, 21–22, and 42).
    pub hevc: bool,
    /// Advertise standard H.264/AVC (`SwH264 | HW264`, bits `0x09`).
    pub h264: bool,
    /// Display aspect ratio hint encoded in engine capability field 4 (for example `178` for 16:9 direct or `100` for conference).
    pub video_flags: u32,
}

impl Default for VideoOfferOptions {
    fn default() -> Self {
        Self {
            hevc: true,
            h264: true,
            video_flags: 178,
        }
    }
}

/// Owned request metadata for one call generation. It intentionally has no
/// `Clone` or `Debug`: create a fresh identity for each new call. The embedding
/// owner must supply new random bytes and keep this value until that call ends.
pub struct VoiceOffer {
    sdk: Vec<u8>,
    engine: Vec<u8>,
    channel_internal: Zeroizing<[u8; 12]>,
    channel_advertised: [u8; 12],
}
impl VoiceOffer {
    /// `owner_version` is this embedding client's version, not a captured peer's
    /// version. Signed int32 representation is preserved in engine field27.
    /// MD5 reproduces the channel identity transform; it is not authentication.
    pub fn from_owned_random(owner_version: i32, random32: [u8; 32]) -> Result<Self> {
        Self::build(owner_version, random32, None, false)
    }

    /// Build a fresh offer advertising Opus audio together with the selected standard video
    /// codecs (H.265/HEVC and/or H.264/AVC) at SD/conference tiers, keeping the 640-wide
    /// Vcodec1 decode tier (field 12 = 8) for conference and Vcodec1-fallback peers.
    pub fn from_owned_random_video(
        owner_version: i32,
        random32: [u8; 32],
        video: VideoOfferOptions,
    ) -> Result<Self> {
        Self::build(owner_version, random32, Some(video), false)
    }

    /// Build a fresh direct-call offer advertising Opus audio together with the selected
    /// standard video codecs (H.265/HEVC and/or H.264/AVC) at HD tiers. Proprietary Vcodec1
    /// bits and tiers remain unset.
    pub fn from_owned_random_video_hd(
        owner_version: i32,
        random32: [u8; 32],
        video: VideoOfferOptions,
    ) -> Result<Self> {
        Self::build(owner_version, random32, Some(video), true)
    }

    fn build(
        owner_version: i32,
        random32: [u8; 32],
        video: Option<VideoOfferOptions>,
        hd: bool,
    ) -> Result<Self> {
        let random32 = Zeroizing::new(random32);
        let digest = Zeroizing::new(crypto::md5(random32.as_ref()));
        let mut internal = Zeroizing::new([0; 12]);
        internal.copy_from_slice(&digest[..12]);
        let mut advertised = *internal;
        advertised[..4].reverse();
        advertised[4..8].reverse();
        advertised[8..10].reverse();
        advertised[10..12].reverse();
        let mut engine = Vec::new();
        for field in (1..=27).chain(36..=40) {
            if field == 27 {
                engine.extend(p::int32(field, owner_version));
            } else {
                let value = match (field, video, hd) {
                    (1, _, _) => 0x457,
                    (2, Some(v), is_hd) => {
                        let mut mask = 0u64;
                        if v.hevc {
                            // 0x10 = Vcodec2 (SW HEVC), 0x04 = HW265 (HW HEVC);
                            // HD direct offers also include 0x40 = MixVcodec2.
                            // Official ExchangeCabInfo drops Vcodec2 unless HW265 is also present.
                            mask |= if is_hd { 0x54 } else { 0x14 };
                        }
                        if v.h264 {
                            mask |= 0x09;
                        }
                        if mask != 0 {
                            // Standard video feature bits (NewP2S=0x80, CLF=0x100, CABAC=0x200,
                            // HPP=0x400, LDENOISE=0x800, RDENOISE=0x1000, IREQUEST=0x2000).
                            // Proprietary Vcodec1 (0x02) and MixVcodec1 (0x20) remain unset.
                            mask |= 0x3f80;
                        }
                        mask
                    }
                    (3, Some(_), true) => 0x7f,
                    (3, Some(_), false) => 0x3f,
                    (4, Some(v), _) => u64::from(v.video_flags),
                    (5, _, _) => 0x40000,
                    (6, _, _) => 0x100,
                    // Field 7 (`u32AExtcap`, audio extended capabilities) stays 0, as on voice
                    // offers. Advertising only bit 17 on video offers stopped Android peers from
                    // sending or playing call audio while video still flowed.
                    (8, Some(_), _) => 4,
                    (9, Some(_), true) => 120,
                    (9, Some(_), false) => 30,
                    (10, Some(_), true) => 0xe3,
                    (10, Some(_), false) => 0x41,
                    // On SD/conference offers, keep Vcodec1 decode tier (field 12 = 8, 640 wide)
                    // so phones switched to Vcodec1 do not drop to 320 wide. On HD direct offers,
                    // leave field 12 at 0 so the server prefers standard H.264/H.265; incoming
                    // direct Join can override field 12 per caller via
                    // `engine_capability_with_vcodec1_decode_tier`.
                    (12, Some(_), false) => u64::from(VCODEC1_DECODE_TIER_640),
                    (13, Some(v), true) if v.hevc => 8,
                    (13, Some(v), false) if v.hevc => 6,
                    (14, Some(v), true) if v.hevc => 10,
                    (14, Some(v), false) if v.hevc => 8,
                    // V2Mix tiers matching official HD direct video offers.
                    (17, Some(v), true) if v.hevc => 238,
                    (18, Some(v), true) if v.hevc => 238,
                    // Keep SW H.264 tiers non-zero whenever H.264 is offered: zeroing them clears
                    // the server's negotiated HW H.264 decode nibble on mobile peers.
                    (19, Some(v), true) if v.h264 => 8,
                    (19, Some(v), false) if v.h264 => 6,
                    (20, Some(v), true) if v.h264 => 10,
                    (20, Some(v), false) if v.h264 => 8,
                    (21, Some(v), true) if v.hevc => 12,
                    (21, Some(v), false) if v.hevc => 6,
                    (22, Some(v), true) if v.hevc => 12,
                    (22, Some(v), false) if v.hevc => 8,
                    (23, Some(v), true) if v.h264 => 12,
                    (23, Some(v), false) if v.h264 => 6,
                    (24, Some(v), true) if v.h264 => 12,
                    (24, Some(v), false) if v.h264 => 8,
                    (25, _, _) => 5,
                    (26, _, _) => 2,
                    (40, Some(_), _) => 7,
                    _ => 0,
                };
                engine.extend(p::uint(field, value));
            }
        }
        if hd && video.is_some_and(|v| v.hevc) {
            engine.extend(p::uint(42, 70));
        }
        let sdk = p::message(&[
            p::uint(1, 0x050000cb),
            p::bytes(2, format!("0x{:x}", owner_version as u32).as_bytes()),
        ])?;
        Ok(Self {
            sdk,
            engine,
            channel_internal: internal,
            channel_advertised: advertised,
        })
    }
    pub fn sdk_info(&self) -> &[u8] {
        &self.sdk
    }
    pub fn engine_advertisement(&self) -> &[u8] {
        &self.engine
    }
    pub fn advertised_channel_identity(&self) -> &[u8; 12] {
        &self.channel_advertised
    }
    pub fn internal_channel_identity(&self) -> &[u8; 12] {
        &self.channel_internal
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn request_advertises_a_mask_and_fresh_channel_identity_not_selected_buffers() {
        let seed = std::array::from_fn(|i| i as u8);
        let offer = VoiceOffer::from_owned_random(0x01020300, seed).unwrap();
        let fields = p::decode(offer.engine_advertisement()).unwrap();
        assert_eq!(p::scalar(&fields, 1).unwrap(), 0x457);
        assert_eq!(p::scalar(&fields, 5).unwrap(), 0x40000);
        assert_ne!(p::scalar(&fields, 5).unwrap(), 17);
        assert_eq!(p::scalar(&fields, 6).unwrap(), 0x100);
        assert_eq!(p::scalar(&fields, 7).unwrap(), 0);
        assert_eq!(p::scalar(&fields, 25).unwrap(), 5);
        assert_eq!(p::scalar(&fields, 26).unwrap(), 2);
        assert_eq!(p::scalar(&fields, 27).unwrap(), 0x01020300);
        assert_eq!(fields.len(), 32);
        assert_eq!(
            hex::encode(offer.internal_channel_identity()),
            "b4ffcb23737cec315a4a4d1a"
        );
        assert_eq!(
            hex::encode(offer.advertised_channel_identity()),
            "23cbffb431ec7c734a5a1a4d"
        );
        assert_ne!(
            offer.advertised_channel_identity().as_slice(),
            p::message(&[p::uint(1, 2), p::uint(2, 3)]).unwrap()
        );
        let next = VoiceOffer::from_owned_random(0x01020300, [7; 32]).unwrap();
        assert_ne!(
            next.advertised_channel_identity(),
            offer.advertised_channel_identity()
        );
        let signed = VoiceOffer::from_owned_random(i32::MIN, [1; 32]).unwrap();
        assert_eq!(
            p::scalar(&p::decode(signed.engine_advertisement()).unwrap(), 27).unwrap() as i64,
            i64::from(i32::MIN)
        );
        assert_eq!(
            p::data(&p::decode(signed.sdk_info()).unwrap(), 2).unwrap(),
            b"0x80000000"
        );
    }

    #[test]
    fn sd_video_offer_preserves_conference_vcodec1_decode_tier() {
        let offer = VoiceOffer::from_owned_random_video(
            0x01020300,
            [9; 32],
            VideoOfferOptions {
                video_flags: 100,
                ..VideoOfferOptions::default()
            },
        )
        .unwrap();
        let fields = p::decode(offer.engine_advertisement()).unwrap();
        assert_eq!(p::scalar(&fields, 2).unwrap(), 0x3f9d);
        assert_eq!(p::scalar(&fields, 3).unwrap(), 0x3f);
        assert_eq!(p::scalar(&fields, 4).unwrap(), 100);
        assert_eq!(p::scalar(&fields, 9).unwrap(), 30);
        assert_eq!(p::scalar(&fields, 10).unwrap(), 0x41);
        assert_eq!(p::scalar(&fields, 11).unwrap(), 0);
        assert_eq!(p::scalar(&fields, 12).unwrap(), 8);
        assert_eq!(p::scalar(&fields, 17).unwrap(), 0);
        assert_eq!(p::scalar(&fields, 21).unwrap(), 6);
        assert_eq!(p::scalar(&fields, 22).unwrap(), 8);
        assert_eq!(p::scalar(&fields, 40).unwrap(), 7);
        assert!(p::scalar(&fields, 42).is_err());
    }

    #[test]
    fn hd_video_offer_advertises_standard_hd_codecs_without_vcodec1() {
        let offer = VoiceOffer::from_owned_random_video_hd(
            0x01020300,
            [9; 32],
            VideoOfferOptions::default(),
        )
        .unwrap();
        let fields = p::decode(offer.engine_advertisement()).unwrap();
        assert_eq!(p::scalar(&fields, 2).unwrap(), 0x3fdd);
        assert_eq!(p::scalar(&fields, 3).unwrap(), 0x7f);
        assert_eq!(p::scalar(&fields, 4).unwrap(), 178);
        assert_eq!(p::scalar(&fields, 5).unwrap(), 0x40000);
        // u32AExtcap stays 0 on video offers, matching voice offers.
        assert_eq!(p::scalar(&fields, 7).unwrap(), 0);
        assert_eq!(p::scalar(&fields, 9).unwrap(), 120);
        assert_eq!(p::scalar(&fields, 10).unwrap(), 0xe3);
        assert_eq!(p::scalar(&fields, 11).unwrap(), 0);
        assert_eq!(p::scalar(&fields, 12).unwrap(), 0);
        assert_eq!(p::scalar(&fields, 13).unwrap(), 8);
        assert_eq!(p::scalar(&fields, 14).unwrap(), 10);
        assert_eq!(p::scalar(&fields, 17).unwrap(), 238);
        assert_eq!(p::scalar(&fields, 18).unwrap(), 238);
        assert_eq!(p::scalar(&fields, 19).unwrap(), 8);
        assert_eq!(p::scalar(&fields, 20).unwrap(), 10);
        assert_eq!(p::scalar(&fields, 21).unwrap(), 12);
        assert_eq!(p::scalar(&fields, 22).unwrap(), 12);
        assert_eq!(p::scalar(&fields, 23).unwrap(), 12);
        assert_eq!(p::scalar(&fields, 24).unwrap(), 12);
        assert_eq!(p::scalar(&fields, 40).unwrap(), 7);
        assert_eq!(p::scalar(&fields, 42).unwrap(), 70);
    }

    #[test]
    fn engine_capability_with_vcodec1_decode_tier_rewrites_only_field_12() {
        // Hand-encoded OpenSDKAVCapInfo subset (not produced by VoiceOffer):
        // field 1 = 0x457 (08 d7 08), field 12 = 0 (60 00), field 25 = 5 (c8 01 05).
        const RAW_ENGINE_CAP: &[u8] = &[0x08, 0xd7, 0x08, 0x60, 0x00, 0xc8, 0x01, 0x05];
        const EXPECTED_ENGINE_CAP: &[u8] = &[0x08, 0xd7, 0x08, 0x60, 0x08, 0xc8, 0x01, 0x05];
        assert_eq!(
            engine_capability_with_vcodec1_decode_tier(RAW_ENGINE_CAP, VCODEC1_DECODE_TIER_640)
                .unwrap(),
            EXPECTED_ENGINE_CAP
        );

        // Omitted field 12 is appended cleanly without disturbing existing fields.
        const RAW_WITHOUT_F12: &[u8] = &[0x08, 0xd7, 0x08, 0xc8, 0x01, 0x05];
        const EXPECTED_APPENDED: &[u8] = &[0x08, 0xd7, 0x08, 0xc8, 0x01, 0x05, 0x60, 0x08];
        assert_eq!(
            engine_capability_with_vcodec1_decode_tier(RAW_WITHOUT_F12, VCODEC1_DECODE_TIER_640)
                .unwrap(),
            EXPECTED_APPENDED
        );

        // Rewriting an HD direct offer updates only field 12 and leaves all HD fields intact.
        let offer = VoiceOffer::from_owned_random_video_hd(
            0x01020300,
            [9; 32],
            VideoOfferOptions::default(),
        )
        .unwrap();
        let before = p::decode(offer.engine_advertisement()).unwrap();
        let updated_bytes = engine_capability_with_vcodec1_decode_tier(
            offer.engine_advertisement(),
            VCODEC1_DECODE_TIER_640,
        )
        .unwrap();
        let after = p::decode(&updated_bytes).unwrap();
        assert_eq!(before.len(), after.len());
        for (lhs, rhs) in before.iter().zip(&after) {
            assert_eq!(lhs.number, rhs.number);
            if lhs.number == 12 {
                assert!(lhs.value == p::Value::Varint(0));
                assert!(rhs.value == p::Value::Varint(8));
            } else {
                assert!(lhs.value == rhs.value);
            }
        }

        // Rewriting non-zero and multi-byte varint field 12 values preserves surrounding
        // bytes, fixed32, and fixed64 fields byte-for-byte.
        const RAW_MIXED: &[u8] = &[
            0x08, 0xd7, 0x08, // f1 varint 0x457
            0x1d, 0x01, 0x02, 0x03, 0x04, // f3 fixed32
            0x60, 0xac, 0x02, // f12 varint 300
            0xca, 0x02, 0x02, 0xde, 0xad, // f41 bytes [0xde, 0xad]
            0x29, 1, 2, 3, 4, 5, 6, 7, 8, // f5 fixed64
        ];
        const EXPECTED_MIXED_8: &[u8] = &[
            0x08, 0xd7, 0x08, // f1 varint 0x457
            0x1d, 0x01, 0x02, 0x03, 0x04, // f3 fixed32
            0x60, 0x08, // f12 varint 8
            0xca, 0x02, 0x02, 0xde, 0xad, // f41 bytes [0xde, 0xad]
            0x29, 1, 2, 3, 4, 5, 6, 7, 8, // f5 fixed64
        ];
        assert_eq!(
            engine_capability_with_vcodec1_decode_tier(RAW_MIXED, VCODEC1_DECODE_TIER_640).unwrap(),
            EXPECTED_MIXED_8
        );
        const EXPECTED_MIXED_0: &[u8] = &[
            0x08, 0xd7, 0x08, // f1 varint 0x457
            0x1d, 0x01, 0x02, 0x03, 0x04, // f3 fixed32
            0x60, 0x00, // f12 varint 0
            0xca, 0x02, 0x02, 0xde, 0xad, // f41 bytes [0xde, 0xad]
            0x29, 1, 2, 3, 4, 5, 6, 7, 8, // f5 fixed64
        ];
        assert_eq!(
            engine_capability_with_vcodec1_decode_tier(EXPECTED_MIXED_8, 0).unwrap(),
            EXPECTED_MIXED_0
        );

        // Empty input, duplicate field 12, or non-varint field 12 wire types fail closed.
        assert!(engine_capability_with_vcodec1_decode_tier(&[], 8).is_err());
        const DUP_F12: &[u8] = &[0x60, 0x00, 0x60, 0x08];
        assert!(engine_capability_with_vcodec1_decode_tier(DUP_F12, 8).is_err());
        const BAD_F12_BYTES: &[u8] = &[0x62, 0x01, 0x08];
        assert!(engine_capability_with_vcodec1_decode_tier(BAD_F12_BYTES, 8).is_err());
        const BAD_F12_FIXED32: &[u8] = &[0x65, 8, 0, 0, 0];
        assert!(engine_capability_with_vcodec1_decode_tier(BAD_F12_FIXED32, 8).is_err());
        const BAD_F12_FIXED64: &[u8] = &[0x61, 8, 0, 0, 0, 0, 0, 0, 0];
        assert!(engine_capability_with_vcodec1_decode_tier(BAD_F12_FIXED64, 8).is_err());
    }
}
