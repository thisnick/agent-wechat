use super::*;

fn test_state() -> AccountState {
    AccountState {
        schema: 1,
        uin: 42,
        own_username: "wxid_synthetic".into(),
        device: crate::DeviceProfile {
            device_id: b"l0123456789abcde".to_vec(),
            device_type: "linux".into(),
            client_version: -227271398,
        },
        session_key: vec![1; 16],
        request_key: vec![2; 24],
        response_key: vec![3; 24],
        auto_auth_key: vec![4; 16],
        key_info: vec![],
        database_password: vec![],
        cookie: vec![],
        long_host: "long.weixin.qq.com".into(),
        short_host: "short.weixin.qq.com".into(),
        auth_snapshot: Default::default(),
    }
}

/// Hand-written wire fixture (not produced by our encoder) matching the protobuf
/// layout of a CGI 302 (`getprofile`) reply:
/// `BaseResponse{ret:0}`, `ModUserInfo{f2:"wxid_syn", f3:"Alice", f10:2, f11:"CA",
/// f12:"SF", f13:"Hi", f14:1, f27:"alice_id", f38:"US"}`,
/// `UserInfoExt{f1:{f1:1, f2:"https://example.invalid/bg", f3:99, f4:128, f5:0},
/// f9:"https://example.invalid/0", f10:"https://example.invalid/132", f38:"shoulder", f39:3}`.
#[test]
fn decodes_hand_written_getprofile_wire_fixture() {
    // Field 1: BaseResponse { 1: 0 } -> 0a 02 08 00
    // ModUserInfo:
    //   f2 SK("wxid_syn") = 12 0a 0a 08 77 78 69 64 5f 73 79 6e
    //   f3 SK("Alice")    = 1a 07 0a 05 41 6c 69 63 65
    //   f10 Sex=2         = 50 02
    //   f11 "CA"          = 5a 02 43 41
    //   f12 "SF"          = 62 02 53 46
    //   f13 "Hi"          = 6a 02 48 69
    //   f14 PersonalCard=1= 70 01
    //   f27 "alice_id"    = da 01 08 61 6c 69 63 65 5f 69 64
    //   f38 "US"          = b2 02 02 55 53
    //   total ModUserInfo = 12+9+2+4+4+4+2+11+5 = 53 bytes (0x35)
    // UserInfoExt:
    //   f1 SnsUserInfo { f1:1, f2:"http://bg", f3:99, f4:128 }
    //      08 01 12 09 68 74 74 70 3a 2f 2f 62 67 18 63 20 80 01 (18 bytes = 0x12)
    //      wrapped as f1: 0a 12 ... (20 bytes)
    //   f9 "http://b"     = 4a 08 68 74 74 70 3a 2f 2f 62 (10 bytes)
    //   f10 "http://s"    = 52 08 68 74 74 70 3a 2f 2f 73 (10 bytes)
    //   f38 "shoulder"    = b2 02 08 73 68 6f 75 6c 64 65 72 (11 bytes)
    //   f39 3             = b8 02 03 (3 bytes)
    //   total UserInfoExt = 20+10+10+11+3 = 54 bytes (0x36)
    let raw = hex::decode(concat!(
        "0a020800",
        "1235",
        "120a0a08777869645f73796e",
        "1a070a05416c696365",
        "5002",
        "5a024341",
        "62025346",
        "6a024869",
        "7001",
        "da0108616c6963655f6964",
        "b202025553",
        "1a36",
        "0a1208011209687474703a2f2f62671863208001",
        "4a08687474703a2f2f62",
        "5208687474703a2f2f73",
        "b2020873686f756c646572",
        "b80203"
    ))
    .unwrap();
    let profile = decode_get_profile(&raw).unwrap();
    assert_eq!(profile.username, "wxid_syn");
    assert_eq!(profile.nickname, "Alice");
    assert_eq!(profile.alias, "alice_id");
    assert_eq!(profile.gender, OwnProfileGender::Female);
    assert_eq!(profile.country, "US");
    assert_eq!(profile.province, "CA");
    assert_eq!(profile.city, "SF");
    assert_eq!(profile.signature, "Hi");
    assert_eq!(profile.personal_card, 1);
    assert_eq!(profile.big_head_img_url, "http://b");
    assert_eq!(profile.small_head_img_url, "http://s");
    assert_eq!(profile.pat_suffix, "shoulder");
    assert_eq!(profile.pat_suffix_version, 3);
    assert_eq!(profile.moments.sns_flag, 1);
    assert_eq!(profile.moments.sns_bg_img_id, "http://bg");
    assert_eq!(profile.moments.sns_bg_object_id, 99);
    assert_eq!(profile.moments.sns_flag_ex, 128);
}

