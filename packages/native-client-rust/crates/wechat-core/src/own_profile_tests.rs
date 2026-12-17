use super::*;
use crate::own_profile_types::{md5_hex, short_hash};
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Mutex,
};
use wechat_profile::OwnProfileProjection;
use wechat_protocol::{
    own_profile::{OwnProfile, OwnProfileOplog, OwnQrCodeStyle as ProtoQrStyle, UploadedAvatar},
    protobuf as p, AccountState,
};
use wechat_store::Store;

type DownloadAvatarHook = Box<dyn Fn(&str) + Send>;
type UploadAvatarHook = Box<dyn Fn() + Send>;

struct FakeOwnProfileUpstream {
    profile: Mutex<OwnProfile>,
    avatar_bytes: Mutex<Vec<u8>>,
    uploaded_avatar_bytes: Mutex<Vec<u8>>,
    upload_attempts: Mutex<Vec<Vec<u8>>>,
    upload_reject_codes: Mutex<std::collections::VecDeque<i32>>,
    cover_bytes: Mutex<Option<Vec<u8>>>,
    download_cover_calls: AtomicUsize,
    qr_counter: Mutex<u32>,
    qr_wire_styles: Mutex<Vec<u32>>,
    last_ops: Mutex<Vec<OwnProfileOplog>>,
    get_profile_calls: AtomicUsize,
    fail_next_get_profile: AtomicBool,
    fail_next_download_avatar: AtomicBool,
    lag_cover_on_upload: AtomicBool,
    last_downloaded_avatar_url: Mutex<Option<String>>,
    echo_raw_avatar_on_upload: AtomicBool,
    omit_big_url_in_upload_reply: AtomicBool,
    avatar_by_url: Mutex<std::collections::HashMap<String, Result<Vec<u8>, String>>>,
    on_download_avatar: Mutex<Option<DownloadAvatarHook>>,
    on_upload_avatar: Mutex<Option<UploadAvatarHook>>,
    on_get_profile: Mutex<Option<UploadAvatarHook>>,
}

impl FakeOwnProfileUpstream {
    fn new() -> Self {
        let mut profile = OwnProfile::default();
        profile.username = "wxid_self".into();
        profile.nickname = "Alex".into();
        profile.alias = "alex_id".into();
        profile.gender = ProtoGender::Male;
        profile.country = "US".into();
        profile.province = "California".into();
        profile.city = "San Francisco".into();
        profile.signature = "Old bio".into();
        profile.personal_card = 1;
        profile.big_head_img_url = "https://wx.qlogo.cn/init/0".into();
        profile.small_head_img_url = "https://wx.qlogo.cn/init/132".into();
        profile.pat_suffix = "hat".into();
        profile.pat_suffix_version = 1;
        Self {
            profile: Mutex::new(profile),
            avatar_bytes: Mutex::new(make_png(16, 16)),
            uploaded_avatar_bytes: Mutex::new(Vec::new()),
            upload_attempts: Mutex::new(Vec::new()),
            upload_reject_codes: Mutex::new(std::collections::VecDeque::new()),
            cover_bytes: Mutex::new(None),
            download_cover_calls: AtomicUsize::new(0),
            qr_counter: Mutex::new(1),
            qr_wire_styles: Mutex::new(Vec::new()),
            last_ops: Mutex::new(Vec::new()),
            get_profile_calls: AtomicUsize::new(0),
            fail_next_get_profile: AtomicBool::new(false),
            fail_next_download_avatar: AtomicBool::new(false),
            lag_cover_on_upload: AtomicBool::new(false),
            last_downloaded_avatar_url: Mutex::new(None),
            echo_raw_avatar_on_upload: AtomicBool::new(false),
            omit_big_url_in_upload_reply: AtomicBool::new(false),
            avatar_by_url: Mutex::new(std::collections::HashMap::new()),
            on_download_avatar: Mutex::new(None),
            on_upload_avatar: Mutex::new(None),
            on_get_profile: Mutex::new(None),
        }
    }
}

fn make_png(w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, h, |x, y| {
        image::Rgb([(x & 0xff) as u8, (y & 0xff) as u8, 200])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

fn make_server_jpeg(w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, h, |x, y| {
        image::Rgb([200, (x & 0xff) as u8, (y & 0xff) as u8])
    });
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85)
        .encode_image(&img)
        .unwrap();
    out
}

fn encode_profile(profile: &OwnProfile) -> Vec<u8> {
    let sk = |s: &str| p::bytes(1, s.as_bytes());
    let ui = p::message(&[
        p::bytes(2, &sk(&profile.username)),
        p::bytes(3, &sk(&profile.nickname)),
        p::uint(10, u64::from(profile.gender.as_wire())),
        p::bytes(11, profile.province.as_bytes()),
        p::bytes(12, profile.city.as_bytes()),
        p::bytes(13, profile.signature.as_bytes()),
        p::uint(14, u64::from(profile.personal_card)),
        p::bytes(27, profile.alias.as_bytes()),
        p::bytes(38, profile.country.as_bytes()),
    ])
    .unwrap();
    let sns = p::message(&[
        p::uint(1, u64::from(profile.moments.sns_flag)),
        p::bytes(2, profile.moments.sns_bg_img_id.as_bytes()),
        p::uint(3, profile.moments.sns_bg_object_id),
        p::uint(4, u64::from(profile.moments.sns_flag_ex)),
        p::uint(5, u64::from(profile.moments.sns_privacy_recent)),
    ])
    .unwrap();
    let ext = p::message(&[
        p::bytes(1, &sns),
        p::bytes(9, profile.big_head_img_url.as_bytes()),
        p::bytes(10, profile.small_head_img_url.as_bytes()),
        p::bytes(38, profile.pat_suffix.as_bytes()),
        p::uint(39, u64::from(profile.pat_suffix_version)),
    ])
    .unwrap();
    p::message(&[
        p::bytes(1, &p::int32(1, 0)),
        p::bytes(2, &ui),
        p::bytes(3, &ext),
    ])
    .unwrap()
}

