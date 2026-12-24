use super::*;

const APP: &str = "wx0123456789abcdef";

/// `/a.js` (3 bytes) and `/b/c.json` (2 bytes), written out by hand from the format rather
/// than by an encoder: magic, info number, index length, data length, magic and file count,
/// then for each file its name length, name, offset and size, all big-endian.
const PACKAGE: &[u8] = b"\xbe\0\0\0\0\0\0\0\x2a\0\0\0\x05\xed\0\0\0\x02\
\0\0\0\x05/a.js\0\0\0\x38\0\0\0\x03\
\0\0\0\x09/b/c.json\0\0\0\x3b\0\0\0\x02\
1+1{}";

/// The AES-encrypted 1,024 bytes of a package holding `/app.json`, produced with OpenSSL's
/// command line and Python's `hashlib.pbkdf2_hmac`, not with this crate.
const ENCRYPTED_HEAD: &str = "\
3c4374f7b0882161d2fcefb7b68d0d895ad8f2adec8c3038f80089b9b5ada95f3f536821c9a02332354aa33d\
9fe23997a7a167b8a6dc8b513b2aa5e382f4fd0cb6716dad0d6361f0cfba49f64ca01ec98703c1eedcc33fec\
33b121db0a7d2c307fbcbdedd99cc11f0888cd3b4d29b7b708f052384029b5c2d4b60e5b29cdc3c03468f46a\
2e4c1022a2282dc360a327404e70d524716dc3a408a087825ef6793dd8f2587ffc796e3cae27756a0b69ca13\
189864a480ba28c02067eaa344db43a1eaee517e97aadcabb4ba07d80a28cd414348a72eb09661d5575c6ff1\
efdc04af44ef9107384724701e7915f29fbf41b697366eabe887c9631678a441b4c1dcd76d8f58d0eec1d854\
d05b7bc586e939e3546768ee89a252255948b5b239a8552de26661523415ed6b29529442a46f2e2adc5c1846\
c4b7389a00cb269319b0d7d3fadbe1eba8f81d8919ba77ac3ce46360b4530a5bdef9eca957496eecab91ec43\
bbd60ea0f650474b96b041f3eb32f027d466bc5b1894a90e15d09e5478803c97626c22bb326779d66b0146cc\
fd163cfbc79730c024a96224aa60c7264ec646aa834cf40d3d8b955e8f2f3759da31e32f2d91915f896bb9b9\
51b693206a5463f10647100427f3e1e148817dd37fe60f72f1a59becf3dd44e8b81ff3478f7b2e4c1c6b942a\
91f3aaccab4a5453fdc82d3fc74c16745d00ca00c9994b576658dda976013f90843ac6f5bef06f9b8972d796\
784034a2cdfc93c4aab20b8be2d3dd276361e0fb88e42d271b57ddfb2cafb1a5a4e8f92e2c775913b9299505\
b655ad086919b9f6506358b89f298b787708947e9477d28d443fe2827a26366900e79a396af4e3b7e06d9fb5\
4ade9d0de374f866c902f3d3d76438d9057d03574a5a5f2d7c367ca2947a05817f10aed4800f28a06ccb50cb\
e0961dc15b85cd2c26d6b05429845810df08adb14a50d090cdc60779e23b29b6c6a2490ea636791964217d57\
cac86cda393456326900e97609200bbea3be3ad0673ffa6fbf2ba7ffc610ef356adf0c7bce6b9256e471cb7a\
ff0baa04c70c8efb487282e33f9069ebfed46e163f4d918e38b030c53b855487d51fb2c0b06ccc3fa30f7ba9\
f0ef4d7dba50b62f447f23a646e29e363ec04f4d54416048b2bbda1d9c3d9b909cc76261e24b39394fb447b5\
078f642614d8a3a90dc5be94de60bf3a401acd35a3e959b64b178a5bd2788076f26e49a58590650a05a12e24\
a29e455301140ddd92c39c08afba59af177f9c2e575b2cba34c9fef9fe4790ab25b3b824a5eaaa5629ea0e2d\
f8d3e16b799bc9950ae45a7a558151e9cbabfe0a817bac117067060f984de638e7c590870c2f48c501f0d575\
9e9c458dcd3caa6a0eea6b05c3899899652e70c896fbc23e5fc38f161681c7d6118032cd50043b710cf25d83\
5972582e301203cee89aed33";

fn package(files: &[(&str, &[u8])]) -> Vec<u8> {
    let index: usize = 4 + files.iter().map(|(name, _)| 12 + name.len()).sum::<usize>();
    let data: usize = files.iter().map(|(_, contents)| contents.len()).sum();
    let mut bytes = vec![0xbe, 0, 0, 0, 0];
    bytes.extend((index as u32).to_be_bytes());
    bytes.extend((data as u32).to_be_bytes());
    bytes.push(0xed);
    bytes.extend((files.len() as u32).to_be_bytes());
    let mut offset = 14 + index;
    for (name, contents) in files {
        bytes.extend((name.len() as u32).to_be_bytes());
        bytes.extend(name.as_bytes());
        bytes.extend((offset as u32).to_be_bytes());
        bytes.extend((contents.len() as u32).to_be_bytes());
        offset += contents.len();
    }
    for (_, contents) in files {
        bytes.extend(*contents);
    }
    bytes
}

