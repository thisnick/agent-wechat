#![allow(clippy::too_many_lines)]
use super::*;
use crate::transport::{SystemClock, TransportFuture};
use std::{
    collections::VecDeque,
    net::Ipv4Addr,
    sync::{Arc, Mutex},
};

fn test_rsa_key() -> SnsCdnRsaPublicKey {
    // Synthetic 1024-bit RSA modulus (generated with fixed odd MSB/LSB for test).
    // Generate an actual valid RSA key using crate::crypto when openssl/pure-rust is active.
    // Use deterministic valid RSA-1024 key via pure-rust or openssl test modulus.
    let pem = crypto::generate_rsa_1024_public_pem().unwrap();
    // Extract modulus from SPKI PEM by scanning DER integer >= 128 bytes.
    let pem_str = std::str::from_utf8(&pem).unwrap();
    let b64: String = pem_str
        .lines()
        .filter(|l| !l.starts_with("-----"))
        .collect();
    let der = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64).unwrap();
    // Find the 128-byte RSA modulus inside the DER BIT STRING -> SEQUENCE -> INTEGER.
    let mut modulus = None;
    for i in 0..der.len().saturating_sub(132) {
        if der[i] == 0x02 && der[i + 1] == 0x81 && der[i + 2] == 0x81 && der[i + 3] == 0x00 {
            modulus = Some(der[i + 4..i + 4 + 128].to_vec());
            break;
        }
        if der[i] == 0x02 && der[i + 1] == 0x81 && der[i + 2] == 0x80 && der[i + 3] != 0x00 {
            modulus = Some(der[i + 3..i + 3 + 128].to_vec());
            break;
        }
    }
    SnsCdnRsaPublicKey {
        version: "1".into(),
        modulus_be: modulus.expect("RSA-1024 modulus in SPKI DER"),
        exponent_be: vec![0x01, 0x00, 0x01],
    }
}

fn test_cdn_config() -> CdnConfig {
    CdnConfig {
        version: 2,
        uin: 123456,
        client_version: 0x18003400,
        client_os_type: "iOS 18.0".into(),
        auth_key: vec![0x42; 73],
        server_ips: vec![Ipv4Addr::new(8, 8, 8, 8)],
        front_id: 1007,
        location: Some(crate::media::CdnLocation {
            province: 11,
            city: 22,
            isp: 33,
        }),
    }
}

struct MockSnsStream {
    written: Arc<Mutex<Vec<Vec<u8>>>>,
    replies: Arc<Mutex<VecDeque<Vec<u8>>>>,
    current_reply: Vec<u8>,
    cursor: usize,
}

impl AsyncByteStream for MockSnsStream {
    fn read<'a>(
        &'a mut self,
        buf: &'a mut [u8],
        _timeout: Duration,
    ) -> TransportFuture<'a, Result<ReadOutcome>> {
        Box::pin(async move {
            if self.cursor >= self.current_reply.len() {
                let Some(next) = self.replies.lock().unwrap().pop_front() else {
                    return Ok(ReadOutcome::Eof);
                };
                self.current_reply = next;
                self.cursor = 0;
            }
            let avail = self.current_reply.len() - self.cursor;
            let n = avail.min(buf.len());
            buf[..n].copy_from_slice(&self.current_reply[self.cursor..self.cursor + n]);
            self.cursor += n;
            Ok(ReadOutcome::Bytes(n))
        })
    }

    fn write_all<'a>(
        &'a mut self,
        buf: &'a [u8],
        _timeout: Duration,
    ) -> TransportFuture<'a, Result<()>> {
        Box::pin(async move {
            self.written.lock().unwrap().push(buf.to_vec());
            Ok(())
        })
    }

    fn close<'a>(&'a mut self) -> TransportFuture<'a, Result<()>> {
        Box::pin(async move { Ok(()) })
    }
}

struct MockStreamTransport {
    written: Arc<Mutex<Vec<Vec<u8>>>>,
    replies: Arc<Mutex<VecDeque<Vec<u8>>>>,
}

impl StreamTransport for MockStreamTransport {
    fn connect<'a>(
        &'a self,
        _host: &'a str,
        port: u16,
        _timeout: Duration,
    ) -> TransportFuture<'a, Result<Box<dyn AsyncByteStream>>> {
        Box::pin(async move {
            ensure!(port == 443, "expected port 443");
            Ok(Box::new(MockSnsStream {
                written: self.written.clone(),
                replies: self.replies.clone(),
                current_reply: Vec::new(),
                cursor: 0,
            }) as Box<dyn AsyncByteStream>)
        })
    }
}

