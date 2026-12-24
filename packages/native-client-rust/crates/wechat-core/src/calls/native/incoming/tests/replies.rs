//! Synthetic host replies for the actor fixtures, following the selected
//! schemas. Control fixtures keep AV unready.
use super::*;
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
pub(super) struct ReadyMedia {
    pub(super) endpoint: SocketAddr,
    pub(super) key: [u8; 32],
    pub(super) frames_per_packet: u8,
    pub(super) merge_mode: bool,
    pub(super) ack_preconnect: bool,
}

pub(super) fn host_reply(body: &[u8]) -> Vec<u8> {
    p::message(&[p::bytes(1, &[8, 0]), p::bytes(2, body)]).unwrap()
}
pub(super) fn auth_reply() -> Vec<u8> {
    let auth = p::message(&[p::bytes(9, b"synthetic-server"), p::uint(11, 1)]).unwrap();
    let unify = p::message(&[p::bytes(2, &auth), p::bytes(3, &p::uint(1, 17))]).unwrap();
    host_reply(&p::message(&[p::bytes(1, &[8, 0]), p::bytes(2, &unify)]).unwrap())
}
pub(super) fn member(name: &str, openid: &[u8], id: u16, status: u32) -> Vec<u8> {
    p::message(&[
        p::bytes(1, openid),
        p::uint(2, u64::from(id)),
        p::uint(3, u64::from(status)),
        p::bytes(7, name.as_bytes()),
    ])
    .unwrap()
}
pub(super) fn members(sequence: u32, own_member: u16, own_status: u32) -> Vec<u8> {
    p::message(&[
        p::uint(1, u64::from(sequence)),
        p::bytes(2, &member(OWN, b"self-open", own_member, own_status)),
        p::bytes(2, &member(PEER, b"peer-open", PEER_MEMBER, 1)),
    ])
    .unwrap()
}
pub(super) fn peer_left_reply(status: u32) -> Result<Vec<u8>> {
    let roster = p::message(&[
        p::uint(1, ROOM),
        p::uint(2, ROOM_KEY),
        p::uint(3, 3),
        p::bytes(4, &member(OWN, b"self-open", 3, 1)),
        p::bytes(4, &member(PEER, b"peer-open", PEER_MEMBER, status)),
    ])?;
    let item = |kind, bytes: &[u8]| p::message(&[p::uint(1, kind), p::bytes(2, bytes)]);
    let notify = p::message(&[
        p::uint(3, ROOM),
        p::uint(4, ROOM_KEY),
        p::bytes(5, &item(10, &roster)?),
    ])?;
    let update = item(10002, &notify)?;
    Ok(host_reply(&p::message(&[
        p::bytes(1, &item(1, &update)?),
        p::bytes(2, b"terminal"),
    ])?))
}