/// Hand-written wire fixtures for CGI 157 (`uploadhdheadimg`), CGI 681 (`oplog`)
/// and CGI 168 (`getqrcode`).
#[test]
fn decodes_hand_written_upload_oplog_and_qr_wire_fixtures() {
    // CGI 157 final reply: BaseResponse{0}, TotalLen=100 (0x64), StartPos=100,
    // FinalImgMd5sum="ab", Big="http://b", Small="http://s".
    let upload_raw = hex::decode(concat!(
        "0a020800",
        "1064",
        "1864",
        "22026162",
        "2a08687474703a2f2f62",
        "3208687474703a2f2f73"
    ))
    .unwrap();
    let uploaded = decode_upload_hd_head_img(&upload_raw).unwrap();
    assert_eq!(uploaded.total_len, 100);
    assert_eq!(uploaded.start_pos, 100);
    assert_eq!(uploaded.final_md5, "ab");
    assert_eq!(uploaded.big_head_img_url, "http://b");
    assert_eq!(uploaded.small_head_img_url, "http://s");

    // CGI 681 reply observed wire layout: {1: 0, 2: {1: 1, 2: [0], 3: {}}} -> 08 00 12 07 08 01 12 01 00 1a 00
    let oplog_raw = hex::decode("0800120708011201001a00").unwrap();
    let oplog = decode_own_profile_oplog(&oplog_raw, 1).unwrap();
    assert_eq!(oplog.service_code, 0);
    assert_eq!(oplog.command_results, vec![0]);
    assert!(oplog.error_messages.is_empty());

    // CGI 168 reply: BaseResponse{0}, f2=empty buffer, f5=0, f9="https://u.test/q", f12=0
    let qr_raw =
        hex::decode("0a0208001202080028004a1068747470733a2f2f752e746573742f716000").unwrap();
    let qr = decode_own_qr_code(&qr_raw).unwrap();
    assert!(qr.image.is_empty());
    assert_eq!(qr.url.as_deref(), Some("https://u.test/q"));
    assert_eq!(qr.status, 0);
}

