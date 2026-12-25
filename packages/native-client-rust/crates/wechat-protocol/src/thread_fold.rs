//! Folding an ordinary chat into "Minimized Groups" (Linux calls it
//! Minimize), as Linux 4.1.13.26's `CoModifyContactMsgBoxStatus` does:
//!
//! - A direct chat's fold is one full-contact write (oplog opcode 2) that
//!   sets bit `0x80` of the secondary flags (field 83) and clears the pin bit
//!   `0x800` of the primary flags (field 8). Unfolding clears `0x80` and
//!   primary bit `0x10000000`.
//! - A group's fold is oplog opcode 74 (`ModChatRoomMsgBox`, `{1: room, 2:
//!   1}`), and unfolding sends 0. Folding a pinned group follows it with a
//!   full-contact write that clears `0x800` and sets `0x10000000`.
//!
//! Each full-contact write sends field 7 as `0xffffffff` and field 82 as all
//! ones, as `OpModContact` does. WeCom (`@openim`) chats are folded with CGI
//! 806 instead ([`crate::openim::OpenImOplog::SetMsgFold`]).
use super::*;

/// Primary flag bit (field 8) of a pinned chat.
const PINNED: u32 = 0x800;
/// Primary flag bit of a folded group.
const GROUP_FOLDED: u32 = 0x1000_0000;
/// Secondary flag bit (field 83) of a folded direct chat.
const DIRECT_FOLDED: u32 = 0x80;

/// The flag words of a fresh exact lookup, checked as a full-contact write
/// needs them: a complete snapshot of an ordinary saved contact or a joined
/// group whose flags WeChat sent whole.
pub(super) struct FlagWords {
    pub(super) group: bool,
    /// Primary flags, field 8.
    pub(super) flag: u32,
    /// Secondary flags, field 83, when carried in the snapshot.
    pub(super) secondary: Option<u32>,
}

impl FlagWords {
    pub(super) fn read(record: &ContactRecord, require_secondary: bool) -> Result<Self> {
        ordinary_identity(&record.username)?;
        let group = record.username.ends_with("@chatroom");
        ensure!(
            group || !record.username.contains('@'),
            "ordinary_contact_required"
        );
        let fields = p::decode(&record.raw)?;
        ensure!(
            wire::decode_contact_record(&record.raw)?.username == record.username,
            "contact_identity_mismatch"
        );
        for number in 1..=14 {
            ensure!(
                p::optional(&fields, number)?.is_some(),
                "contact_snapshot_incomplete"
            );
        }
        let controlled = controlled_contact_fields(&record.raw)?;
        ensure!(
            p::scalar(&fields, 7)? == u64::from(u32::MAX) && !controlled.contains(&8),
            "contact_flags_unresolved"
        );
        let flag = u32::try_from(p::scalar(&fields, 8)?)?;
        ensure!(
            flag & if group { 2 } else { 1 } != 0,
            "ordinary_contact_required"
        );
        let has_secondary =
            p::optional(&fields, 82)?.is_some() || p::optional(&fields, 83)?.is_some();
        let secondary = if require_secondary || has_secondary {
            ensure!(!controlled.contains(&83), "contact_flags_unresolved");
            let secondary_mask = p::scalar(&fields, 82)?;
            ensure!(
                secondary_mask == u64::MAX || secondary_mask == u64::from(u32::MAX),
                "contact_flags_unresolved"
            );
            Some(u32::try_from(p::scalar(&fields, 83)?)?)
        } else {
            None
        };
        Ok(Self {
            group,
            flag,
            secondary,
        })
    }

    /// Whether the chat is folded: primary bit `0x10000000` for a group,
    /// secondary bit `0x80` for a direct chat.
    pub(super) fn folded(&self) -> bool {
        if self.group {
            self.flag & GROUP_FOLDED != 0
        } else {
            self.secondary.is_some_and(|s| s & DIRECT_FOLDED != 0)
        }
    }
}

/// The full-contact write (oplog opcode 2) of `record` with these flag
/// words: field 7 all ones in 32 bits, field 82 all ones in 64 when `secondary`
/// is present, and every other field copied byte for byte.
pub(super) fn full_contact_write(
    record: &ContactRecord,
    flag: u32,
    secondary: Option<u32>,
) -> Result<GroupRpc> {
    let payload = p::rewrite_fields(&record.raw, |number| match (number, secondary) {
        (7, _) => Some(p::uint(7, u64::from(u32::MAX))),
        (8, _) => Some(p::uint(8, flag.into())),
        (82, Some(_)) => Some(p::uint(82, u64::MAX)),
        (83, Some(value)) => Some(p::uint(83, value.into())),
        _ => None,
    })?;
    oplog(2, payload)
}

/// Oplog opcode 74 (`ModChatRoomMsgBox`): fold a group (1) or unfold it (0).
pub(super) fn chat_room_msg_box(room: &str, folded: bool) -> Result<GroupRpc> {
    oplog(
        74,
        p::message(&[p::bytes(1, &sk(room)), p::uint(2, u64::from(folded))])?,
    )
}

