//! Typed causes of the `Live96` failures that callers handle differently.

/// Why a `Live96` call failed, for the causes that callers handle differently.
///
/// `Live96` methods still return `anyhow::Result`; find the cause with
/// `error.downcast_ref::<LiveMediaError>()`. Other failures, such as a packet
/// too short to carry a Live header, remain plain messages. Each variant
/// displays the same message that `Live96` reported before this type existed.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveMediaError {
    /// The channel was already closed, or the caller's `MediaEpoch` differs
    /// from the one the channel was created with. The channel is now closed.
    GenerationClosed,
    /// A receiver that does not tolerate nonce reuse authenticated a packet
    /// whose nonce it had already accepted with different ciphertext. The
    /// channel is now closed.
    NonceConflict,
    /// A nonce was used by both directions, received after this channel sealed
    /// with it or sealed after the peer used it, and the transmit scope does
    /// not allow that overlap for the packet kind. The channel is now closed.
    CrossDirectionNonceReuse,
    /// The packet's authentication tag did not verify with this channel's key.
    AuthenticationFailed,
    /// The clear header names a different room or sender member than this
    /// channel's.
    RoomOrMemberMismatch,
    /// The decrypted sender member is not this channel's peer, or the decrypted
    /// body is shorter than 3 or longer than 1484 bytes.
    ProtectedMemberMismatch,
    /// The packet kind and extension byte are not a combination `Live96` opens.
    UnsupportedFamilyOrExtension,
}

impl LiveMediaError {
    /// True when the channel closed itself before returning this error, so
    /// every later open or seal on it fails with
    /// [`LiveMediaError::GenerationClosed`] once its input passes the checks
    /// made before the generation check.
    pub const fn closes_channel(self) -> bool {
        matches!(
            self,
            Self::GenerationClosed | Self::NonceConflict | Self::CrossDirectionNonceReuse
        )
    }
}

impl std::fmt::Display for LiveMediaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::GenerationClosed => "Media generation changed or closed",
            Self::NonceConflict => "Authenticated media nonce conflict",
            Self::CrossDirectionNonceReuse => "Known media cross-direction nonce reuse",
            Self::AuthenticationFailed => "Call media authentication failed",
            Self::RoomOrMemberMismatch => "Media room/member mismatch",
            Self::ProtectedMemberMismatch => "Protected media member mismatch or extent",
            Self::UnsupportedFamilyOrExtension => "Unsupported Live96 packet family or extension",
        })
    }
}

impl std::error::Error for LiveMediaError {}

#[cfg(test)]
mod tests {
    use super::LiveMediaError::{self, *};
    use crate::calls::audio_packet::{
        ordinary95_pair, Live96, MediaContext, MediaEpoch, TransmitScope,
    };

    fn epoch() -> MediaEpoch {
        MediaEpoch {
            account_generation: 1,
            logout_epoch: 0,
            call_generation: 1,
            key_generation: 1,
        }
    }

    /// A channel in room 9 from `own` to `peer`. Every channel shares one key
    /// and nonce base, as both ends of a call do.
    fn channel(own: u16, peer: u16, scope: Option<TransmitScope>) -> Live96 {
        let context = MediaContext {
            room_id: 9,
            own_member: own,
            peer_member: peer,
            connection_id: 2,
        };
        let mut channel = Live96::new([7; 32], 11, context, epoch()).unwrap();
        if let Some(scope) = scope {
            channel.authorize_transmit(epoch(), scope).unwrap();
        }
        channel
    }

    fn verified() -> Option<TransmitScope> {
        Some(TransmitScope::VerifiedGeneration { key_generation: 1 })
    }

    /// The typed cause of a call that must fail.
    fn cause<T>(result: anyhow::Result<T>) -> LiveMediaError {
        *result
            .err()
            .expect("the call fails")
            .downcast_ref::<LiveMediaError>()
            .expect("the failure has a typed cause")
    }

    #[test]
    fn each_cause_keeps_its_message_and_says_whether_it_closed_the_channel() {
        // The messages Live96 used before the type existed. The closing causes
        // are the errors the direct media loop used to end on.
        for (variant, message, closes) in [
            (GenerationClosed, "Media generation changed or closed", true),
            (NonceConflict, "Authenticated media nonce conflict", true),
            (
                CrossDirectionNonceReuse,
                "Known media cross-direction nonce reuse",
                true,
            ),
            (
                AuthenticationFailed,
                "Call media authentication failed",
                false,
            ),
            (RoomOrMemberMismatch, "Media room/member mismatch", false),
            (
                ProtectedMemberMismatch,
                "Protected media member mismatch or extent",
                false,
            ),
            (
                UnsupportedFamilyOrExtension,
                "Unsupported Live96 packet family or extension",
                false,
            ),
        ] {
            let error = anyhow::Error::new(variant);
            assert_eq!(error.to_string(), message);
            assert_eq!(error.downcast_ref::<LiveMediaError>(), Some(&variant));
            assert_eq!(variant.closes_channel(), closes, "{message}");
        }
    }