fn refused(bytes: Vec<u8>) -> bool {
    Archive::open(APP, bytes).is_err()
}

#[test]
fn app_ids_are_wx_and_sixteen_lowercase_hex_digits() {
    assert!(valid_app_id(APP));
    for bad in [
        "",
        "wx",
        "wx0123456789abcde",
        "wx0123456789abcdef0",
        "wx0123456789ABCDEF",
        "wx0123456789abcdeg",
        "gh0123456789abcdef",
        "wx../../../../abcd",
    ] {
        assert!(!valid_app_id(bad), "{bad}");
        assert!(Archive::open(bad, PACKAGE.to_vec()).is_err(), "{bad}");
    }
}

#[test]
fn a_hand_written_package_lists_its_files() {
    let archive = Archive::open(APP, PACKAGE.to_vec()).unwrap();
    let files: Vec<_> = archive.files().collect();
    assert_eq!(
        files,
        [("a.js", Some(&b"1+1"[..])), ("b/c.json", Some(&b"{}"[..]))]
    );
}

#[test]
fn only_the_two_package_forms_are_recognised() {
    assert!(starts_like_package(PACKAGE));
    assert!(starts_like_package(b"V1MMWX\0"));
    for other in [&b""[..], b"\xbe", b"<html></html>", b"PK\x03\x04"] {
        assert!(!starts_like_package(other), "{other:?}");
    }
}

#[test]
fn an_encrypted_package_opens_with_its_own_app_id_only() {
    let mut wrapped = ENCRYPTED_MAGIC.to_vec();
    wrapped.extend(
        (0..ENCRYPTED_HEAD.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&ENCRYPTED_HEAD[at..at + 2], 16).unwrap()),
    );
    // The rest of the file is spaces masked with `e`, the AppID's second-to-last character.
    wrapped.extend([b' ' ^ b'e'; 135]);
    let archive = Archive::open(APP, wrapped.clone()).unwrap();
    let (name, contents) = archive.files().next().unwrap();
    assert_eq!(name, "app.json");
    let contents = contents.unwrap();
    assert_eq!(contents.len(), 1119);
    assert_eq!(contents.trim_ascii_end(), br#"{"pages":["index"]}"#);

    assert!(Archive::open("wx0123456789abcdee", wrapped.clone()).is_err());
    wrapped.truncate(1029);
    assert!(refused(wrapped));
}

#[test]
fn key_derivation_matches_rfc_6070() {
    // RFC 6070, PBKDF2-HMAC-SHA1, third test vector: 4,096 rounds, 20 bytes.
    let mut key = [0; 20];
    pbkdf2::pbkdf2_hmac::<sha1::Sha1>(b"password", b"salt", 4096, &mut key);
    assert_eq!(
        key,
        [
            0x4b, 0x00, 0x79, 0x01, 0xb7, 0x65, 0x48, 0x9a, 0xbe, 0xad, 0x49, 0xd9, 0x26, 0xf7,
            0x21, 0xd0, 0x65, 0xa4, 0x29, 0xc1
        ]
    );
}

#[test]
fn names_that_leave_the_directory_are_refused() {
    for name in [
        "../a.js",
        "/../a.js",
        "a/../../b.js",
        "a/./b.js",
        "//etc/passwd",
        "a//b.js",
        "a/",
        "/",
        "..\\a.js",
        "a\0.js",
        "a\n.js",
    ] {
        assert!(refused(package(&[(name, b"x")])), "{name:?}");
    }
}

#[test]
fn a_name_listed_twice_has_no_contents() {
    let bytes = package(&[("/a.js", b"1"), ("a.js", b"2"), ("/b.js", b"3")]);
    let archive = Archive::open(APP, bytes).unwrap();
    let files: Vec<_> = archive.files().collect();
    assert_eq!(files, [("a.js", None), ("b.js", Some(&b"3"[..]))]);
}

#[test]
fn a_damaged_package_is_refused_without_a_panic() {
    for length in 0..PACKAGE.len() {
        assert!(refused(PACKAGE[..length].to_vec()), "{length}");
    }
    let mut longer = PACKAGE.to_vec();
    longer.push(0);
    assert!(refused(longer));
    // Every index byte set to its highest value: lengths, offsets and sizes past the end.
    for at in (0..56).filter(|at| !(1..5).contains(at)) {
        let mut bytes = PACKAGE.to_vec();
        bytes[at] = 0xff;
        assert!(refused(bytes), "{at}");
    }
    // A file that starts inside the index.
    let mut inside = PACKAGE.to_vec();
    inside[30] = 0x20;
    assert_eq!(PACKAGE[30], 0x38);
    assert!(refused(inside));
    // More files than the limit.
    let many = vec![("/a", &b""[..]); MAX_FILES + 1];
    assert!(refused(package(&many)));
    assert!(refused(vec![0xbe; MAX_PACKAGE_BYTES + 1]));
}