/// Build Linux's fold or unfold of an ordinary direct chat or a joined group
/// from `record`, WeChat's current copy of it from an exact lookup. The
/// requests are sent in order, each once.
///
/// A direct chat gets one full-contact write. A group gets opcode 74 and,
/// when folding a group whose record is pinned, a full-contact write that
/// unpins it. [`group_mutation_requests`] builds a group's opcode 74 alone,
/// without a record.
pub fn contact_folding_requests(record: &ContactRecord, folded: bool) -> Result<Vec<GroupRpc>> {
    let words = FlagWords::read(record, true)?;
    if words.group {
        let mut requests = vec![chat_room_msg_box(&record.username, folded)?];
        if folded && words.flag & PINNED != 0 {
            let flag = (words.flag | GROUP_FOLDED) & !PINNED;
            requests.push(full_contact_write(record, flag, words.secondary)?);
        }
        return Ok(requests);
    }
    let secondary = words
        .secondary
        .ok_or_else(|| anyhow::anyhow!("contact_flags_unresolved"))?;
    let (flag, next_secondary) = if folded {
        (words.flag & !PINNED, secondary | DIRECT_FOLDED)
    } else {
        (words.flag & !GROUP_FOLDED, secondary & !DIRECT_FOLDED)
    };
    Ok(vec![full_contact_write(
        record,
        flag,
        Some(next_secondary),
    )?])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up complete `ModContact` for "peer", written out by hand rather
    /// than with our encoder: fields 1-4 empty strings except the username,
    /// 5 = 0, 6 = an empty buffer, 7 = 0xffffffff, 8 = `flag`, 9 = 0, 10-12
    /// empty strings, 13 = 0, 14 = 0, 82 = 0xffffffff and 83 = `secondary`.
    fn direct(flag: &str, secondary: &str) -> ContactRecord {
        masked(flag, "ffffffff0f", secondary)
    }

    /// The same record with field 82 = `mask`.
    fn masked(flag: &str, mask: &str, secondary: &str) -> ContactRecord {
        let raw = hex::decode(format!(
            "0a060a047065657212020a001a020a0022020a00280032040800120038ffffffff0f40{flag}\
             480052020a005a020a0062020a00680070009005{mask}9805{secondary}"
        ))
        .unwrap();
        wire::decode_contact_record(&raw).unwrap()
    }

    /// The whole oplog request for that record with field 8 = `flag`, field
    /// 82 = 2^64 - 1 and field 83 = `secondary`, also by hand: `{1: {1: 1,
    /// 2: {1: 2, 2: {1: 70, 2: record}}}}`.
    fn direct_write(flag: &str, secondary: &str) -> Vec<u8> {
        hex::decode(format!(
            "0a520801124e0802124a084612460a060a047065657212020a001a020a0022020a00\
             280032040800120038ffffffff0f40{flag}480052020a005a020a0062020a0068007000\
             9005ffffffffffffffffff019805{secondary}"
        ))
        .unwrap()
    }

    #[test]
    fn a_direct_fold_sets_secondary_0x80_and_unpins_in_one_write() {
        // Pinned (0x801) with secondary 0x400: fold sends 0x001 and 0x480.
        let fold = contact_folding_requests(&direct("8110", "8008"), true).unwrap();
        assert_eq!(fold.len(), 1);
        assert_eq!(
            (fold[0].cgi, fold[0].opcode, fold[0].path.as_str()),
            (681, Some(2), "/cgi-bin/micromsg-bin/oplog")
        );
        assert_eq!(fold[0].body, direct_write("01", "8009"));
        // Unfolding clears secondary 0x80 and primary 0x10000000.
        let unfold = contact_folding_requests(&direct("8180808001", "8009"), false).unwrap();
        assert_eq!(unfold.len(), 1);
        assert_eq!(unfold[0].body, direct_write("01", "8008"));
    }

    #[test]
    fn unmuting_a_folded_direct_chat_also_unfolds_it() {
        // Muted (0x201) and folded (secondary 0x480): unmuting sends 0x001
        // and 0x400, with field 82 all ones.
        let unmute = contact_notification_request(&direct("8104", "8009"), false).unwrap();
        assert_eq!(unmute.body, direct_write("01", "8008"));
        // Muting, unmuting an unfolded chat, or unmuting a folded one whose
        // field 82 mask (0xffff) doesn't cover the whole word leaves fields
        // 82 and 83 as they are; the mute bit still changes.
        let cases = [
            (direct("01", "8009"), true, u64::from(u32::MAX)),
            (direct("8104", "8008"), false, u64::from(u32::MAX)),
            (masked("8104", "ffff03", "8009"), false, 0xffff),
        ];
        for (record, muted, mask) in cases {
            let request = contact_notification_request(&record, muted).unwrap();
            let outer = p::decode(&request.body).unwrap();
            let list = p::decode(p::data(&outer, 1).unwrap()).unwrap();
            let item = p::decode(p::data(&list, 2).unwrap()).unwrap();
            let sent = p::decode(&p::unbuffer(p::data(&item, 2).unwrap()).unwrap()).unwrap();
            assert_eq!(p::scalar(&sent, 82).unwrap(), mask);
            assert_eq!(p::scalar(&sent, 8).unwrap() & 0x200, u64::from(muted) << 9);
            let fields = p::decode(&record.raw).unwrap();
            assert_eq!(
                p::scalar(&sent, 83).unwrap(),
                p::scalar(&fields, 83).unwrap()
            );
        }
    }

    fn group(flag: u32) -> ContactRecord {
        let mut fields = vec![
            p::bytes(1, &sk("r@chatroom")),
            p::uint(7, u32::MAX.into()),
            p::uint(8, flag.into()),
            p::uint(82, u64::MAX),
            p::uint(83, 0x400),
            p::bytes(123, b"untouched"),
        ];
        for n in [2, 3, 4, 10, 11, 12] {
            fields.push(p::bytes(n, &sk("")));
        }
        for n in [5, 9, 13, 14] {
            fields.push(p::uint(n, 0));
        }
        fields.push(p::bytes(6, &p::buffer(b"")));
        wire::decode_contact_record(&p::message(&fields).unwrap()).unwrap()
    }

    /// Opcode 74 for "r@chatroom", by hand: `{1: {1: 1, 2: {1: 74, 2: {1:
    /// 16, 2: {1: {1: "r@chatroom"}, 2: folded}}}}}`.
    fn msg_box(folded: &str) -> Vec<u8> {
        hex::decode(format!(
            "0a1c08011218084a1214081012100a0c0a0a724063686174726f6f6d10{folded}"
        ))
        .unwrap()
    }

    #[test]
    fn a_group_fold_is_opcode_74_and_a_pinned_one_also_unpins() {
        let fold = contact_folding_requests(&group(0x2), true).unwrap();
        assert_eq!(fold.len(), 1);
        assert_eq!((fold[0].cgi, fold[0].opcode), (681, Some(74)));
        assert_eq!(fold[0].body, msg_box("01"));
        let unfold = contact_folding_requests(&group(0x1000_0802), false).unwrap();
        assert_eq!(unfold.len(), 1);
        assert_eq!(unfold[0].body, msg_box("00"));
        // The record-free builder makes the same request.
        let state_free = chat_room_msg_box("r@chatroom", true).unwrap();
        assert_eq!(state_free.body, msg_box("01"));

        let pinned = contact_folding_requests(&group(0x802), true).unwrap();
        assert_eq!(pinned.len(), 2);
        assert_eq!(pinned[0].body, msg_box("01"));
        assert_eq!(pinned[1].opcode, Some(2));
        let outer = p::decode(&pinned[1].body).unwrap();
        let list = p::decode(p::data(&outer, 1).unwrap()).unwrap();
        let item = p::decode(p::data(&list, 2).unwrap()).unwrap();
        let sent = p::decode(&p::unbuffer(p::data(&item, 2).unwrap()).unwrap()).unwrap();
        assert_eq!(p::scalar(&sent, 7).unwrap(), u64::from(u32::MAX));
        assert_eq!(p::scalar(&sent, 8).unwrap(), 0x1000_0002);
        assert_eq!(p::scalar(&sent, 82).unwrap(), u64::MAX);
        assert_eq!(p::scalar(&sent, 83).unwrap(), 0x400);
        assert_eq!(p::data(&sent, 123).unwrap(), b"untouched");
    }

    #[test]
    fn only_saved_ordinary_chats_and_joined_groups_are_folded() {
        // Not a saved contact, and a group this account left.
        assert!(contact_folding_requests(&direct("00", "00"), true).is_err());
        assert!(contact_folding_requests(&group(0), true).is_err());
        for username in ["a@openim", "g@im.chatroom"] {
            let mut other = direct("01", "00");
            other.username = username.into();
            assert!(contact_folding_requests(&other, true).is_err());
        }
        let folded = |flag, secondary| FlagWords {
            group: false,
            flag,
            secondary: Some(secondary),
        };
        assert!(folded(0, 0x80).folded() && !folded(0x1000_0000, 0).folded());

        // Pinning still succeeds on a direct/Official Account ModContact that omits fields 82/83.
        let no_secondary_raw = hex::decode(
            "0a090a0767685f64656d6f12020a001a020a0022020a00280032040800120038ffffffff0f4003\
             480052020a005a020a0062020a0068007000",
        )
        .unwrap();
        let oa = wire::decode_contact_record(&no_secondary_raw).unwrap();
        let pin = contact_pinning_requests(&oa, true).unwrap();
        assert_eq!(pin.len(), 1);
        assert_eq!((pin[0].cgi, pin[0].opcode), (681, Some(2)));
    }
}