    #[test]
    fn changed_epoch_or_closed_channel_is_generation_closed() {
        let packet = channel(1, 0, verified())
            .seal(epoch(), 0, 0x70, &[8, 1])
            .unwrap();
        let mut changed = channel(0, 1, None);
        let next = MediaEpoch {
            call_generation: 2,
            ..epoch()
        };
        assert_eq!(cause(changed.open(next, &packet)), GenerationClosed);
        // The channel closed, so the original epoch no longer opens either.
        assert_eq!(cause(changed.open(epoch(), &packet)), GenerationClosed);
        let mut closed = channel(0, 1, None);
        closed.close();
        assert_eq!(cause(closed.open(epoch(), &packet)), GenerationClosed);
    }

    #[test]
    fn strict_receive_conflicting_ciphertext_closes_with_nonce_conflict() {
        let first = channel(1, 0, verified())
            .seal(epoch(), 0, 0x70, &[8, 1])
            .unwrap();
        let different = channel(1, 0, verified())
            .seal(epoch(), 0, 0x70, &[8, 2])
            .unwrap();
        let mut receive = channel(0, 1, None);
        receive.open(epoch(), &first).unwrap();
        assert_eq!(cause(receive.open(epoch(), &different)), NonceConflict);
        assert_eq!(cause(receive.open(epoch(), &first)), GenerationClosed);
    }

    #[test]
    fn cross_direction_reuse_closes_whichever_side_comes_second() {
        // Received after sealing: a peer control packet at the sequence this
        // side already sent on.
        let legacy = TransmitScope::LegacyRelayAudio { key_generation: 1 };
        let mut local = channel(0, 1, Some(legacy));
        let mut remote = channel(1, 0, verified());
        local.seal(epoch(), 0, 0x70, &[8, 1, 18, 2, 8, 2]).unwrap();
        remote.next_control = u32::from(local.first_tx_control);
        let control = remote.seal(epoch(), 0, 0x70, &[8, 1, 18, 2, 8, 1]).unwrap();
        assert_eq!(
            cause(local.open(epoch(), &control)),
            CrossDirectionNonceReuse
        );
        assert_eq!(cause(local.open(epoch(), &control)), GenerationClosed);

        // Sealed after receiving: audio at the sequence the peer already used,
        // under a scope that allows no overlap.
        let raw = ordinary95_pair(0, 1, 320, &[1], &[2]).unwrap();
        let audio = channel(1, 0, verified())
            .seal_audio(epoch(), 0, &raw)
            .unwrap();
        let mut strict = channel(0, 1, None);
        strict.open(epoch(), &audio).unwrap();
        strict
            .authorize_transmit(epoch(), verified().unwrap())
            .unwrap();
        assert_eq!(
            cause(strict.seal_audio(epoch(), 0, &raw)),
            CrossDirectionNonceReuse
        );
        assert_eq!(cause(strict.seal_audio(epoch(), 1, &raw)), GenerationClosed);
    }

    #[test]
    fn refused_packets_leave_the_channel_open() {
        let valid = channel(1, 0, verified())
            .seal(epoch(), 0, 0x70, &[8, 1])
            .unwrap();
        let mut corrupt = valid.clone();
        *corrupt.last_mut().unwrap() ^= 1;
        let mut other_room = valid.clone();
        other_room[2] ^= 1;
        let mut other_kind = valid.clone();
        other_kind[14] = 0x71;
        // Member 2 shares the key and nonce, so only the protected member
        // shows that the clear header's member 1 is false.
        let mut forged = channel(2, 0, verified())
            .seal(epoch(), 0, 0x70, &[8, 2])
            .unwrap();
        forged[10..12].copy_from_slice(&1u16.to_le_bytes());
        let mut receive = channel(0, 1, None);
        for (packet, expected) in [
            (&corrupt, AuthenticationFailed),
            (&other_room, RoomOrMemberMismatch),
            (&forged, ProtectedMemberMismatch),
            (&other_kind, UnsupportedFamilyOrExtension),
        ] {
            assert_eq!(cause(receive.open(epoch(), packet)), expected);
        }
        assert!(receive.open(epoch(), &valid).unwrap().is_some());
    }
}
