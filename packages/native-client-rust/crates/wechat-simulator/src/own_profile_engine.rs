//! Synthetic personal profile state for the local simulator (`getprofile`,
//! self-profile oplogs, own avatar upload, own Moments cover upload/download,
//! and own QR code read/reset).
use anyhow::Result;
use image::{codecs::jpeg::JpegEncoder, Rgb, RgbImage};
use rusqlite::{params, Connection, OptionalExtension};
use wechat_protocol::{
    own_profile::{OwnProfileGender, OwnProfileOplog, OwnQrCodeStyle, UploadedAvatar},
    protobuf as p,
};

struct StoredOwnProfile {
    username: String,
    nickname: String,
    alias: String,
    sex: u32,
    country: String,
    province: String,
    city: String,
    signature: String,
    pat_suffix: String,
    pat_suffix_version: u32,
    avatar_rev: u32,
    avatar_bytes: Vec<u8>,
    cover_rev: u32,
    cover_object_id: u64,
    cover_bytes: Vec<u8>,
    qr_counter: u32,
}

pub(super) fn create(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS own_profiles(
            account TEXT PRIMARY KEY,
            nickname TEXT NOT NULL,
            alias TEXT NOT NULL,
            sex INTEGER NOT NULL,
            country TEXT NOT NULL,
            province TEXT NOT NULL,
            city TEXT NOT NULL,
            signature TEXT NOT NULL,
            pat_suffix TEXT NOT NULL,
            pat_suffix_version INTEGER NOT NULL,
            avatar_rev INTEGER NOT NULL,
            avatar_bytes BLOB NOT NULL,
            cover_rev INTEGER NOT NULL,
            cover_object_id INTEGER NOT NULL,
            cover_bytes BLOB NOT NULL,
            qr_counter INTEGER NOT NULL
        );",
    )?;
    Ok(())
}

fn default_avatar_jpeg() -> Vec<u8> {
    let img = RgbImage::from_fn(192, 192, |x, y| {
        let dx = x as f32 - 96.0;
        let dy = y as f32 - 96.0;
        let d = (dx * dx + dy * dy).sqrt() / 136.0;
        let r = (24.0 + 30.0 * (1.0 - d).max(0.0)) as u8;
        let g = (118.0 + 62.0 * (1.0 - d).max(0.0)) as u8;
        let b = (112.0 + 48.0 * (1.0 - d).max(0.0)) as u8;
        Rgb([r, g, b])
    });
    let mut out = Vec::new();
    let _ = JpegEncoder::new_with_quality(&mut out, 88).encode_image(&img);
    out
}

fn default_cover_jpeg() -> Vec<u8> {
    let img = RgbImage::from_fn(720, 420, |x, y| {
        let fx = x as f32 / 720.0;
        let fy = y as f32 / 420.0;
        let r = (28.0 + 44.0 * fx + 20.0 * (1.0 - fy)) as u8;
        let g = (52.0 + 78.0 * (1.0 - fy) + 18.0 * fx) as u8;
        let b = (76.0 + 64.0 * (1.0 - fy)) as u8;
        Rgb([r, g, b])
    });
    let mut out = Vec::new();
    let _ = JpegEncoder::new_with_quality(&mut out, 85).encode_image(&img);
    out
}

