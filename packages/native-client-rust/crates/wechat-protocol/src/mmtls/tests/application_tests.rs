use super::*;

fn fixture() -> (AsyncSession, Arc<std::sync::Mutex<Vec<u8>>>) {
    let written = Arc::new(std::sync::Mutex::new(Vec::new()));
    let stream = ScriptedStream {
        steps: Default::default(),
        written: written.clone(),
        closed: Default::default(),
    };
    let clock = Arc::new(ScriptedClock(std::sync::atomic::AtomicU64::new(0)));
    (
        async_session_for_test(Box::new(stream), clock, vec![1; 16], vec![2; 12]),
        written,
    )
}

#[tokio::test]
async fn sticker_records_keep_one_header_and_the_next_command_in_sync() {
    for (size, lengths) in [
        (8192, vec![8208]),
        (65503, vec![65519]),
        (65504, vec![65519, 1]),
        (131072, vec![65519, 65519, 50]),
    ] {
        let (mut session, written) = fixture();
        let payload: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
        session.send_sticker_records(68, 9, &payload).await.unwrap();
        session.send_application(6, 10, &[]).await.unwrap();
        let bytes = written.lock().unwrap();
        let mut cursor = Cursor::new(&bytes);
        let mut decoder = LonglinkDecoder::default();
        for (index, len) in lengths.iter().copied().chain([16]).enumerate() {
            let header: [u8; 5] = cursor.take(5).unwrap().try_into().unwrap();
            assert_eq!(header[0], 0x17);
            assert_eq!(
                usize::from(u16::from_be_bytes([header[3], header[4]])),
                len + 16
            );
            let record = Record {
                header,
                body: cursor.take(len + 16).unwrap().to_vec(),
            };
            let sequence = 3 + index as u64;
            let plain = open(&record, &[1; 16], &[2; 12], sequence).unwrap();
            assert!(open(&record, &[1; 16], &[2; 12], sequence + 1).is_err());
            decoder.feed(&plain).unwrap();
            let packet = decoder.next_packet().unwrap();
            if index + 1 < lengths.len() {
                assert!(packet.is_none());
            } else if index < lengths.len() {
                let packet = packet.unwrap();
                assert_eq!((packet.command, packet.sequence), (68, 9));
                assert_eq!(packet.payload, payload);
            } else {
                let packet = packet.unwrap();
                assert_eq!((packet.command, packet.sequence), (6, 10));
                assert!(packet.payload.is_empty());
            }
        }
        cursor.end().unwrap();
        assert_eq!(session.core.outgoing, 4 + lengths.len() as u64);
    }
}

#[tokio::test]
async fn oversized_or_exhausted_send_writes_nothing() {
    let (mut session, written) = fixture();
    assert!(session
        .send_application(68, 9, &vec![1; 65504])
        .await
        .is_err());
    assert!(session
        .send_sticker_records(68, 9, &vec![1; 144 * 1024 + 1])
        .await
        .is_err());
    assert_eq!(session.core.outgoing, 3);
    session.core.outgoing = u64::MAX - 1;
    assert!(session
        .send_sticker_records(68, 9, &vec![1; 65504])
        .await
        .is_err());
    assert_eq!(session.core.outgoing, u64::MAX - 1);
    assert!(written.lock().unwrap().is_empty());
}

#[tokio::test]
async fn native_sticker_rpc_writes_one_large_request_before_waiting_for_reply() {
    use crate::{
        protobuf as p,
        sticker_send::{StickerChunkSize, StickerSendChunk},
        AccountState,
    };
    let (session, written) = fixture();
    let clock = session.clock.clone();
    let mut connection = crate::push::AsyncConnection::from_session_for_test(session, clock);
    let mut state = AccountState {
        schema: 1,
        device: crate::DeviceProfile {
            device_id: [b"A".as_slice(), &[1; 15]].concat(),
            device_type: "UnifiedPCLinux x86_64".into(),
            client_version: -227271398,
        },
        uin: 42,
        own_username: "synthetic_push".into(),
        cookie: vec![],
        session_key: vec![0x33; 16],
        request_key: vec![0x44; 24],
        response_key: vec![0x55; 24],
        auto_auth_key: vec![],
        key_info: vec![],
        database_password: vec![],
        auth_snapshot: Default::default(),
        long_host: "long.weixin.qq.com".into(),
        short_host: "short.weixin.qq.com".into(),
    };

    // Repeated bytes would deflate into a single record before business encryption.
    let source: Vec<u8> = (0..4200u32)
        .flat_map(|i| crate::crypto::sha256_array(&i.to_be_bytes()))
        .collect();
    let chunk = StickerSendChunk {
        id: "900150983cd24fb0d6963f7d28e17f72",
        recipient: "peer",
        client_id: "intent-1",
        source: &source,
        offset: 0,
        probe: false,
    };
    // The stream records writes and returns EOF instead of a server acknowledgement.
    assert!(connection
        .sticker_chunk_guarded(&mut state, &chunk, StickerChunkSize::LongLink, None, || Ok(
            ()
        ))
        .await
        .is_err());
    let bytes = written.lock().unwrap();
    let mut cursor = Cursor::new(&bytes);
    let mut decoder = LonglinkDecoder::default();
    for counter in 3..6 {
        let header: [u8; 5] = cursor.take(5).unwrap().try_into().unwrap();
        let len = u16::from_be_bytes([header[3], header[4]]) as usize;
        let record = Record {
            header,
            body: cursor.take(len).unwrap().to_vec(),
        };
        decoder
            .feed(&open(&record, &[1; 16], &[2; 12], counter).unwrap())
            .unwrap();
    }
    cursor.end().unwrap();
    let packet = decoder.next_packet().unwrap().unwrap();
    assert_eq!(packet.command, 68);
    let env = crate::business::split(&packet.payload).unwrap();
    assert_eq!(env.cgi, 175);
    let plain = crate::crypto::envelope_open(&env.payload, &state.request_key, b"").unwrap();
    let fields = p::decode(&plain).unwrap();
    let item = p::decode(p::data(&fields, 3).unwrap()).unwrap();
    let buf = p::decode(p::data(&item, 4).unwrap()).unwrap();
    assert_eq!(p::data(&buf, 2).unwrap(), &source[..131072]);
}