fn make_reply_frame(entries: &[SnsCdnKvEntry<'_>]) -> Vec<u8> {
    let body = encode_sns_kv(entries).unwrap();
    let hdr = SnsCdnHeader::new(1, 123456, body.len()).unwrap();
    hdr.encode_frame(&body).unwrap()
}

#[test]
fn header_kv_and_declared_total_follow_confirmed_layout() {
    let hdr = SnsCdnHeader::new(0x0102, 0x12345678, 12).unwrap();
    let raw = hdr.encode();
    assert_eq!(raw[0], 0xab);
    assert_eq!(&raw[1..5], &(37u32).to_be_bytes());
    assert_eq!(&raw[5..7], &[0x01, 0x02]);
    assert_eq!(&raw[7..11], &[0x78, 0x56, 0x34, 0x12]);
    assert_eq!(&raw[21..25], &(12u32).to_be_bytes());
    assert!(SnsCdnHeader::decode(&raw).unwrap() == hdr);

    assert_eq!(
        sns_declared_upload_bytes(357130, SnsCdnFileMode::Plaintext).unwrap(),
        357130
    );
    assert_eq!(
        sns_declared_upload_bytes(16, SnsCdnFileMode::Aes128Ecb).unwrap(),
        32
    );
    assert_eq!(
        sns_declared_upload_bytes(17, SnsCdnFileMode::Aes128Ecb).unwrap(),
        32
    );
    assert!(sns_declared_upload_bytes(0, SnsCdnFileMode::Plaintext).is_err());
}

#[tokio::test]
async fn plaintext_two_chunk_upload_verifies_rsa_framing_and_receipt() {
    let payload = vec![0x5a; SNS_CDN_CHUNK_BYTES + 100];
    let thumb = vec![0xff, 0xd8, 0xff, 0xd9];
    let total_s = payload.len().to_string();
    let first_recv = SNS_CDN_CHUNK_BYTES.to_string();
    let replies = VecDeque::from(vec![
        make_reply_frame(&[
            SnsCdnKvEntry {
                key: b"retcode",
                value: b"0",
            },
            SnsCdnKvEntry {
                key: b"recvlen",
                value: first_recv.as_bytes(),
            },
        ]),
        make_reply_frame(&[
            SnsCdnKvEntry {
                key: b"retcode",
                value: b"0",
            },
            SnsCdnKvEntry {
                key: b"recvlen",
                value: total_s.as_bytes(),
            },
            SnsCdnKvEntry {
                key: b"fileurl",
                value: b"https://mmsns.qpic.cn/mmsns/fixture/0",
            },
            SnsCdnKvEntry {
                key: b"thumburl",
                value: b"https://mmsns.qpic.cn/mmsns/fixture/150",
            },
        ]),
    ]);
    let transport = MockStreamTransport {
        written: Arc::new(Mutex::new(Vec::new())),
        replies: Arc::new(Mutex::new(replies)),
    };
    let req = SnsUploadRequest {
        task_id: "sns_img_001".into(),
        file_type: 20201,
        app_type: 116,
        header_selector: sns_upload_header_selector(116, 20201),
        file_mode: SnsCdnFileMode::Plaintext,
        rsa_key: test_rsa_key(),
        data: payload.clone(),
        thumb_data: Some(thumb.clone()),
        thumb_file_type: Some(20201),
        image_dimensions: Some((1080, 1440)),
        wx_msg_signature: None,
        timeout: Duration::from_secs(10),
    };
    let mut progress = Vec::new();
    let receipt = upload_sns_media_async(
        &test_cdn_config(),
        &req,
        &transport,
        &SystemClock::new(),
        |sent, total| {
            progress.push((sent, total));
            Ok(())
        },
    )
    .await
    .unwrap();

    assert_eq!(receipt.file_url, "https://mmsns.qpic.cn/mmsns/fixture/0");
    assert_eq!(
        receipt.thumb_url.as_deref(),
        Some("https://mmsns.qpic.cn/mmsns/fixture/150")
    );
    assert_eq!(receipt.received_bytes, payload.len() as u64);

    let writes = transport.written.lock().unwrap();
    // Header + KV + "filedata" prefix, chunk 1 (256 KiB), chunk 2 (100 B).
    assert_eq!(writes.len(), 3);
    assert_eq!(writes[1].len(), SNS_CDN_CHUNK_BYTES);
    assert_eq!(writes[2].len(), 100);

    let all_written: Vec<u8> = writes.iter().flatten().copied().collect();
    let hdr = SnsCdnHeader::decode(&all_written[..SNS_CDN_HEADER_BYTES]).unwrap();
    assert_eq!(hdr.selector(), 10002);
    assert_eq!(hdr.frame_len(), all_written.len());
    assert_eq!(hdr.body_len(), all_written.len() - SNS_CDN_HEADER_BYTES);
    assert_eq!(hdr.weixinnum(), 123456);

    let kv = SnsCdnKvBody::decode(&all_written[SNS_CDN_HEADER_BYTES..]).unwrap();
    assert_eq!(kv.unique_value(b"rsaver").unwrap(), Some(b"1".as_slice()));
    assert_eq!(kv.unique_value(b"rsavalue").unwrap().unwrap().len(), 128);
    assert_eq!(kv.unique_value(b"wxmsgsignature").unwrap(), None);
    assert_eq!(
        kv.unique_value(b"filetype").unwrap(),
        Some(b"20201".as_slice())
    );
    assert_eq!(
        kv.unique_value(b"apptype").unwrap(),
        Some(b"116".as_slice())
    );
    let numeric_task_id = kv.unique_u64(b"taskid").unwrap().unwrap();
    assert!(numeric_task_id > 0);
    assert_eq!(
        kv.unique_value(b"filekey").unwrap(),
        Some(b"sns_img_001".as_slice())
    );
    assert_eq!(kv.unique_value(b"offset").unwrap(), Some(b"0".as_slice()));
    assert_eq!(
        kv.unique_value(b"lastretcode").unwrap(),
        Some(b"0".as_slice())
    );
    assert_eq!(
        kv.unique_value(b"cli-quic-flag").unwrap(),
        Some(b"0".as_slice())
    );
    assert_eq!(kv.unique_value(b"touser").unwrap(), Some(b"".as_slice()));
    assert_eq!(
        kv.unique_value(b"compresstype").unwrap(),
        Some(b"0".as_slice())
    );
    assert_eq!(
        kv.unique_value(b"enablehit").unwrap(),
        Some(b"1".as_slice())
    );
    assert_eq!(
        kv.unique_value(b"existancecheck").unwrap(),
        Some(b"0".as_slice())
    );
    assert_eq!(
        kv.unique_value(b"largesvideo").unwrap(),
        Some(b"0".as_slice())
    );
    assert_eq!(
        kv.unique_value(b"sourceflag").unwrap(),
        Some(b"0".as_slice())
    );
    assert_eq!(
        kv.unique_value(b"advideoflag").unwrap(),
        Some(b"0".as_slice())
    );
    assert_eq!(
        kv.unique_value(b"file_format").unwrap(),
        Some(b"0".as_slice())
    );
    assert_eq!(
        kv.unique_value(b"mid_format").unwrap(),
        Some(b"0".as_slice())
    );
    assert_eq!(
        kv.unique_value(b"setofpicformat").unwrap(),
        Some(b"".as_slice())
    );
    assert_eq!(
        kv.unique_value(b"imgheight").unwrap(),
        Some(b"1440".as_slice())
    );
    assert_eq!(
        kv.unique_value(b"imgwidth").unwrap(),
        Some(b"1080".as_slice())
    );
    assert_eq!(kv.unique_value(b"hasthumb").unwrap(), Some(b"1".as_slice()));

    let expected_md5 = hex::encode(crypto::md5(&payload));
    let expected_crc = adler32_zero(&payload).to_string();
    assert_eq!(
        kv.unique_value(b"filemd5").unwrap(),
        Some(expected_md5.as_bytes())
    );
    assert_eq!(
        kv.unique_value(b"rawfilemd5").unwrap(),
        Some(expected_md5.as_bytes())
    );
    assert_eq!(
        kv.unique_value(b"filecrc").unwrap(),
        Some(expected_crc.as_bytes())
    );

    let expected_thumb_md5 = hex::encode(crypto::md5(&thumb));
    let expected_thumb_crc = adler32_zero(&thumb).to_string();
    assert_eq!(
        kv.unique_value(b"rawthumbmd5").unwrap(),
        Some(expected_thumb_md5.as_bytes())
    );
    assert_eq!(
        kv.unique_value(b"thumbcrc").unwrap(),
        Some(expected_thumb_crc.as_bytes())
    );

    assert_eq!(
        kv.unique_value(b"filedata").unwrap(),
        Some(payload.as_slice())
    );
    assert_eq!(kv.entries().last().unwrap().key, b"filedata");
}

#[tokio::test]
async fn ecb_upload_declares_padded_total_and_rejects_control_pending() {
    let payload = vec![0x33; 32];
    let declared = sns_declared_upload_bytes(32, SnsCdnFileMode::Aes128Ecb).unwrap();
    assert_eq!(declared, 48);
    let declared_s = declared.to_string();
    let replies = VecDeque::from(vec![make_reply_frame(&[
        SnsCdnKvEntry {
            key: b"retcode",
            value: b"0",
        },
        SnsCdnKvEntry {
            key: b"recvlen",
            value: declared_s.as_bytes(),
        },
        SnsCdnKvEntry {
            key: b"isretry",
            value: b"1",
        },
        SnsCdnKvEntry {
            key: b"fileurl",
            value: b"https://mmsns.qpic.cn/mmsns/fixture/0",
        },
    ])]);
    let transport = MockStreamTransport {
        written: Arc::new(Mutex::new(Vec::new())),
        replies: Arc::new(Mutex::new(replies)),
    };
    let req = SnsUploadRequest {
        task_id: "sns_ecb_001".into(),
        file_type: 20201,
        app_type: 101,
        header_selector: sns_upload_header_selector(101, 20201),
        file_mode: SnsCdnFileMode::Aes128Ecb,
        rsa_key: test_rsa_key(),
        data: payload,
        thumb_data: None,
        thumb_file_type: None,
        image_dimensions: None,
        wx_msg_signature: None,
        timeout: Duration::from_secs(10),
    };
    let err = upload_sns_media_async(
        &test_cdn_config(),
        &req,
        &transport,
        &SystemClock::new(),
        |_, _| Ok(()),
    )
    .await
    .unwrap_err();
    assert_eq!(
        err.downcast_ref::<SnsUploadError>(),
        Some(&SnsUploadError::ControlSignal)
    );
    let all_written: Vec<u8> = transport
        .written
        .lock()
        .unwrap()
        .iter()
        .flatten()
        .copied()
        .collect();
    let kv = SnsCdnKvBody::decode(&all_written[SNS_CDN_HEADER_BYTES..]).unwrap();
    assert_eq!(kv.unique_value(b"filedata").unwrap().unwrap().len(), 48);
}

#[tokio::test]
async fn selector_mapping_and_server_rejection_code_are_preserved() {
    assert_eq!(sns_upload_header_selector(116, 20201), 10002);
    assert_eq!(sns_upload_header_selector(116, 20202), 10002);
    assert_eq!(sns_upload_header_selector(262, 20210), 10002);
    assert_eq!(sns_upload_header_selector(1, 20201), 10003);

    let transport = MockStreamTransport {
        written: Arc::new(Mutex::new(Vec::new())),
        replies: Arc::new(Mutex::new(VecDeque::from(vec![make_reply_frame(&[
            SnsCdnKvEntry {
                key: b"retcode",
                value: b"-5103059",
            },
        ])]))),
    };
    let req = SnsUploadRequest {
        task_id: "sns_rej_001".into(),
        file_type: 20201,
        app_type: 116,
        header_selector: sns_upload_header_selector(116, 20201),
        file_mode: SnsCdnFileMode::Plaintext,
        rsa_key: test_rsa_key(),
        data: vec![0xaa; 16],
        thumb_data: None,
        thumb_file_type: None,
        image_dimensions: None,
        wx_msg_signature: None,
        timeout: Duration::from_secs(10),
    };
    let err = upload_sns_media_async(
        &test_cdn_config(),
        &req,
        &transport,
        &SystemClock::new(),
        |_, _| Ok(()),
    )
    .await
    .unwrap_err();
    assert_eq!(
        err.downcast_ref::<SnsUploadError>(),
        Some(&SnsUploadError::ServerRejected(-5103059))
    );
    assert_eq!(
        err.downcast_ref::<SnsUploadError>()
            .unwrap()
            .diagnostic_code(),
        -5103059
    );
}

#[test]
fn default_sns_v1_rsa_key_validates_and_wraps_128_byte_ciphertext() {
    let key = SnsCdnRsaPublicKey::default_sns_v1().unwrap();
    assert_eq!(key.version, "1");
    assert_eq!(key.modulus_be.len(), 128);
    assert_eq!(key.exponent_be, vec![0x01, 0x00, 0x01]);
    let wrapped = SnsCdnUploadKey::generate(&key).unwrap();
    assert_eq!(wrapped.rsa_value().len(), 128);
}

#[tokio::test]
async fn video_upload_uses_zero_seed_adler32_and_omits_image_only_headers() {
    assert_eq!(adler32_zero(b"abc"), (0x024a << 16) | 0x0126);
    let movie = vec![0x22; 512];
    let poster = vec![0xff, 0xd8, 0xff, 0xd9];
    let total_s = movie.len().to_string();
    let replies = VecDeque::from(vec![make_reply_frame(&[
        SnsCdnKvEntry {
            key: b"retcode",
            value: b"0",
        },
        SnsCdnKvEntry {
            key: b"recvlen",
            value: total_s.as_bytes(),
        },
        SnsCdnKvEntry {
            key: b"fileurl",
            value: b"https://snsvideo.qpic.cn/fixture/video.mp4",
        },
        SnsCdnKvEntry {
            key: b"thumburl",
            value: b"https://snsvideo.qpic.cn/fixture/poster.jpg",
        },
    ])]);
    let transport = MockStreamTransport {
        written: Arc::new(Mutex::new(Vec::new())),
        replies: Arc::new(Mutex::new(replies)),
    };
    let req = SnsUploadRequest {
        task_id: "sns_vid_001".into(),
        file_type: 20202,
        app_type: 102,
        header_selector: sns_upload_header_selector(102, 20202),
        file_mode: SnsCdnFileMode::Plaintext,
        rsa_key: test_rsa_key(),
        data: movie.clone(),
        thumb_data: Some(poster.clone()),
        thumb_file_type: None,
        image_dimensions: None,
        wx_msg_signature: None,
        timeout: Duration::from_secs(10),
    };
    let receipt = upload_sns_media_async(
        &test_cdn_config(),
        &req,
        &transport,
        &SystemClock::new(),
        |_, _| Ok(()),
    )
    .await
    .unwrap();
    assert_eq!(
        receipt.file_url,
        "https://snsvideo.qpic.cn/fixture/video.mp4"
    );
    assert_eq!(
        receipt.thumb_url.as_deref(),
        Some("https://snsvideo.qpic.cn/fixture/poster.jpg")
    );

    let all_written: Vec<u8> = transport
        .written
        .lock()
        .unwrap()
        .iter()
        .flatten()
        .copied()
        .collect();
    let hdr = SnsCdnHeader::decode(&all_written[..SNS_CDN_HEADER_BYTES]).unwrap();
    assert_eq!(hdr.selector(), 10002);
    let kv = SnsCdnKvBody::decode(&all_written[SNS_CDN_HEADER_BYTES..]).unwrap();
    assert_eq!(
        kv.unique_value(b"apptype").unwrap(),
        Some(b"102".as_slice())
    );
    assert_eq!(
        kv.unique_value(b"filetype").unwrap(),
        Some(b"20202".as_slice())
    );
    assert_eq!(kv.unique_value(b"hasthumb").unwrap(), Some(b"1".as_slice()));
    assert_eq!(kv.unique_value(b"thumbfiletype").unwrap(), None);
    assert_eq!(kv.unique_value(b"imgwidth").unwrap(), None);
    assert_eq!(kv.unique_value(b"imgheight").unwrap(), None);
    assert_eq!(
        kv.unique_value(b"filecrc").unwrap(),
        Some(adler32_zero(&movie).to_string().as_bytes())
    );
    assert_eq!(
        kv.unique_value(b"thumbcrc").unwrap(),
        Some(adler32_zero(&poster).to_string().as_bytes())
    );
}

#[tokio::test]
async fn video_upload_handles_more_than_64_progress_acks_before_completion() {
    let movie = vec![0x33; 512];
    let poster = vec![0xff, 0xd8, 0xff, 0xd9];
    let total_s = movie.len().to_string();
    let mut replies = VecDeque::new();
    for step in 1..=100u64 {
        let ack = ((step * 5).min(movie.len() as u64)).to_string();
        replies.push_back(make_reply_frame(&[
            SnsCdnKvEntry {
                key: b"retcode",
                value: b"0",
            },
            SnsCdnKvEntry {
                key: b"recvlen",
                value: ack.as_bytes(),
            },
        ]));
    }
    replies.push_back(make_reply_frame(&[
        SnsCdnKvEntry {
            key: b"retcode",
            value: b"0",
        },
        SnsCdnKvEntry {
            key: b"recvlen",
            value: total_s.as_bytes(),
        },
        SnsCdnKvEntry {
            key: b"fileurl",
            value: b"https://snsvideo.qpic.cn/fixture/video100.mp4",
        },
        SnsCdnKvEntry {
            key: b"thumburl",
            value: b"https://snsvideo.qpic.cn/fixture/poster100.jpg",
        },
    ]));
    let transport = MockStreamTransport {
        written: Arc::new(Mutex::new(Vec::new())),
        replies: Arc::new(Mutex::new(replies)),
    };
    let req = SnsUploadRequest {
        task_id: "sns_vid_100".into(),
        file_type: 20202,
        app_type: 102,
        header_selector: sns_upload_header_selector(102, 20202),
        file_mode: SnsCdnFileMode::Plaintext,
        rsa_key: test_rsa_key(),
        data: movie,
        thumb_data: Some(poster),
        thumb_file_type: None,
        image_dimensions: None,
        wx_msg_signature: None,
        timeout: Duration::from_secs(10),
    };
    let receipt = upload_sns_media_async(
        &test_cdn_config(),
        &req,
        &transport,
        &SystemClock::new(),
        |_, _| Ok(()),
    )
    .await
    .unwrap();
    assert_eq!(
        receipt.file_url,
        "https://snsvideo.qpic.cn/fixture/video100.mp4"
    );
    assert_eq!(
        receipt.thumb_url.as_deref(),
        Some("https://snsvideo.qpic.cn/fixture/poster100.jpg")
    );
}

#[tokio::test]
async fn video_upload_accumulates_split_thumburl_and_fileurl_across_frames() {
    let movie = vec![0x44; 512];
    let poster = vec![0xff, 0xd8, 0xff, 0xd9];
    let replies = VecDeque::from(vec![
        make_reply_frame(&[
            SnsCdnKvEntry {
                key: b"retcode",
                value: b"0",
            },
            SnsCdnKvEntry {
                key: b"recvlen",
                value: b"256",
            },
            SnsCdnKvEntry {
                key: b"thumburl",
                value: b"https://snsvideo.qpic.cn/fixture/split-poster.jpg",
            },
        ]),
        make_reply_frame(&[
            SnsCdnKvEntry {
                key: b"retcode",
                value: b"0",
            },
            SnsCdnKvEntry {
                key: b"fileurl",
                value: b"https://snsvideo.qpic.cn/fixture/split-video.mp4",
            },
        ]),
    ]);
    let transport = MockStreamTransport {
        written: Arc::new(Mutex::new(Vec::new())),
        replies: Arc::new(Mutex::new(replies)),
    };
    let req = SnsUploadRequest {
        task_id: "sns_vid_split".into(),
        file_type: 20202,
        app_type: 102,
        header_selector: sns_upload_header_selector(102, 20202),
        file_mode: SnsCdnFileMode::Plaintext,
        rsa_key: test_rsa_key(),
        data: movie,
        thumb_data: Some(poster),
        thumb_file_type: None,
        image_dimensions: None,
        wx_msg_signature: None,
        timeout: Duration::from_secs(10),
    };
    let receipt = upload_sns_media_async(
        &test_cdn_config(),
        &req,
        &transport,
        &SystemClock::new(),
        |_, _| Ok(()),
    )
    .await
    .unwrap();
    assert_eq!(
        receipt.file_url,
        "https://snsvideo.qpic.cn/fixture/split-video.mp4"
    );
    assert_eq!(
        receipt.thumb_url.as_deref(),
        Some("https://snsvideo.qpic.cn/fixture/split-poster.jpg")
    );
    assert_eq!(receipt.received_bytes, 256);
}