fn ensure_row(db: &Connection, account: &str) -> Result<StoredOwnProfile> {
    let username = super::own(account);
    if let Some(row) = db
        .query_row(
            "SELECT nickname,alias,sex,country,province,city,signature,pat_suffix,
                    pat_suffix_version,avatar_rev,avatar_bytes,cover_rev,cover_object_id,
                    cover_bytes,qr_counter
             FROM own_profiles WHERE account=?1",
            [account],
            |r| {
                Ok(StoredOwnProfile {
                    username: username.clone(),
                    nickname: r.get(0)?,
                    alias: r.get(1)?,
                    sex: r.get::<_, i64>(2)? as u32,
                    country: r.get(3)?,
                    province: r.get(4)?,
                    city: r.get(5)?,
                    signature: r.get(6)?,
                    pat_suffix: r.get(7)?,
                    pat_suffix_version: r.get::<_, i64>(8)? as u32,
                    avatar_rev: r.get::<_, i64>(9)? as u32,
                    avatar_bytes: r.get(10)?,
                    cover_rev: r.get::<_, i64>(11)? as u32,
                    cover_object_id: r.get::<_, i64>(12)? as u64,
                    cover_bytes: r.get(13)?,
                    qr_counter: r.get::<_, i64>(14)? as u32,
                })
            },
        )
        .optional()?
    {
        return Ok(row);
    }
    let avatar = default_avatar_jpeg();
    let cover = default_cover_jpeg();
    db.execute(
        "INSERT INTO own_profiles(
            account,nickname,alias,sex,country,province,city,signature,pat_suffix,
            pat_suffix_version,avatar_rev,avatar_bytes,cover_rev,cover_object_id,
            cover_bytes,qr_counter
         ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
        params![
            account,
            "Alex Morgan",
            "alex_morgan",
            1i64,
            "US",
            "California",
            "San Francisco",
            "Building calm tools for daily chats",
            "coffee cup",
            1i64,
            1i64,
            avatar,
            1i64,
            100_001i64,
            cover,
            1i64,
        ],
    )?;
    ensure_row(db, account)
}

fn sk(value: &str) -> Vec<u8> {
    p::bytes(1, value.as_bytes())
}

pub(super) fn get_profile_raw(db: &Connection, account: &str) -> Result<Vec<u8>> {
    let row = ensure_row(db, account)?;
    let big_url = format!(
        "agentwechat-simulator://avatar/{}?rev={}",
        row.username, row.avatar_rev
    );
    let small_url = format!(
        "agentwechat-simulator://avatar/{}?size=132&rev={}",
        row.username, row.avatar_rev
    );
    let cover_url = if row.cover_bytes.is_empty() {
        String::new()
    } else {
        format!(
            "agentwechat-simulator://cover/{}?rev={}",
            row.username, row.cover_rev
        )
    };
    let ui = p::message(&[
        p::bytes(2, &sk(&row.username)),
        p::bytes(3, &sk(&row.nickname)),
        p::uint(10, u64::from(row.sex)),
        p::bytes(11, row.province.as_bytes()),
        p::bytes(12, row.city.as_bytes()),
        p::bytes(13, row.signature.as_bytes()),
        p::uint(14, 1),
        p::bytes(27, row.alias.as_bytes()),
        p::bytes(38, row.country.as_bytes()),
    ])?;
    let sns = p::message(&[
        p::uint(1, 1),
        p::bytes(2, cover_url.as_bytes()),
        p::uint(3, row.cover_object_id),
        p::uint(4, 128),
        p::uint(5, 0),
    ])?;
    let ext = p::message(&[
        p::bytes(1, &sns),
        p::bytes(9, big_url.as_bytes()),
        p::bytes(10, small_url.as_bytes()),
        p::bytes(38, row.pat_suffix.as_bytes()),
        p::uint(39, u64::from(row.pat_suffix_version)),
    ])?;
    p::message(&[
        p::bytes(1, &p::int32(1, 0)),
        p::bytes(2, &ui),
        p::bytes(3, &ext),
    ])
}