impl crate::upstream::Upstream for FakeOwnProfileUpstream {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }

    fn own_profile_raw(&self, _: &mut AccountState) -> Result<Vec<u8>> {
        self.get_profile_calls.fetch_add(1, Ordering::SeqCst);
        if let Some(hook) = self.on_get_profile.lock().unwrap().take() {
            hook();
        }
        if self.fail_next_get_profile.swap(false, Ordering::SeqCst) {
            anyhow::bail!("simulated getprofile network timeout");
        }
        let profile = self.profile.lock().unwrap();
        Ok(encode_profile(&profile))
    }

    fn own_profile_oplog_raw(
        &self,
        _: &mut AccountState,
        ops: &[OwnProfileOplog],
    ) -> Result<Vec<u8>> {
        *self.last_ops.lock().unwrap() = ops.to_vec();
        let mut profile = self.profile.lock().unwrap();
        for op in ops {
            match op {
                OwnProfileOplog::Nickname(v) => profile.nickname = v.clone(),
                OwnProfileOplog::Signature(v) => profile.signature = v.clone(),
                OwnProfileOplog::PatSuffix(v) => {
                    profile.pat_suffix = v.clone();
                    profile.pat_suffix_version += 1;
                }
                OwnProfileOplog::PersonCard {
                    gender,
                    country,
                    province,
                    city,
                    signature,
                    personal_card,
                } => {
                    profile.gender = *gender;
                    profile.country = country.clone();
                    profile.province = province.clone();
                    profile.city = city.clone();
                    profile.signature = signature.clone();
                    profile.personal_card = *personal_card;
                }
                _ => {}
            }
        }
        let ret = p::message(&[
            p::uint(1, ops.len() as u64),
            p::bytes(2, &vec![0u8; ops.len()]),
        ])?;
        p::message(&[p::uint(1, 0), p::bytes(2, &ret)])
    }

    fn upload_own_avatar(
        &self,
        _: &mut AccountState,
        image_bytes: &[u8],
    ) -> Result<UploadedAvatar> {
        *self.uploaded_avatar_bytes.lock().unwrap() = image_bytes.to_vec();
        self.upload_attempts
            .lock()
            .unwrap()
            .push(image_bytes.to_vec());
        if let Some(hook) = self.on_upload_avatar.lock().unwrap().take() {
            hook();
        }
        if let Some(code) = self.upload_reject_codes.lock().unwrap().pop_front() {
            return Err(wechat_protocol::ServiceRejected::new(
                wechat_protocol::Service::UploadAvatar,
                code,
            )
            .into());
        }
        // Simulate WeChat re-encoding uploaded avatars as JPEG on readback unless overridden.
        let served = if self.echo_raw_avatar_on_upload.load(Ordering::SeqCst) {
            image_bytes.to_vec()
        } else {
            make_server_jpeg(32, 32)
        };
        *self.avatar_bytes.lock().unwrap() = served;
        let mut profile = self.profile.lock().unwrap();
        profile.big_head_img_url = "https://wx.qlogo.cn/updated/0".into();
        profile.small_head_img_url = "https://wx.qlogo.cn/updated/132".into();
        let big_reply = if self.omit_big_url_in_upload_reply.load(Ordering::SeqCst) {
            String::new()
        } else {
            profile.big_head_img_url.clone()
        };
        Ok(UploadedAvatar::new(
            image_bytes.len() as u32,
            image_bytes.len() as u32,
            md5_hex(image_bytes),
            big_reply,
            profile.small_head_img_url.clone(),
        ))
    }

    fn download_avatar(&self, _: &mut AccountState, url: &str) -> Result<Vec<u8>> {
        *self.last_downloaded_avatar_url.lock().unwrap() = Some(url.to_owned());
        if let Some(hook) = self.on_download_avatar.lock().unwrap().take() {
            hook(url);
        }
        if let Some(override_result) = self.avatar_by_url.lock().unwrap().get(url).cloned() {
            return override_result.map_err(|msg| anyhow::anyhow!("{msg}"));
        }
        if self.fail_next_download_avatar.swap(false, Ordering::SeqCst) {
            anyhow::bail!("simulated avatar CDN timeout");
        }
        Ok(self.avatar_bytes.lock().unwrap().clone())
    }

    fn own_qr_code_raw(
        &self,
        _: &mut AccountState,
        style: ProtoQrStyle,
        reset: bool,
        _: Option<&str>,
    ) -> Result<Vec<u8>> {
        self.qr_wire_styles.lock().unwrap().push(style.as_wire());
        let mut count = self.qr_counter.lock().unwrap();
        if reset {
            *count += 1;
        }
        let url = format!("https://u.wechat.com/synthetic-{}", *count);
        p::message(&[
            p::bytes(1, &p::int32(1, 0)),
            p::uint(5, u64::from(style.as_wire())),
            p::bytes(9, url.as_bytes()),
        ])
    }

    fn download_own_cover(&self, _: &mut AccountState, _: &str) -> Result<Vec<u8>> {
        self.download_cover_calls.fetch_add(1, Ordering::SeqCst);
        self.cover_bytes
            .lock()
            .unwrap()
            .clone()
            .context(codes::OWN_COVER_NOT_SET)
    }

    fn upload_own_cover(
        &self,
        _: &mut AccountState,
        prepared: &wechat_media::PreparedMomentsCover,
        _: i32,
    ) -> Result<u64> {
        *self.cover_bytes.lock().unwrap() = Some(prepared.thumb.bytes.clone());
        let mut profile = self.profile.lock().unwrap();
        let next_id = if profile.moments.sns_bg_object_id == 0 {
            4242
        } else {
            profile.moments.sns_bg_object_id + 1
        };
        if !self.lag_cover_on_upload.load(Ordering::SeqCst) {
            profile.moments.sns_bg_img_id = format!("https://mmsns.c2c.wechat.com/cover/{next_id}");
            profile.moments.sns_bg_object_id = next_id;
        }
        Ok(next_id)
    }
}

