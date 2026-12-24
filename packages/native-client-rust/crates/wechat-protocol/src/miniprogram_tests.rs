use super::*;

const APP: &str = "wx0123456789abcdef";
const MD5: &str = "0123456789abcdef0123456789abcdef";

/// One `{ 1: key, 2: value }` attribute as field 3, with the lengths written by hand: every
/// part must be shorter than 128 bytes so that a length is one byte.
fn attribute(key: &str, value: &str) -> Vec<u8> {
    let inner = 4 + key.len() + value.len();
    assert!(inner < 128, "{key}");
    let mut bytes = vec![0x1a, inner as u8, 0x0a, key.len() as u8];
    bytes.extend_from_slice(key.as_bytes());
    bytes.extend_from_slice(&[0x12, value.len() as u8]);
    bytes.extend_from_slice(value.as_bytes());
    bytes
}

/// A reply whose base response has code 0, followed by these attributes.
fn info_reply(attributes: &[(&str, &str)]) -> Vec<u8> {
    let mut bytes = vec![0x0a, 0x02, 0x08, 0x00];
    for (key, value) in attributes {
        bytes.extend(attribute(key, value));
    }
    bytes
}

/// The expected bytes are written out by hand from the protobuf wire format, in the field
/// list a live request was accepted with; this crate's encoder did not produce them.
#[test]
fn the_requests_encode_the_accepted_field_lists() {
    // A stand-in base request: field 2, varint 9.
    let base = [0x10, 0x09];
    let mut expected = vec![
        0x0a, 0x02, 0x10, 0x09, // 1: base request
        0x22, 0x12, // 4: AppID, 18 bytes
    ];
    expected.extend_from_slice(APP.as_bytes());
    expected.extend_from_slice(&[
        0x1a, 0x00, // 3: empty sync key
        0x3a, 0x05, 0x08, 0xe9, 0x07, 0x10, 0x00, // 7: { 1: 1001, 2: 0 }
    ]);
    assert_eq!(info_fields(&base, APP).unwrap(), expected);

    let mut expected = vec![
        0x0a, 0x02, 0x10, 0x09, // 1: base request
        0x10, 0x00, // 2: 0
        0x1a, 0x12, // 3: AppID, 18 bytes
    ];
    expected.extend_from_slice(APP.as_bytes());
    expected.extend_from_slice(&[
        0x20, 0xd6, 0x06, // 4: version 854
        0x2a, 0x20, // 5: MD5, 32 bytes
    ]);
    expected.extend_from_slice(MD5.as_bytes());
    expected.extend_from_slice(&[
        0x30, 0x00, // 6: the whole package
        0x38, 0x00, // 7: 0
        0x48, 0x00, // 9: 0
        0x90, 0x01, 0xe9, 0x07, // 18: 1001
        0x9a, 0x01, 0x09, // 19: { 1: 1001, 2: 0, 3: 1, 4: 0 }
        0x08, 0xe9, 0x07, 0x10, 0x00, 0x18, 0x01, 0x20, 0x00,
    ]);
    assert_eq!(package_link_fields(&base, APP, 854, MD5).unwrap(), expected);
}

#[test]
fn a_reply_gives_the_names_the_release_and_the_domains() {
    let app = format!(r#"{{"Appid":"{APP}","Network":{{"RequestDomain":["https://a.invalid"]}}}}"#);
    let version = format!(r#"{{"AppVersion":7,"VersionMD5":"{MD5}","code_size":61}}"#);
    let raw = info_reply(&[
        ("UserName", "gh_0@app"),
        ("NickName", "Demo"),
        ("Signature", "A made-up program"),
        ("BigHeadImgUrl", "https://a.invalid/head"),
        ("BrandIconURL", "https://a.invalid/icon"),
        ("VerifyFlag", "24"),
        ("WxaAppInfo", &app),
        ("WxaAppVersionInfo", &version),
    ]);
    assert_eq!(
        decode_info_reply(&raw, APP).unwrap(),
        MiniProgramInfo {
            app_id: APP.into(),
            username: "gh_0@app".into(),
            name: "Demo".into(),
            description: "A made-up program".into(),
            icon_url: Some("https://a.invalid/icon".into()),
            release: Some(MiniProgramRelease {
                version: 7,
                label: None,
                md5: MD5.into(),
                size_bytes: Some(61),
                subpackages: Vec::new(),
            }),
            domains: MiniProgramDomains {
                request: vec!["https://a.invalid".into()],
                ..Default::default()
            },
        }
    );
}

#[test]
fn the_main_part_is_not_listed_as_a_subpackage() {
    let version: VersionInfo = serde_json::from_str(&format!(
        r#"{{"AppVersion":7,"VersionMD5":"{MD5}","custom_version":"1.2","module_list":[
            {{"name":"/extra/","md5":"{MD5}","size":5,"independent":true}},
            {{"name":"/more/","md5":""}},
            {{"name":"__APP__","md5":"{MD5}","size":9}}]}}"#
    ))
    .unwrap();
    let release = release(version).unwrap().unwrap();
    assert_eq!(release.label.as_deref(), Some("1.2"));
    assert_eq!(
        release.subpackages,
        [
            MiniProgramSubpackage {
                root: "/extra/".into(),
                md5: Some(MD5.into()),
                size_bytes: Some(5),
                independent: true,
            },
            MiniProgramSubpackage {
                root: "/more/".into(),
                md5: None,
                size_bytes: None,
                independent: false,
            },
        ]
    );
}