pub(super) fn apply_oplogs_raw(
    db: &Connection,
    account: &str,
    ops: &[OwnProfileOplog],
) -> Result<Vec<u8>> {
    let mut row = ensure_row(db, account)?;
    for op in ops {
        match op {
            OwnProfileOplog::Nickname(value) => row.nickname = value.clone(),
            OwnProfileOplog::Signature(value) => row.signature = value.clone(),
            OwnProfileOplog::PatSuffix(value) => {
                row.pat_suffix = value.clone();
                row.pat_suffix_version += 1;
            }
            OwnProfileOplog::PersonCard {
                gender,
                country,
                province,
                city,
                signature,
                ..
            } => {
                // Mirror real WeChat server behavior: sex=0 does not clear an already-set sex.
                if *gender != OwnProfileGender::Unspecified || row.sex == 0 {
                    row.sex = gender.as_wire();
                }
                row.country = country.clone();
                row.province = province.clone();
                row.city = city.clone();
                row.signature = signature.clone();
            }
            _ => {}
        }
    }
    db.execute(
        "UPDATE own_profiles SET nickname=?2,sex=?3,country=?4,province=?5,city=?6,
         signature=?7,pat_suffix=?8,pat_suffix_version=?9 WHERE account=?1",
        params![
            account,
            row.nickname,
            i64::from(row.sex),
            row.country,
            row.province,
            row.city,
            row.signature,
            row.pat_suffix,
            i64::from(row.pat_suffix_version),
        ],
    )?;
    let ret = p::message(&[
        p::uint(1, ops.len() as u64),
        p::bytes(2, &vec![0u8; ops.len()]),
    ])?;
    p::message(&[p::uint(1, 0), p::bytes(2, &ret)])
}

pub(super) fn upload_avatar(
    db: &Connection,
    account: &str,
    jpeg_bytes: &[u8],
) -> Result<UploadedAvatar> {
    let mut row = ensure_row(db, account)?;
    row.avatar_rev += 1;
    db.execute(
        "UPDATE own_profiles SET avatar_rev=?2,avatar_bytes=?3 WHERE account=?1",
        params![account, i64::from(row.avatar_rev), jpeg_bytes],
    )?;
    let md5 = wechat_protocol::crypto::md5(jpeg_bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let len = u32::try_from(jpeg_bytes.len())?;
    Ok(UploadedAvatar::new(
        len,
        len,
        md5,
        format!(
            "agentwechat-simulator://avatar/{}?rev={}",
            row.username, row.avatar_rev
        ),
        format!(
            "agentwechat-simulator://avatar/{}?size=132&rev={}",
            row.username, row.avatar_rev
        ),
    ))
}

pub(super) fn avatar_bytes_if_own(
    db: &Connection,
    account: &str,
    username: &str,
) -> Result<Option<Vec<u8>>> {
    if username != super::own(account) {
        return Ok(None);
    }
    let row = ensure_row(db, account)?;
    Ok((!row.avatar_bytes.is_empty()).then_some(row.avatar_bytes))
}

pub(super) fn qr_code_raw(
    db: &Connection,
    account: &str,
    style: OwnQrCodeStyle,
    reset: bool,
) -> Result<Vec<u8>> {
    let mut row = ensure_row(db, account)?;
    if reset {
        row.qr_counter += 1;
        db.execute(
            "UPDATE own_profiles SET qr_counter=?2 WHERE account=?1",
            params![account, i64::from(row.qr_counter)],
        )?;
    }
    let url = format!(
        "https://u.wechat.com/sim-{}-{}",
        row.username, row.qr_counter
    );
    p::message(&[
        p::bytes(1, &p::int32(1, 0)),
        p::uint(5, u64::from(style.as_wire())),
        p::bytes(9, url.as_bytes()),
    ])
}

pub(super) fn download_cover(db: &Connection, account: &str) -> Result<Vec<u8>> {
    let row = ensure_row(db, account)?;
    if row.cover_bytes.is_empty() {
        anyhow::bail!(wechat_error::codes::OWN_COVER_NOT_SET);
    }
    Ok(row.cover_bytes)
}

pub(super) fn upload_cover(db: &Connection, account: &str, bytes: &[u8]) -> Result<u64> {
    let mut row = ensure_row(db, account)?;
    row.cover_rev += 1;
    row.cover_object_id = 100_000 + u64::from(row.cover_rev);
    db.execute(
        "UPDATE own_profiles SET cover_rev=?2,cover_object_id=?3,cover_bytes=?4 WHERE account=?1",
        params![
            account,
            i64::from(row.cover_rev),
            row.cover_object_id as i64,
            bytes
        ],
    )?;
    Ok(row.cover_object_id)
}