pub(super) fn ack_reply_with_media(
    own_member: u16,
    own_status: u32,
    preconnect_media: Option<ReadyMedia>,
) -> Vec<u8> {
    let strategy = if let Some(media) = preconnect_media {
        let address = p::message(&[
            p::bytes(1, media.endpoint.ip().to_string().as_bytes()),
            p::uint(2, u64::from(media.endpoint.port())),
        ])
        .unwrap();
        let mut strategy_fields = vec![
            p::uint(14, 0),
            p::bytes(
                15,
                &p::message(&[p::uint(1, 1), p::bytes(4, &address)]).unwrap(),
            ),
        ];
        if media.merge_mode {
            strategy_fields.push(p::uint(16, 1));
        }
        p::message(&strategy_fields).unwrap()
    } else {
        p::uint(14, 0)
    };
    // AckRsp6 is MemList(seq1/member2), unlike LiveSync's item10 payload.
    host_reply(&p::bytes(
        1,
        &p::message(&[
            p::uint(1, ROOM),
            p::uint(2, ROOM_KEY),
            p::uint(3, u64::from(own_member)),
            p::uint(4, 99),
            p::bytes(5, b"ack-cursor"),
            p::bytes(
                6,
                &if own_status == 3 {
                    p::message(&[p::uint(1, 0), p::bytes(3, b"")]).unwrap()
                } else {
                    members(1, own_member, own_status)
                },
            ),
            p::bytes(7, &strategy),
        ])
        .unwrap(),
    ))
}
pub(super) fn wrapped_reply(command: u32, body: &[u8]) -> Vec<u8> {
    let frame = TaskFrame {
        command,
        integers: BTreeMap::from([
            (4, 0),
            (7, 0),
            (8, 0),
            (21, 0),
            (22, 17),
            (23, 0),
            (25, 0),
            (26, 0),
        ]),
        strings: BTreeMap::new(),
        payload: p::message(&[p::bytes(1, &[8, 0]), p::uint(2, 17), p::bytes(3, body)]).unwrap(),
    }
    .encode()
    .unwrap();
    host_reply(&p::message(&[p::uint(1, 0), p::bytes(2, &frame)]).unwrap())
}
pub(super) fn join_reply_with_media(
    own_member: u16,
    media: Option<ReadyMedia>,
    video_mode: bool,
    unsupported_media: bool,
    av_override: Option<&[u8]>,
) -> Vec<u8> {
    let format = (u64::from(media.map_or(2, |media| media.frames_per_packet)) << 8) | 6;
    let engine = p::message(&[
        p::uint(5, if unsupported_media { 99 } else { 17 }),
        p::uint(6, format),
        p::uint(7, 0x800000),
    ])
    .unwrap();
    let channel = p::message(&[p::uint(1, 2), p::uint(2, 3)]).unwrap();
    let capabilities = p::message(&[
        p::uint(1, 1),
        p::bytes(
            2,
            &p::message(&[p::bytes(1, &engine), p::bytes(2, &channel)]).unwrap(),
        ),
    ])
    .unwrap();
    let endpoint = media.map_or_else(
        || SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 6000)),
        |media| media.endpoint,
    );
    let address = p::message(&[
        p::bytes(1, endpoint.ip().to_string().as_bytes()),
        p::uint(2, u64::from(endpoint.port())),
    ])
    .unwrap();
    let mut strategy_fields = vec![
        p::bytes(10, &media.map_or([7; 32], |media| media.key)),
        p::bytes(13, &capabilities),
        p::uint(14, 0),
        p::bytes(
            15,
            &p::message(&[p::uint(1, 1), p::bytes(4, &address)]).unwrap(),
        ),
    ];
    if media.is_some_and(|m| m.merge_mode) {
        strategy_fields.push(p::uint(16, 1));
    }
    let strategy = p::message(&strategy_fields).unwrap();
    // Only the dedicated localhost fixture supplies a ready media endpoint,
    // except UnsupportedJoinMedia which sets av_status=1 so Join reaches
    // profile_for_mode and fails with UnsupportedCallMedia before media starts,
    // and video fixtures which exercise post-start camera SwitchAV with av_status=0.
    // Signaling-only voice fixtures without a UDP peer use unsupported av_status=4
    // so media_ready() stays false without attempting UDP check-in on port 6000.
    let av_status = if media.is_some() || unsupported_media {
        1
    } else if video_mode {
        0
    } else {
        4
    };
    let default_av = p::message(&[
        p::uint(3, 1),
        p::bytes(
            4,
            &p::message(&[p::uint(1, u64::from(own_member)), p::uint(2, av_status)]).unwrap(),
        ),
        p::bytes(
            4,
            &p::message(&[p::uint(1, u64::from(PEER_MEMBER)), p::uint(2, av_status)]).unwrap(),
        ),
    ])
    .unwrap();
    let av = av_override.unwrap_or(&default_av);
    wrapped_reply(
        3361,
        &p::message(&[
            p::uint(1, ROOM),
            p::uint(2, ROOM_KEY),
            p::uint(3, u64::from(own_member)),
            p::bytes(4, &strategy),
            p::uint(8, if video_mode { 1 } else { 2 }),
            p::bytes(9, av),
            p::uint(11, 99),
            p::bytes(12, b"join-cursor"),
            p::bytes(13, &members(2, own_member, 1)),
        ])
        .unwrap(),
    )
}
