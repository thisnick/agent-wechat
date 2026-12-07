//! Bounded Moments publication platform report encoder (`wc_report`).
//!
//! Encodes the outer 6-field protobuf envelope (`38 / 5 / 0`), zlib-compressed
//! 3-field CRC wrapper, and collector body fields matching the observed Mac/Darwin
//! report pipeline. No raw proprietary white-box table bytes are embedded.

use crate::{crypto::aes_128_cbc_encrypt, protobuf as p};
use anyhow::{ensure, Result};
use flate2::{write::ZlibEncoder, Compression};
use std::io::Write;
use zeroize::Zeroize;

const MAX_REPORT_INPUT_FIELD_BYTES: usize = 512;
const MAX_REPORT_BODY_BYTES: usize = 32 * 1024;
const MAX_REPORT_OUTER_BYTES: usize = 64 * 1024;

/// Host-supplied platform telemetry inputs for building one fresh `wc_report`.
/// Host environment metrics encoded into `wc_report`.
/// Deliberately omits `Debug` so device identifiers are not logged implicitly.
#[derive(Clone)]
pub struct MomentPlatformReportInput {
    /// Collection timestamp in whole seconds.
    pub collection_seconds: u64,
    /// Sub-second microseconds part of collection timestamp.
    pub collection_micros: u32,
    /// Hex-encoded device identifier.
    pub device_id_hex: String,
    /// Operating system version string.
    pub os_version: String,
    /// Operating system build identifier.
    pub os_build: String,
    /// Hardware model string.
    pub hw_model: String,
    /// Hardware machine architecture string.
    pub hw_machine: String,
    /// Number of logical CPU cores.
    pub hw_ncpu: u32,
    /// Local host name.
    pub host_name: String,
    /// System language code.
    pub language: String,
    /// System country/region code.
    pub country: String,
    /// Application bundle identifier.
    pub bundle_id: String,
    /// Application bundle display name.
    pub bundle_name: String,
    /// Application version string.
    pub bundle_version: String,
    /// Application support directory path.
    pub app_support_path: String,
    /// Primary network interface MAC address.
    pub ethernet_mac: String,
    /// First installation timestamp in seconds.
    pub first_install_time: u64,
    /// System boot timestamp in seconds.
    pub boot_time_sec: u64,
    /// Kernel `sysname` string.
    pub kernel_sysname: String,
    /// Kernel `nodename` string.
    pub kernel_nodename: String,
    /// Kernel `release` string.
    pub kernel_release: String,
    /// Kernel `version` string.
    pub kernel_version: String,
    /// Kernel `machine` string.
    pub kernel_machine: String,
}

/// Key material for the outer `wc_report` AES-128-CBC envelope.
/// Zeroizes key and IV bytes on drop and deliberately omits `Debug`/`Clone`.
pub struct MomentPlatformReportKey {
    /// 8-byte key identifier header.
    pub key_id: [u8; 8],
    /// 16-byte AES-128-CBC encryption key.
    pub aes_key: [u8; 16],
    /// 16-byte AES-128-CBC initialization vector.
    pub aes_iv: [u8; 16],
}

impl Drop for MomentPlatformReportKey {
    fn drop(&mut self) {
        self.key_id.zeroize();
        self.aes_key.zeroize();
        self.aes_iv.zeroize();
    }
}

impl MomentPlatformReportKey {
    /// Verified `"00000003"` AES-128-CBC key and IV equivalent to the Mac 4.2.1
    /// (`270601`/`270604`) report transform context.
    pub const fn default_v3() -> Self {
        Self {
            key_id: *b"00000003",
            aes_key: [
                0x59, 0xe8, 0x56, 0x01, 0x50, 0x78, 0x2c, 0x12, 0x91, 0xe0, 0x39, 0xcc, 0x8d, 0xc2,
                0xc4, 0x53,
            ],
            aes_iv: [
                0x0c, 0x0a, 0x65, 0xeb, 0x43, 0x3f, 0x14, 0x48, 0x22, 0xc2, 0xf7, 0xb6, 0xe1, 0x43,
                0x87, 0x59,
            ],
        }
    }
}