#[test]
fn builds_validated_profile_requests_and_rejects_oversized_inputs() {
    let state = test_state();
    assert!(get_profile_request(&state).is_ok());

    let req = own_profile_oplog_request(&[
        OwnProfileOplog::Nickname("Bot".into()),
        OwnProfileOplog::Signature("Hello 世界".into()),
        OwnProfileOplog::PatSuffix("hat".into()),
        OwnProfileOplog::PersonCard {
            gender: OwnProfileGender::Male,
            country: "US".into(),
            province: "CA".into(),
            city: "SF".into(),
            signature: "Hello 世界".into(),
            personal_card: 1,
        },
    ])
    .unwrap();
    let outer = p::decode(&req).unwrap();
    let inner = p::decode(p::data(&outer, 1).unwrap()).unwrap();
    assert_eq!(p::scalar(&inner, 1).unwrap(), 4);

    assert!(own_profile_oplog_request(&[OwnProfileOplog::Nickname("   ".into())]).is_err());
    assert!(own_profile_oplog_request(&[OwnProfileOplog::PatSuffix("a".repeat(17))]).is_err());
    assert!(own_profile_oplog_request(&[OwnProfileOplog::Signature("字".repeat(31))]).is_err());
    assert!(own_profile_oplog_request(&[OwnProfileOplog::Signature("字".repeat(30))]).is_ok());

    let chunk = AvatarUploadChunk {
        total_len: 10,
        start_pos: 0,
        data: vec![0xff; 10],
        md5_hex: "0123456789abcdef0123456789abcdef".into(),
    };
    assert!(upload_hd_head_img_request(&state, &chunk).is_ok());

    let qr_reset = own_qr_code_request(
        &state,
        OwnQrCodeStyle::Classic,
        true,
        Some("https://u.test/old"),
    )
    .unwrap();
    let qr_fields = p::decode(&qr_reset).unwrap();
    assert_eq!(p::scalar(&qr_fields, 3).unwrap(), 0);
    assert_eq!(p::scalar(&qr_fields, 4).unwrap(), 2);

    // PersonCard carries server-supplied pass-through values (such as phone-set emoji
    // signatures over 60 half-width units) without failing unrelated gender/region edits.
    assert!(own_profile_oplog_request(&[OwnProfileOplog::PersonCard {
        gender: OwnProfileGender::Female,
        country: "US".into(),
        province: "CA".into(),
        city: "SF".into(),
        signature: "👍🏽".repeat(20),
        personal_card: 1,
    }])
    .is_ok());

    // Optional metadata wire-type mismatches in getqrcode replies do not fail decoding.
    let qr_lenient_raw =
        hex::decode("0a020800120208004a1068747470733a2f2f752e746573742f7162026f6b").unwrap();
    let qr_lenient = decode_own_qr_code(&qr_lenient_raw).unwrap();
    assert_eq!(qr_lenient.url.as_deref(), Some("https://u.test/q"));
    assert_eq!(qr_lenient.status, 0);
}

#[test]
fn upload_hd_head_img_request_enforces_192k_chunk_boundary() {
    let state = test_state();
    let md5_hex = "0123456789abcdef0123456789abcdef".to_owned();
    assert_eq!(AVATAR_UPLOAD_CHUNK_BYTES, 192 * 1024);

    let max_chunk = AvatarUploadChunk {
        total_len: (192 * 1024) as u32,
        start_pos: 0,
        data: vec![0x5a; 192 * 1024],
        md5_hex: md5_hex.clone(),
    };
    let encoded = upload_hd_head_img_request(&state, &max_chunk).unwrap();
    let fields = p::decode(&encoded).unwrap();
    assert_eq!(p::scalar(&fields, 2).unwrap(), (192 * 1024) as u64);
    assert_eq!(p::scalar(&fields, 3).unwrap(), 0);
    assert_eq!(
        p::unbuffer(p::data(&fields, 5).unwrap()).unwrap().len(),
        192 * 1024
    );

    for fallback_len in [60 * 1024, 8 * 1024] {
        let fallback_chunk = AvatarUploadChunk {
            total_len: (192 * 1024) as u32,
            start_pos: 0,
            data: vec![0x5a; fallback_len],
            md5_hex: md5_hex.clone(),
        };
        assert!(upload_hd_head_img_request(&state, &fallback_chunk).is_ok());
    }

    let oversized = AvatarUploadChunk {
        total_len: (192 * 1024 + 1) as u32,
        start_pos: 0,
        data: vec![0x5a; 192 * 1024 + 1],
        md5_hex,
    };
    let err = upload_hd_head_img_request(&state, &oversized).unwrap_err();
    assert_eq!(err.to_string(), "invalid_own_profile_image");
}

#[test]
fn decode_upload_hd_head_img_surfaces_typed_service_rejection() {
    // Hand-written CGI 157 rejection: BaseResponse { Ret = -2 }.
    let raw = hex::decode("0a0b08feffffffffffffffff01").unwrap();
    let err = decode_upload_hd_head_img(&raw).unwrap_err();
    assert_eq!(
        ServiceRejected::find(&err),
        Some(&ServiceRejected::new(Service::UploadAvatar, -2))
    );
    assert_eq!(err.to_string(), "Avatar upload service returned -2");
}