#[test]
fn a_program_with_nothing_released_has_no_release() {
    for attributes in [
        &[("NickName", "Demo")][..],
        &[("NickName", "Demo"), ("WxaAppVersionInfo", "{}")],
        &[
            ("NickName", "Demo"),
            ("WxaAppInfo", ""),
            ("WxaAppVersionInfo", ""),
        ],
        &[
            ("NickName", "Demo"),
            ("WxaAppVersionInfo", r#"{"AppVersion":0,"VersionMD5":""}"#),
        ],
    ] {
        let info = decode_info_reply(&info_reply(attributes), APP).unwrap();
        assert_eq!(info.release, None);
    }
}

#[test]
fn unusable_replies_and_rejections_stay_apart() {
    let released = format!(r#"{{"AppVersion":7,"VersionMD5":"{MD5}"}}"#);
    for attributes in [
        &[][..],
        &[("NickName", "")],
        &[("NickName", "Demo"), ("WxaAppInfo", "not JSON")],
        &[
            ("NickName", "Demo"),
            ("WxaAppInfo", r#"{"Appid":"wxffffffffffffffff"}"#),
        ],
        &[
            ("NickName", "Demo"),
            ("WxaAppVersionInfo", r#"{"AppVersion":"7"}"#),
        ],
        // A release without the program's AppID.
        &[("NickName", "Demo"), ("WxaAppVersionInfo", &released)],
        &[
            ("NickName", "Demo"),
            (
                "WxaAppVersionInfo",
                r#"{"AppVersion":7,"VersionMD5":"../x"}"#,
            ),
        ],
    ] {
        let error = decode_info_reply(&info_reply(attributes), APP).unwrap_err();
        assert!(error.is::<MiniProgramReplyInvalid>(), "{attributes:?}");
    }
    // An attribute sent as a number, and a truncated reply.
    for raw in [
        &[0x0a, 0x02, 0x08, 0x00, 0x18, 0x01][..],
        &[0x0a, 0x05, 0x08],
    ] {
        let error = decode_info_reply(raw, APP).unwrap_err();
        assert!(error.is::<MiniProgramReplyInvalid>());
    }
    // Base response code -1, a ten-byte varint.
    let mut rejected = vec![0x0a, 0x0b, 0x08];
    rejected.extend([0xff; 9]);
    rejected.push(0x01);
    let error = decode_info_reply(&rejected, APP).unwrap_err();
    let rejection = ServiceRejected::find(&error).unwrap();
    assert_eq!(
        (rejection.service, rejection.code),
        (Service::MiniProgram, -1)
    );
}

#[test]
fn a_package_address_is_decoded_and_never_printed() {
    let url = b"https://a.invalid/p?sig=secret";
    let mut raw = vec![
        0x0a, 0x02, 0x08, 0x00, // 1: base response, code 0
        0x10, 0x00, // 2: result 0
        0x1a, 0x1e, // 3: address, 30 bytes
    ];
    raw.extend_from_slice(url);
    raw.extend_from_slice(&[0x20, 0x90, 0x1c]); // 4: valid for 3,600 seconds
    let link = decode_package_link_reply(&raw).unwrap();
    assert_eq!(link.url.as_bytes(), url);
    assert!(!format!("{link:?}").contains("secret"));

    raw[5] = 0x05; // result 5
    let error = decode_package_link_reply(&raw).unwrap_err();
    let rejection = ServiceRejected::find(&error).unwrap();
    assert_eq!(
        (rejection.service, rejection.code),
        (Service::MiniProgramPackage, 5)
    );
    // No address.
    let error = decode_package_link_reply(&raw[..4]).unwrap_err();
    assert!(error.is::<MiniProgramReplyInvalid>());
}