/// Standard IEEE CRC-32 (`0xedb8_8320`).
pub(crate) fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}

const fn spread_even_bits(x: u32) -> u64 {
    let mut out = 0u64;
    let mut i = 0u32;
    while i < 32 {
        if (x >> i) & 1 != 0 {
            out |= 1u64 << (2 * i);
        }
        i += 1;
    }
    out
}

fn xor_mask8(bytes: &[u8], mask8: u8) -> Vec<u8> {
    bytes.iter().map(|&b| b ^ mask8).collect()
}

const fn report_key32(tv_sec_u32: u32) -> u32 {
    let mut b = tv_sec_u32.to_le_bytes();
    let mut i = 0;
    while i < 4 {
        if b[i] == 0 {
            b[i] = 0x80;
        }
        i += 1;
    }
    u32::from_le_bytes(b)
}

fn enc_bytes_v2(pt: &[u8], key32: u32, c32: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(pt.len());
    let n4 = pt.len() / 4;
    for i in 0..n4 {
        let w = u32::from_le_bytes(pt[i * 4..i * 4 + 4].try_into().unwrap());
        let w11 = w.rotate_left(((i + 1) & 31) as u32);
        let k = key32.rotate_right((i & 31) as u32) ^ c32.rotate_left((i & 31) as u32);
        let sh = ((i & 31) ^ 31) as u32;
        let xored = w11 ^ k;
        let out_w = if sh != 0 {
            xored.rotate_right(sh)
        } else {
            xored
        };
        out.extend_from_slice(&out_w.to_le_bytes());
    }
    let rem = pt.len() & 3;
    let k8 = key32 as u8;
    let c8 = c32 as u8;
    let base = n4 * 4;
    for j in 0..rem {
        let b = pt[base + j].rotate_left(((j + 1) & 7) as u32);
        let k = k8.rotate_right((j & 7) as u32) ^ c8.rotate_left((j & 7) as u32);
        let sh = ((j & 7) ^ 7) as u32;
        let xored = b ^ k;
        let out_b = if sh != 0 {
            xored.rotate_right(sh)
        } else {
            xored
        };
        out.push(out_b);
    }
    out
}

const fn enc_u64_v2(key32: u32, c_lo: u32, c_hi: u32) -> u64 {
    let lo = (key32 ^ c_lo).rotate_left(1);
    let hi = (key32 ^ c_hi).rotate_left(1);
    (lo as u64) | ((hi as u64) << 32)
}

fn check_field_budget(name: &str, value: &str) -> Result<()> {
    ensure!(
        value.len() <= MAX_REPORT_INPUT_FIELD_BYTES,
        "Report input field {name} too large"
    );
    Ok(())
}

