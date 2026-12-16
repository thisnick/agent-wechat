use super::*;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Mutex,
};
use wechat_protocol::{
    own_profile::{OwnProfileOplog, OwnQrCodeStyle as ProtoQrStyle, UploadedAvatar},
    protobuf as p, AccountState,
};
use wechat_store::Store;

struct FakeOwnProfileUpstream {
    profile: Mutex<OwnProfile>,
    avatar_bytes: Mutex<Vec<u8>>,
    cover_bytes: Mutex<Option<Vec<u8>>>,
    qr_counter: Mutex<u32>,
    last_ops: Mutex<Vec<OwnProfileOplog>>,
    get_profile_calls: AtomicUsize,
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
            cover_bytes: Mutex::new(None),
            qr_counter: Mutex::new(1),
            last_ops: Mutex::new(Vec::new()),
            get_profile_calls: AtomicUsize::new(0),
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

    fn upload_own_avatar(&self, _: &mut AccountState, jpeg_bytes: &[u8]) -> Result<UploadedAvatar> {
        *self.avatar_bytes.lock().unwrap() = jpeg_bytes.to_vec();
        let mut profile = self.profile.lock().unwrap();
        profile.big_head_img_url = "https://wx.qlogo.cn/updated/0".into();
        profile.small_head_img_url = "https://wx.qlogo.cn/updated/132".into();
        Ok(UploadedAvatar::new(
            jpeg_bytes.len() as u32,
            jpeg_bytes.len() as u32,
            md5_hex(jpeg_bytes),
            profile.big_head_img_url.clone(),
            profile.small_head_img_url.clone(),
        ))
    }

    fn download_avatar(&self, _: &mut AccountState, _: &str) -> Result<Vec<u8>> {
        Ok(self.avatar_bytes.lock().unwrap().clone())
    }

    fn own_qr_code_raw(
        &self,
        _: &mut AccountState,
        style: ProtoQrStyle,
        reset: bool,
        _: Option<&str>,
    ) -> Result<Vec<u8>> {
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
        profile.moments.sns_bg_img_id = "https://mmsns.c2c.wechat.com/cover/0".into();
        profile.moments.sns_bg_object_id = 4242;
        Ok(4242)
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

    // Upload own avatar and read back from head_image.db.
    let after_avatar = core
        .update_own_avatar("one", make_png(32, 32))
        .await
        .unwrap();
    assert!(after_avatar.avatar_available);
    let avatar = core.own_avatar("one").await.unwrap();
    assert!(avatar.bytes.starts_with(&[0xff, 0xd8, 0xff]));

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