fn fixture(upstream: Arc<FakeOwnProfileUpstream>) -> (tempfile::TempDir, Arc<Core>) {
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::with_upstream(store.clone(), None, upstream).unwrap();
    let mut login = crate::runtime::tests::state();
    login.device.device_id = vec![b'A'; 16];
    login.own_username = "wxid_self".into();
    login.uin = 10001;
    login.cookie = vec![1; 15];
    login.auto_auth_key = p::message(&[
        p::bytes(1, &p::buffer(b"synthetic-a")),
        p::bytes(2, &p::buffer(b"synthetic-b")),
    ])
    .unwrap();
    login.key_info = vec![4; 180];
    login.database_password = vec![42; 32];
    core.test_managed_profile("one", &login).unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    (temporary, core)
}

#[tokio::test(flavor = "multi_thread")]
async fn full_personal_profile_roundtrip_updates_profile_avatar_cover_and_qr() {
    let fake = Arc::new(FakeOwnProfileUpstream::new());
    let (_temp, core) = fixture(fake.clone());

    let initial = core.own_profile("one", true).await.unwrap();
    assert_eq!(initial.nickname, "Alex");
    assert_eq!(initial.alias.as_deref(), Some("alex_id"));
    assert_eq!(initial.gender, OwnProfileGender::Male);
    assert!(!initial.cover.available);

    // Clearing gender once set is rejected locally before sending an oplog.
    let clear_err = core
        .update_own_profile(
            "one",
            OwnProfilePatchInput {
                gender: Some(OwnProfileGender::Unspecified),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(codes::GENDER_CANNOT_BE_CLEARED.is(&clear_err));

    // Mutate nickname, gender, region, signature, and pat suffix together.
    let updated = core
        .update_own_profile(
            "one",
            OwnProfilePatchInput {
                nickname: Some("Alex Updated".into()),
                gender: Some(OwnProfileGender::Female),
                region: Some(OwnProfileRegion {
                    country: "US".into(),
                    province: "Washington".into(),
                    city: "Seattle".into(),
                }),
                signature: Some("New bio".into()),
                pat_suffix: Some("coffee".into()),
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.nickname, "Alex Updated");
    assert_eq!(updated.gender, OwnProfileGender::Female);
    assert_eq!(updated.region.city, "Seattle");
    assert_eq!(updated.signature, "New bio");
    assert_eq!(updated.pat_suffix, "coffee");

    // Upload own PNG avatar: CGI 157 receives PNG bytes, and head_image.db projects
    // the server-returned JPEG fetched from the uploaded URL.
    let after_avatar = core
        .update_own_avatar("one", make_png(32, 32))
        .await
        .unwrap();
    assert!(after_avatar.avatar_available);
    assert!(fake
        .uploaded_avatar_bytes
        .lock()
        .unwrap()
        .starts_with(b"\x89PNG"));
    assert_eq!(
        fake.last_downloaded_avatar_url.lock().unwrap().as_deref(),
        Some("https://wx.qlogo.cn/updated/0")
    );
    let avatar = core.own_avatar("one").await.unwrap();
    assert!(avatar.bytes.starts_with(&[0xff, 0xd8, 0xff]));
    assert_eq!(avatar.bytes, fake.avatar_bytes.lock().unwrap().clone());

    // Upload Moments cover and read it back.
    assert!(codes::OWN_COVER_NOT_SET.is(&core.own_cover("one").await.unwrap_err()));
    let after_cover = core
        .update_own_cover("one", make_png(64, 48), Some(0.15))
        .await
        .unwrap();
    assert!(after_cover.cover.available);
    assert_eq!(after_cover.cover.object_id.as_deref(), Some("4242"));
    assert_eq!(after_cover.cover.offset, 1500);
    let cover = core.own_cover("one").await.unwrap();
    assert!(cover.bytes.starts_with(&[0xff, 0xd8, 0xff]));

    // Own QR code read & reset rotate the URL.
    let qr1 = core
        .own_qr_code("one", OwnQrCodeStyle::Classic, false)
        .await
        .unwrap();
    let qr2 = core
        .own_qr_code("one", OwnQrCodeStyle::Classic, true)
        .await
        .unwrap();
    assert_ne!(qr1.url, qr2.url);
    assert!(qr2.bytes.starts_with(b"\x89PNG"));
}

#[tokio::test(flavor = "multi_thread")]
async fn cached_profile_read_avoids_network_and_remote_avatar_url_change_invalidates_cache() {
    let fake = Arc::new(FakeOwnProfileUpstream::new());
    let (_temp, core) = fixture(fake.clone());

    let first = core.own_profile("one", true).await.unwrap();
    assert_eq!(fake.get_profile_calls.load(Ordering::SeqCst), 1);

    // Cached read uses contact.db + own-profile-ext without calling upstream.
    fake.profile.lock().unwrap().nickname = "Changed On Phone".into();
    let cached = core.own_profile("one", false).await.unwrap();
    assert_eq!(fake.get_profile_calls.load(Ordering::SeqCst), 1);
    assert_eq!(cached.nickname, first.nickname);

    // Download and cache the initial avatar in head_image.db.
    let initial_avatar = core.own_avatar("one").await.unwrap();
    assert_eq!(
        initial_avatar.bytes,
        fake.avatar_bytes.lock().unwrap().clone()
    );

    // Simulate a remote avatar change on mobile: new URL and new bytes.
    let new_avatar_bytes = make_png(24, 24);
    assert_ne!(new_avatar_bytes, initial_avatar.bytes);
    *fake.avatar_bytes.lock().unwrap() = new_avatar_bytes.clone();
    fake.profile.lock().unwrap().big_head_img_url = "https://wx.qlogo.cn/remote-mobile/0".into();

    let refreshed = core.own_profile("one", true).await.unwrap();
    assert_eq!(refreshed.nickname, "Changed On Phone");
    assert_eq!(
        refreshed.avatar_revision.as_deref(),
        Some(short_hash("https://wx.qlogo.cn/remote-mobile/0").as_str())
    );

    // Next own_avatar() must detect the URL mismatch and fetch the new bytes.
    let updated_avatar = core.own_avatar("one").await.unwrap();
    assert_eq!(updated_avatar.bytes, new_avatar_bytes);
}

#[tokio::test(flavor = "multi_thread")]
async fn sync_contact_db_avatar_url_update_invalidates_cached_own_avatar_without_refresh() {
    let fake = Arc::new(FakeOwnProfileUpstream::new());
    let (_temp, core) = fixture(fake.clone());

    let _ = core.own_profile("one", true).await.unwrap();
    let initial_avatar = core.own_avatar("one").await.unwrap();
    assert_eq!(fake.get_profile_calls.load(Ordering::SeqCst), 1);

    // Simulate sync rewriting the account's own contact.db row with a new avatar URL
    // without touching own-profile-ext or calling own_profile(..., true).
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "sync-contact-update").unwrap();
    let synced_url = "https://wx.qlogo.cn/synced-from-phone/0";
    wechat_profile::apply_own_profile_projection(
        &location,
        &keys,
        &OwnProfileProjection {
            username: "wxid_self".into(),
            nickname: "Alex".into(),
            alias: "alex_id".into(),
            sex: 1,
            country: "US".into(),
            province: "California".into(),
            city: "San Francisco".into(),
            signature: "Old bio".into(),
            big_head_url: synced_url.into(),
            small_head_url: "https://wx.qlogo.cn/synced-from-phone/132".into(),
        },
        &options,
    )
    .unwrap();
    core.invalidate_profile_reader("one");

    let synced_bytes = make_png(28, 28);
    assert_ne!(synced_bytes, initial_avatar.bytes);
    *fake.avatar_bytes.lock().unwrap() = synced_bytes.clone();

    // Cached profile view reports the new URL revision, and own_avatar downloads the new URL
    // without calling getprofile.
    let cached = core.own_profile("one", false).await.unwrap();
    assert_eq!(
        cached.avatar_revision.as_deref(),
        Some(short_hash(synced_url).as_str())
    );
    let fetched = core.own_avatar("one").await.unwrap();
    assert_eq!(fetched.bytes, synced_bytes);
    assert_eq!(
        fake.last_downloaded_avatar_url.lock().unwrap().as_deref(),
        Some(synced_url)
    );
    assert_eq!(fake.get_profile_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn cover_and_avatar_uploads_succeed_and_keep_state_when_confirming_getprofile_fails_or_lags()
{
    let fake = Arc::new(FakeOwnProfileUpstream::new());
    let (_temp, core) = fixture(fake.clone());
    let _ = core.own_profile("one", true).await.unwrap();

    // Cover upload accepted, then confirming getprofile fails: still succeeds and preserves offset.
    fake.fail_next_get_profile.store(true, Ordering::SeqCst);
    let cover_view = core
        .update_own_cover("one", make_png(64, 48), Some(0.25))
        .await
        .unwrap();
    assert!(cover_view.cover.available);
    assert_eq!(cover_view.cover.object_id.as_deref(), Some("4242"));
    assert_eq!(cover_view.cover.offset, 2500);

    // Next own_cover() without ?refresh=true sees synced_at was cleared, refreshes getprofile,
    // keeps the 2500 offset, and downloads the newly accepted first cover instead of 404.
    let first_cover = core.own_cover("one").await.unwrap();
    assert!(first_cover.bytes.starts_with(&[0xff, 0xd8, 0xff]));
    let cached_after_cover = core.own_profile("one", false).await.unwrap();
    assert_eq!(cached_after_cover.cover.object_id.as_deref(), Some("4242"));
    assert_eq!(cached_after_cover.cover.offset, 2500);

    // Second cover upload where confirming getprofile lags and still reports old object id 4242.
    fake.lag_cover_on_upload.store(true, Ordering::SeqCst);
    let lagging_view = core
        .update_own_cover("one", make_png(64, 48), Some(-0.4))
        .await
        .unwrap();
    assert_eq!(lagging_view.cover.object_id.as_deref(), Some("4243"));
    assert_eq!(lagging_view.cover.offset, -4000);

    // Once upstream catches up, even a cached read (refresh=false) refreshes getprofile because
    // lagged confirmation cleared synced_at, picking up the new URL while keeping offset -4000.
    {
        let mut p = fake.profile.lock().unwrap();
        p.moments.sns_bg_object_id = 4243;
        p.moments.sns_bg_img_id = "https://mmsns.c2c.wechat.com/cover/4243".into();
    }
    let caught_up = core.own_profile("one", false).await.unwrap();
    assert_eq!(caught_up.cover.object_id.as_deref(), Some("4243"));
    assert_eq!(caught_up.cover.offset, -4000);
    assert_eq!(
        caught_up.cover.revision.as_deref(),
        Some(short_hash("https://mmsns.c2c.wechat.com/cover/4243").as_str())
    );

    // Avatar upload accepted, then confirming getprofile and CDN fetch both fail:
    // still succeeds, sends PNG to CGI 157, and caches a bounded JPEG fallback in head_image.db.
    let new_avatar = make_png(1600, 1600);
    fake.fail_next_get_profile.store(true, Ordering::SeqCst);
    fake.fail_next_download_avatar.store(true, Ordering::SeqCst);
    let avatar_view = core.update_own_avatar("one", new_avatar).await.unwrap();
    assert!(avatar_view.avatar_available);
    assert!(fake
        .uploaded_avatar_bytes
        .lock()
        .unwrap()
        .starts_with(b"\x89PNG"));
    let cached_avatar = core.own_avatar("one").await.unwrap();
    assert!(cached_avatar.bytes.starts_with(&[0xff, 0xd8, 0xff]));
    let fallback_info = wechat_media::inspect_image(&cached_avatar.bytes).unwrap();
    assert_eq!(fallback_info.content_type, "image/jpeg");
    assert!(fallback_info.width <= 1440 && fallback_info.height <= 1440);
}

#[tokio::test(flavor = "multi_thread")]
async fn own_avatar_projection_preserves_server_png_and_falls_back_on_oversized_or_unsupported() {
    let fake = Arc::new(FakeOwnProfileUpstream::new());
    fake.echo_raw_avatar_on_upload.store(true, Ordering::SeqCst);
    let (_temp, core) = fixture(fake.clone());
    let _ = core.own_profile("one", true).await.unwrap();

    // 1. Valid server-returned PNG (<= 2 MiB) is projected verbatim into head_image.db.
    let view = core
        .update_own_avatar("one", make_png(64, 64))
        .await
        .unwrap();
    assert!(view.avatar_available);
    let uploaded_png = fake.uploaded_avatar_bytes.lock().unwrap().clone();
    assert!(uploaded_png.starts_with(b"\x89PNG"));
    let cached = core.own_avatar("one").await.unwrap();
    assert_eq!(cached.media_type, "image/png");
    assert_eq!(cached.bytes, uploaded_png);

    // 2. Oversized server-returned PNG (> 2 MiB) falls back to bounded local JPEG.
    let mut oversized_png = make_png(32, 32);
    oversized_png.resize(2 * 1024 * 1024 + 64, 0);
    fake.avatar_by_url
        .lock()
        .unwrap()
        .insert("https://wx.qlogo.cn/updated/0".into(), Ok(oversized_png));
    let view = core
        .update_own_avatar("one", make_png(64, 64))
        .await
        .unwrap();
    assert!(view.avatar_available);
    let cached = core.own_avatar("one").await.unwrap();
    assert_eq!(cached.media_type, "image/jpeg");
    assert!(cached.bytes.starts_with(&[0xff, 0xd8, 0xff]));

    // 3. Unsupported server payload (non-JPEG/PNG, e.g. GIF) falls back to bounded local JPEG.
    let mut gif_buf = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image::RgbImage::new(8, 8))
        .write_to(&mut gif_buf, image::ImageFormat::Gif)
        .unwrap();
    fake.avatar_by_url.lock().unwrap().insert(
        "https://wx.qlogo.cn/updated/0".into(),
        Ok(gif_buf.into_inner()),
    );
    let view = core
        .update_own_avatar("one", make_png(64, 64))
        .await
        .unwrap();
    assert!(view.avatar_available);
    let cached = core.own_avatar("one").await.unwrap();
    assert_eq!(cached.media_type, "image/jpeg");
    assert!(cached.bytes.starts_with(&[0xff, 0xd8, 0xff]));
}

#[tokio::test(flavor = "multi_thread")]
async fn own_avatar_retries_once_as_1440_jpeg_when_server_rejects_with_minus_two() {
    let fake = Arc::new(FakeOwnProfileUpstream::new());
    let (_temp, core) = fixture(fake.clone());
    let _ = core.own_profile("one", true).await.unwrap();

    // 1. 2560x2560 PNG rejected with -2 -> automatically retries once as <= 1440 px JPEG.
    fake.upload_reject_codes.lock().unwrap().push_back(-2);
    let view = core
        .update_own_avatar("one", make_png(2560, 2560))
        .await
        .unwrap();
    assert!(view.avatar_available);
    let attempts = std::mem::take(&mut *fake.upload_attempts.lock().unwrap());
    assert_eq!(attempts.len(), 2);
    assert!(attempts[0].starts_with(b"\x89PNG"));
    let second = wechat_media::inspect_image(&attempts[1]).unwrap();
    assert_eq!(second.content_type, "image/jpeg");
    assert_eq!((second.width, second.height), (1440, 1440));

    // 2. >1440 px JPEG rejected with -2 -> automatically retries once as 1440 px JPEG.
    fake.upload_reject_codes.lock().unwrap().push_back(-2);
    let view = core
        .update_own_avatar("one", make_server_jpeg(2000, 2000))
        .await
        .unwrap();
    assert!(view.avatar_available);
    let attempts = std::mem::take(&mut *fake.upload_attempts.lock().unwrap());
    assert_eq!(attempts.len(), 2);
    let first = wechat_media::inspect_image(&attempts[0]).unwrap();
    let second = wechat_media::inspect_image(&attempts[1]).unwrap();
    assert_eq!((first.width, first.height), (2000, 2000));
    assert_eq!((second.width, second.height), (1440, 1440));
    assert_eq!(second.content_type, "image/jpeg");
}

#[tokio::test(flavor = "multi_thread")]
async fn own_avatar_skips_legacy_retry_on_other_errors_legacy_jpeg_or_logout() {
    let fake = Arc::new(FakeOwnProfileUpstream::new());
    let (_temp, core) = fixture(fake.clone());
    let _ = core.own_profile("one", true).await.unwrap();

    // 1. Non--2 rejection (-1) on PNG must not retry.
    fake.upload_reject_codes.lock().unwrap().push_back(-1);
    let err = core
        .update_own_avatar("one", make_png(256, 256))
        .await
        .unwrap_err();
    assert!(codes::OWN_AVATAR_UPLOAD_FAILED.is(&err));
    assert_eq!(
        std::mem::take(&mut *fake.upload_attempts.lock().unwrap()).len(),
        1
    );

    // 2. -2 on an already-<=1440 px JPEG must not retry.
    fake.upload_reject_codes.lock().unwrap().push_back(-2);
    let err = core
        .update_own_avatar("one", make_server_jpeg(1000, 1000))
        .await
        .unwrap_err();
    assert!(codes::OWN_AVATAR_UPLOAD_FAILED.is(&err));
    assert_eq!(
        std::mem::take(&mut *fake.upload_attempts.lock().unwrap()).len(),
        1
    );

    // 3. Concurrent logout during the first -2-rejected attempt aborts before retry.
    fake.upload_reject_codes.lock().unwrap().push_back(-2);
    let logout_core = core.clone();
    *fake.on_upload_avatar.lock().unwrap() = Some(Box::new(move || {
        logout_core.logout_local("one").unwrap();
    }));
    let err = core
        .update_own_avatar("one", make_png(256, 256))
        .await
        .unwrap_err();
    assert!(
        codes::AUTH_REQUIRED.is(&err) || codes::SESSION_SUPERSEDED.is(&err),
        "expected auth_required or session_superseded after logout before retry, got: {err}"
    );
    assert_eq!(
        std::mem::take(&mut *fake.upload_attempts.lock().unwrap()).len(),
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn own_avatar_upload_honors_logout_fence_during_cdn_download() {
    let fake = Arc::new(FakeOwnProfileUpstream::new());
    let (_temp, core) = fixture(fake.clone());
    let _ = core.own_profile("one", true).await.unwrap();
    let initial_avatar = core.own_avatar("one").await.unwrap();
    let events_before = core
        .store
        .events("one", 0, 100)
        .unwrap()
        .iter()
        .filter(|e| e.kind == "contact.updated")
        .count();

    let logout_core = core.clone();
    *fake.on_download_avatar.lock().unwrap() = Some(Box::new(move |_| {
        logout_core.logout_local("one").unwrap();
    }));

    let err = core
        .update_own_avatar("one", make_png(48, 48))
        .await
        .unwrap_err();
    assert!(
        codes::AUTH_REQUIRED.is(&err) || codes::SESSION_SUPERSEDED.is(&err),
        "expected auth_required or session_superseded after logout during CDN fetch, got: {err}"
    );
    // Neither contact.db, head_image.db, nor contact.updated events may be mutated post-logout.
    let contact = core
        .read_self_contact_row("one", "wxid_self")
        .unwrap()
        .unwrap();
    assert_eq!(contact_head_urls(&contact).0, "https://wx.qlogo.cn/init/0");
    let (_, cached_after) = core
        .read_self_avatar_with_md5("one", "wxid_self")
        .unwrap()
        .unwrap();
    assert_eq!(cached_after.bytes, initial_avatar.bytes);
    let events_after = core
        .store
        .events("one", 0, 100)
        .unwrap()
        .iter()
        .filter(|e| e.kind == "contact.updated")
        .count();
    assert_eq!(events_after, events_before);
}

#[tokio::test(flavor = "multi_thread")]
async fn own_avatar_upload_reconciles_different_fresh_url_without_cache_poisoning() {
    let fake = Arc::new(FakeOwnProfileUpstream::new());
    let (_temp, core) = fixture(fake.clone());
    let _ = core.own_profile("one", true).await.unwrap();

    // Case 1: upload reply omits big URL (so initial fetch gets 132px thumb), while
    // confirming getprofile returns the full big URL -> must upgrade head_image.db to full JPEG.
    fake.omit_big_url_in_upload_reply
        .store(true, Ordering::SeqCst);
    let thumb_jpeg = make_server_jpeg(16, 16);
    let full_jpeg = make_server_jpeg(64, 64);
    assert_ne!(thumb_jpeg, full_jpeg);
    {
        let mut by_url = fake.avatar_by_url.lock().unwrap();
        by_url.insert("https://wx.qlogo.cn/updated/132".into(), Ok(thumb_jpeg));
        by_url.insert(
            "https://wx.qlogo.cn/updated/0".into(),
            Ok(full_jpeg.clone()),
        );
    }
    let upgraded = core
        .update_own_avatar("one", make_png(64, 64))
        .await
        .unwrap();
    assert!(upgraded.avatar_available);
    assert_eq!(core.own_avatar("one").await.unwrap().bytes, full_jpeg);

    // Case 2: concurrent remote avatar change moves getprofile to a new URL whose CDN
    // fetch transiently fails -> head_image.db must NOT store the old upload's bytes under
    // the new URL's md5, so own_avatar() fetches the new URL once CDN recovers.
    fake.omit_big_url_in_upload_reply
        .store(false, Ordering::SeqCst);
    let concurrent_jpeg = make_server_jpeg(48, 48);
    assert_ne!(concurrent_jpeg, full_jpeg);
    let fake_for_hook = fake.clone();
    *fake.on_download_avatar.lock().unwrap() = Some(Box::new(move |url| {
        if url == "https://wx.qlogo.cn/updated/0" {
            let mut p = fake_for_hook.profile.lock().unwrap();
            p.big_head_img_url = "https://wx.qlogo.cn/concurrent/0".into();
            p.small_head_img_url = "https://wx.qlogo.cn/concurrent/132".into();
        }
    }));
    fake.avatar_by_url.lock().unwrap().insert(
        "https://wx.qlogo.cn/concurrent/0".into(),
        Err("transient CDN 404".into()),
    );

    let view = core
        .update_own_avatar("one", make_png(64, 64))
        .await
        .unwrap();
    assert!(view.avatar_available);
    let (cached_md5, _) = core
        .read_self_avatar_with_md5("one", "wxid_self")
        .unwrap()
        .unwrap();
    assert_eq!(cached_md5, md5_hex(b"https://wx.qlogo.cn/updated/0"));

    fake.avatar_by_url.lock().unwrap().insert(
        "https://wx.qlogo.cn/concurrent/0".into(),
        Ok(concurrent_jpeg.clone()),
    );
    let fetched = core.own_avatar("one").await.unwrap();
    assert_eq!(fetched.bytes, concurrent_jpeg);
}

#[tokio::test(flavor = "multi_thread")]
async fn own_avatar_returns_404_code_when_account_has_no_avatar() {
    let fake = Arc::new(FakeOwnProfileUpstream::new());
    fake.profile.lock().unwrap().big_head_img_url.clear();
    fake.profile.lock().unwrap().small_head_img_url.clear();
    let (_temp, core) = fixture(fake);

    let err = core.own_avatar("one").await.unwrap_err();
    assert!(
        codes::OWN_AVATAR_NOT_SET.is(&err),
        "unexpected error: {err}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn own_qr_code_requests_style_994_and_renders_classic_monochrome_and_colorful_gradient() {
    let fake = Arc::new(FakeOwnProfileUpstream::new());
    let (_temp, core) = fixture(fake.clone());

    let classic = core
        .own_qr_code("one", OwnQrCodeStyle::Classic, false)
        .await
        .unwrap();
    let colorful = core
        .own_qr_code("one", OwnQrCodeStyle::Colorful, false)
        .await
        .unwrap();

    assert_eq!(*fake.qr_wire_styles.lock().unwrap(), vec![994, 994]);
    assert_eq!(classic.url, colorful.url);
    assert_ne!(classic.bytes, colorful.bytes);

    let classic_img = image::load_from_memory(&classic.bytes).unwrap().to_rgb8();
    assert!(classic_img
        .pixels()
        .all(|p| p.0 == [0, 0, 0] || p.0 == [255, 255, 255]));

    let colorful_img = image::load_from_memory(&colorful.bytes).unwrap().to_rgb8();
    assert!(colorful_img
        .pixels()
        .any(|p| p.0 != [0, 0, 0] && p.0 != [255, 255, 255]));

    // Caching a red/blue avatar adapts the colorful gradient instead of using the default palette.
    let red_blue = image::RgbImage::from_fn(40, 40, |x, _| {
        if x < 20 {
            image::Rgb([255, 0, 0])
        } else {
            image::Rgb([0, 136, 255])
        }
    });
    let mut avatar_png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(red_blue)
        .write_to(&mut avatar_png, image::ImageFormat::Png)
        .unwrap();
    core.write_own_avatar_projection(
        "one",
        "wxid_self",
        "https://wx.qlogo.cn/init/0",
        &avatar_png.into_inner(),
    )
    .unwrap();
    let adapted = core
        .own_qr_code("one", OwnQrCodeStyle::Colorful, false)
        .await
        .unwrap();
    assert_ne!(adapted.bytes, colorful.bytes);
    assert_ne!(adapted.bytes, classic.bytes);
}

#[tokio::test(flavor = "multi_thread")]
async fn own_cover_caches_bytes_by_source_url_and_invalidates_on_remote_change_or_clear() {
    let fake = Arc::new(FakeOwnProfileUpstream::new());
    let first_cover = make_server_jpeg(48, 32);
    *fake.cover_bytes.lock().unwrap() = Some(first_cover.clone());
    fake.profile.lock().unwrap().moments.sns_bg_img_id =
        "https://mmsns.c2c.wechat.com/cover/initial".into();
    fake.profile.lock().unwrap().moments.sns_bg_object_id = 100;
    let (_temp, core) = fixture(fake.clone());

    // First read downloads from WeChat CDN and caches locally.
    let loaded = core.own_cover("one").await.unwrap();
    assert_eq!(loaded.bytes, first_cover);
    assert_eq!(fake.download_cover_calls.load(Ordering::SeqCst), 1);

    // Second read serves cached bytes without hitting upstream.
    let cached = core.own_cover("one").await.unwrap();
    assert_eq!(cached.bytes, first_cover);
    assert_eq!(cached.revision, loaded.revision);
    assert_eq!(fake.download_cover_calls.load(Ordering::SeqCst), 1);

    // Remote cover change (new sns_bg_img_id) invalidates cache and fetches new bytes.
    let second_cover = make_server_jpeg(64, 40);
    assert_ne!(second_cover, first_cover);
    *fake.cover_bytes.lock().unwrap() = Some(second_cover.clone());
    fake.profile.lock().unwrap().moments.sns_bg_img_id =
        "https://mmsns.c2c.wechat.com/cover/updated".into();
    fake.profile.lock().unwrap().moments.sns_bg_object_id = 101;
    let _ = core.own_profile("one", true).await.unwrap();
    assert!(core
        .store
        .runtime("one", projection::OWN_COVER_CACHE_KEY)
        .unwrap()
        .is_none());

    let updated = core.own_cover("one").await.unwrap();
    assert_eq!(updated.bytes, second_cover);
    assert_eq!(fake.download_cover_calls.load(Ordering::SeqCst), 2);
    // Subsequent read hits the updated cache.
    assert_eq!(core.own_cover("one").await.unwrap().bytes, second_cover);
    assert_eq!(fake.download_cover_calls.load(Ordering::SeqCst), 2);

    // Uploading a new cover caches the prepared preview immediately once confirmed.
    let uploaded_view = core
        .update_own_cover("one", make_png(64, 48), Some(0.0))
        .await
        .unwrap();
    assert!(uploaded_view.cover.available);
    let uploaded_cover = core.own_cover("one").await.unwrap();
    assert!(uploaded_cover.bytes.starts_with(&[0xff, 0xd8, 0xff]));
    assert_eq!(fake.download_cover_calls.load(Ordering::SeqCst), 2);

    // Clearing the cover removes the cached cover and reports OWN_COVER_NOT_SET.
    fake.profile.lock().unwrap().moments.sns_bg_img_id.clear();
    fake.profile.lock().unwrap().moments.sns_bg_object_id = 0;
    let _ = core.own_profile("one", true).await.unwrap();
    assert!(core
        .store
        .runtime("one", projection::OWN_COVER_CACHE_KEY)
        .unwrap()
        .is_none());
    assert!(codes::OWN_COVER_NOT_SET.is(&core.own_cover("one").await.unwrap_err()));
}

#[tokio::test(flavor = "multi_thread")]
async fn update_own_cover_does_not_poison_cache_when_confirm_returns_different_object_id() {
    let fake = Arc::new(FakeOwnProfileUpstream::new());
    let initial_cover = make_server_jpeg(40, 28);
    let remote_cover = make_server_jpeg(72, 44);
    assert_ne!(initial_cover, remote_cover);
    *fake.cover_bytes.lock().unwrap() = Some(initial_cover);
    fake.profile.lock().unwrap().moments.sns_bg_img_id =
        "https://mmsns.c2c.wechat.com/cover/500".into();
    fake.profile.lock().unwrap().moments.sns_bg_object_id = 500;
    let (_temp, core) = fixture(fake.clone());

    // Hydrate initial profile and cache cover 500.
    let _ = core.own_cover("one").await.unwrap();
    assert_eq!(fake.download_cover_calls.load(Ordering::SeqCst), 1);

    // During confirming getprofile after uploading 501, simulate another device publishing cover 700.
    let fake_hook = fake.clone();
    let remote_for_hook = remote_cover.clone();
    *fake.on_get_profile.lock().unwrap() = Some(Box::new(move || {
        let mut profile = fake_hook.profile.lock().unwrap();
        profile.moments.sns_bg_object_id = 700;
        profile.moments.sns_bg_img_id = "https://mmsns.c2c.wechat.com/cover/700".into();
        *fake_hook.cover_bytes.lock().unwrap() = Some(remote_for_hook.clone());
    }));

    let view = core
        .update_own_cover("one", make_png(64, 48), Some(0.0))
        .await
        .unwrap();
    assert_eq!(view.cover.object_id.as_deref(), Some("700"));
    // Cache must NOT have been primed with our uploaded 501 bytes under cover 700's URL.
    assert!(core
        .store
        .runtime("one", projection::OWN_COVER_CACHE_KEY)
        .unwrap()
        .is_none());
    let fetched = core.own_cover("one").await.unwrap();
    assert_eq!(fetched.bytes, remote_cover);
    assert_eq!(fake.download_cover_calls.load(Ordering::SeqCst), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn update_own_cover_honors_logout_fence_during_confirm_get_profile() {
    let fake = Arc::new(FakeOwnProfileUpstream::new());
    let (_temp, core) = fixture(fake.clone());
    let _ = core.own_profile("one", true).await.unwrap();
    let events_before = core
        .store
        .events("one", 0, 100)
        .unwrap()
        .iter()
        .filter(|e| e.kind == "contact.updated")
        .count();

    // Simulate logout committing while confirming getprofile is in flight.
    let logout_core = core.clone();
    *fake.on_get_profile.lock().unwrap() = Some(Box::new(move || {
        logout_core.logout_local("one").unwrap();
    }));

    let err = core
        .update_own_cover("one", make_png(64, 48), Some(0.0))
        .await
        .unwrap_err();
    assert!(
        codes::SESSION_SUPERSEDED.is(&err) || codes::AUTH_REQUIRED.is(&err),
        "expected session fence error after logout during confirm, got: {err}"
    );
    assert!(core
        .store
        .runtime("one", projection::OWN_COVER_CACHE_KEY)
        .unwrap()
        .is_none());
    let events_after = core
        .store
        .events("one", 0, 100)
        .unwrap()
        .iter()
        .filter(|e| e.kind == "contact.updated")
        .count();
    assert_eq!(events_after, events_before);
}