/// Encode the inner collector body protobuf in verified field order.
pub fn encode_moment_platform_report_body(input: &MomentPlatformReportInput) -> Result<Vec<u8>> {
    ensure!(
        input.collection_seconds > 0 && input.collection_seconds < (1u64 << 63),
        "Invalid report collection timestamp"
    );
    ensure!(
        !input.device_id_hex.is_empty() && input.device_id_hex.len() <= 64,
        "Invalid report device_id_hex"
    );
    for (name, val) in [
        ("os_version", input.os_version.as_str()),
        ("os_build", input.os_build.as_str()),
        ("hw_model", input.hw_model.as_str()),
        ("hw_machine", input.hw_machine.as_str()),
        ("host_name", input.host_name.as_str()),
        ("language", input.language.as_str()),
        ("country", input.country.as_str()),
        ("bundle_id", input.bundle_id.as_str()),
        ("bundle_name", input.bundle_name.as_str()),
        ("bundle_version", input.bundle_version.as_str()),
        ("app_support_path", input.app_support_path.as_str()),
        ("ethernet_mac", input.ethernet_mac.as_str()),
        ("kernel_sysname", input.kernel_sysname.as_str()),
        ("kernel_nodename", input.kernel_nodename.as_str()),
        ("kernel_release", input.kernel_release.as_str()),
        ("kernel_version", input.kernel_version.as_str()),
        ("kernel_machine", input.kernel_machine.as_str()),
    ] {
        check_field_budget(name, val)?;
    }

    let tv_sec = input.collection_seconds;
    let tv_sec_u32 = tv_sec as u32;
    let tv_usec = if input.collection_micros == 0 {
        1
    } else {
        input.collection_micros.min(999_999)
    };

    let mask8 = (7u32.wrapping_sub(19u32.wrapping_mul(tv_sec_u32)) & 0xff) as u8;
    let key32 = report_key32(tv_sec_u32);

    let s = tv_usec % 32;
    let sec_i64 = tv_sec as i64;
    let rot = if s == 0 {
        sec_i64 as u32
    } else {
        ((sec_i64 << s) | (sec_i64 >> (32 - s))) as u32
    };
    let field_70 = ((tv_usec ^ rot) & 0xffff_fc3f) | 0x40;
    let field_72 = 426_787u32.wrapping_mul(tv_usec).wrapping_add(17);

    let dev_crc = crc32_ieee(input.device_id_hex.as_bytes());
    let first_install = if input.first_install_time == 0 {
        tv_sec
    } else {
        input.first_install_time
    };
    let boot_usec = input.boot_time_sec.saturating_mul(1_000_000);

    let body = p::message(&[
        p::bytes(
            111,
            &enc_bytes_v2(input.kernel_release.as_bytes(), key32, 0x318b_c072),
        ),
        p::uint(1, 1),
        p::uint(2, tv_sec),
        p::uint(3, spread_even_bits(u32::from(mask8))),
        p::bytes(
            112,
            &enc_bytes_v2(input.kernel_version.as_bytes(), key32, 0x3b69_6b8d),
        ),
        p::bytes(
            113,
            &enc_bytes_v2(input.kernel_machine.as_bytes(), key32, 0x5547_38e7),
        ),
        p::uint(70, u64::from(field_70)),
        p::uint(71, u64::from(tv_usec)),
        p::uint(72, u64::from(field_72)),
        p::bytes(123, b""),
        p::bytes(124, b""),
        p::bytes(11, &xor_mask8(b"no", mask8)),
        p::bytes(12, &xor_mask8(b"no", mask8)),
        p::bytes(13, &xor_mask8(input.os_version.as_bytes(), mask8)),
        p::bytes(14, &xor_mask8(input.hw_model.as_bytes(), mask8)),
        p::uint(15, spread_even_bits(input.hw_ncpu)),
        p::bytes(16, b""),
        p::bytes(17, b""),
        p::bytes(18, b""),
        p::uint(19, 0),
        p::uint(134, enc_u64_v2(key32, 0xd22b_a23d, 0x48ae_88f7)),
        p::uint(21, 4),
        p::bytes(22, &xor_mask8(input.bundle_id.as_bytes(), mask8)),
        p::bytes(23, &xor_mask8(input.hw_machine.as_bytes(), mask8)),
        p::bytes(24, &xor_mask8(input.host_name.as_bytes(), mask8)),
        p::uint(25, 0),
        p::uint(26, 0),
        p::uint(27, 0),
        p::uint(28, 4),
        p::bytes(29, &xor_mask8(input.language.as_bytes(), mask8)),
        p::bytes(30, &xor_mask8(input.country.as_bytes(), mask8)),
        p::uint(31, 4),
        p::bytes(32, &xor_mask8(input.app_support_path.as_bytes(), mask8)),
        p::uint(33, 0),
        p::uint(34, 1),
        p::bytes(35, b""),
        p::bytes(36, b""),
        p::bytes(37, &xor_mask8(input.ethernet_mac.as_bytes(), mask8)),
        p::bytes(38, b""),
        p::bytes(39, b""),
        p::bytes(40, &xor_mask8(input.bundle_name.as_bytes(), mask8)),
        p::bytes(85, b""),
        p::uint(86, 0),
        p::bytes(43, b""),
        p::bytes(44, b""),
        p::bytes(
            87,
            &enc_bytes_v2(input.bundle_version.as_bytes(), key32, 0xd526_377c),
        ),
        p::uint(90, enc_u64_v2(key32, 0x75a9_f3f8, 0xd6a7_cfe9)),
        p::bytes(47, b""),
        p::uint(96, enc_u64_v2(key32, 0xa0da_c236, 0x836b_08da)),
        p::uint(97, enc_u64_v2(key32, 0x6c96_4322, 0xb259_0c89)),
        p::uint(50, 0),
        p::bytes(51, b""),
        p::uint(52, 0x5555_5555_5555_5555),
        p::uint(53, first_install),
        p::uint(54, boot_usec),
        p::uint(55, 0),
        p::uint(56, 0x5555_5555_5555_5555),
        p::uint(57, 1),
        p::bytes(58, &xor_mask8(input.device_id_hex.as_bytes(), mask8)),
        p::uint(59, spread_even_bits(dev_crc)),
        p::uint(120, enc_u64_v2(key32, 0x3b32_802a, 0xecca_00a8)),
        p::bytes(
            108,
            &enc_bytes_v2(input.os_build.as_bytes(), key32, 0x5547_38e7),
        ),
        p::bytes(
            109,
            &enc_bytes_v2(input.kernel_sysname.as_bytes(), key32, 0xec1b_9627),
        ),
        p::bytes(
            110,
            &enc_bytes_v2(input.kernel_nodename.as_bytes(), key32, 0x562e_8bdc),
        ),
    ])?;
    ensure!(
        !body.is_empty() && body.len() <= MAX_REPORT_BODY_BYTES,
        "Moments platform report body size out of bounds"
    );
    Ok(body)
}

/// Encode the uncompressed 3-field CRC wrapper around an encoded collector body.
pub fn encode_moment_platform_report_wrapper(
    body: &[u8],
    collection_seconds: u64,
) -> Result<Vec<u8>> {
    ensure!(
        !body.is_empty() && body.len() <= MAX_REPORT_BODY_BYTES,
        "report collector body budget"
    );
    let crc = crc32_ieee(body);
    p::message(&[
        p::uint(1, u64::from(crc)),
        p::uint(2, u64::from(collection_seconds as u32)),
        p::bytes(3, body),
    ])
}

/// Build the complete `wc_report` outer protobuf envelope ready for `WCExtInfo.field 3`.
pub fn build_moment_platform_report(
    input: &MomentPlatformReportInput,
    key: &MomentPlatformReportKey,
) -> Result<Vec<u8>> {
    let body = encode_moment_platform_report_body(input)?;
    let wrapper = encode_moment_platform_report_wrapper(&body, input.collection_seconds)?;
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&wrapper)?;
    let compressed = encoder.finish()?;
    let cipher = aes_128_cbc_encrypt(&key.aes_key, &key.aes_iv, &compressed)?;
    let outer = p::message(&[
        p::bytes(1, &key.key_id),
        p::uint(2, 38),
        p::bytes(3, &cipher),
        p::uint(4, input.collection_seconds),
        p::uint(5, 5),
        p::uint(6, 0),
    ])?;
    ensure!(
        !outer.is_empty() && outer.len() <= MAX_REPORT_OUTER_BYTES,
        "Moments platform report outer envelope too large"
    );
    Ok(outer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moment_platform_report_matches_verified_collector_vector() {
        let input = MomentPlatformReportInput {
            collection_seconds: 1_700_000_000,
            collection_micros: 123_456,
            device_id_hex: "0102030405060708090a0b0c0d0e0f10".into(),
            os_version: "14.2.1".into(),
            os_build: "23C71".into(),
            hw_model: "SyntheticMac1,1".into(),
            hw_machine: "arm64".into(),
            hw_ncpu: 8,
            host_name: "SyntheticHost".into(),
            language: "zh".into(),
            country: "CN".into(),
            bundle_id: "com.tencent.xinWeChat".into(),
            bundle_name: "WeChat".into(),
            bundle_version: "4.2.1".into(),
            app_support_path: "/Synthetic/Home/Library/Application Support".into(),
            ethernet_mac: "02:00:00:00:00:01".into(),
            first_install_time: 1_700_000_000,
            boot_time_sec: 1_699_900_000,
            kernel_sysname: "Darwin".into(),
            kernel_nodename: "SyntheticHost.local".into(),
            kernel_release: "23.2.0".into(),
            kernel_version: "Darwin Kernel Version 23.2.0: Synthetic ARM64".into(),
            kernel_machine: "arm64".into(),
        };

        let body = encode_moment_platform_report_body(&input).unwrap();
        assert_eq!(body.len(), 532);
        assert_eq!(crc32_ieee(&body), 0x1aeb_1cb4);

        let wrapper =
            encode_moment_platform_report_wrapper(&body, input.collection_seconds).unwrap();
        assert_eq!(wrapper.len(), 547);

        let outer =
            build_moment_platform_report(&input, &MomentPlatformReportKey::default_v3()).unwrap();
        assert_eq!(outer.len(), 553);

        let fields = p::decode(&outer).unwrap();
        assert_eq!(p::data(&fields, 1).unwrap(), b"00000003");
        assert_eq!(p::scalar(&fields, 2).unwrap(), 38);
        let cipher = p::data(&fields, 3).unwrap();
        assert_eq!(cipher.len(), 528);
        assert_eq!(
            &cipher[..16],
            hex::decode("e2911f68cea73d32a325b983504904a5")
                .unwrap()
                .as_slice()
        );
        assert_eq!(p::scalar(&fields, 4).unwrap(), 1_700_000_000);
        assert_eq!(p::scalar(&fields, 5).unwrap(), 5);
        assert_eq!(p::scalar(&fields, 6).unwrap(), 0);
    }

    #[test]
    fn moment_platform_report_rejects_zero_or_oversized_inputs() {
        let mut input = MomentPlatformReportInput {
            collection_seconds: 0,
            collection_micros: 0,
            device_id_hex: "0102030405060708090a0b0c0d0e0f10".into(),
            os_version: "18.0".into(),
            os_build: "22A00".into(),
            hw_model: "iPhone19,7".into(),
            hw_machine: "arm64".into(),
            hw_ncpu: 6,
            host_name: "host".into(),
            language: "zh".into(),
            country: "CN".into(),
            bundle_id: "dev.agentwechat.xiaomei".into(),
            bundle_name: "LiteTalk".into(),
            bundle_version: "0.1.0".into(),
            app_support_path: "/var/mobile/AppSupport".into(),
            ethernet_mac: String::new(),
            first_install_time: 1_700_000_000,
            boot_time_sec: 1_699_900_000,
            kernel_sysname: "Darwin".into(),
            kernel_nodename: "host".into(),
            kernel_release: "24.0.0".into(),
            kernel_version: "Darwin Kernel".into(),
            kernel_machine: "arm64".into(),
        };
        assert!(encode_moment_platform_report_body(&input).is_err());

        input.collection_seconds = 1_700_000_000;
        assert!(
            build_moment_platform_report(&input, &MomentPlatformReportKey::default_v3()).is_ok()
        );

        input.device_id_hex.clear();
        assert!(encode_moment_platform_report_body(&input).is_err());
    }
}
