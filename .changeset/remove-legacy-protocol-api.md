---
"@agent-wechat/rust-crates": major
---

Remove the blocking APIs and the OpenSSL backend of `wechat-protocol`, both deprecated since 3.2 (#701), and thirteen public functions that nothing used. `wechat-protocol` is now async only and pure Rust. The async APIs are unchanged, so code that already built without deprecation warnings needs changes only where a removed feature or function is named below.

**Blocking APIs removed from `wechat-protocol`.** Every `NativeClient` is now bound to a `ProtocolTransport`; on native targets use `ProtocolTransport::native()`.

| Removed | Use |
| --- | --- |
| `NativeClient::new`, `from_account`, `from_account_with_persistence` | `NativeClient::with_transport`, `from_account_with_transport`, `from_account_with_transport_and_persistence` |
| `start_qr_login`, `start_profile_qr_login`, `start_saved_device_login`, `start_profile_saved_device_login`, `poll_login`, `poll_login_guarded`, `complete_login`, `refresh_qr_login` | the same names ending in `_async` |
| `NativeClient::request_blocking`, `AccountRequest` | `NativeClient::request`, `AsyncAccountRequest` |
| `renew_session_blocking`, `logout_blocking`, `shutdown_blocking` | `renew_session`, `logout`, `shutdown` |
| `PendingLogout::submit_blocking`, `submit_guarded_blocking` | `PendingLogout::submit`, `submit_guarded` |
| `NativeClient::open_push_connection_blocking`, `AccountPushConnection` | `NativeClient::open_push_connection`, `AsyncPushConnection` |
| `mmtls::Session`, `mmtls::short_exchange` | `mmtls::AsyncSession` over a `transport::StreamTransport`, `mmtls::short_exchange_async` |
| `CdnClient::download`, `download_with_progress`, `download_to_with_progress`, `download_storage_with_progress`, `download_voice_with_progress` | the same names ending in `_async`, with an `HttpTransport` and a `Clock`; `download_to_with_progress_async` writes to an `AsyncDownloadSink` |
| `CdnClient::upload`, `upload_with_progress`, `upload_image`, `upload_image_with_progress`, `upload_video`, `upload_video_with_progress`, `upload_large_file_with_progress`, `upload_video_original_with_progress` | the same names ending in `_async` |
| `PreparedFileUpload`, `CdnClient::upload_file_with_progress`, `upload_large_file_from_file_with_progress`, `upload_video_original_from_file_with_progress` | `PreparedAsyncUpload::from_file` (or any `AsyncUploadSource`), `upload_source_with_progress_async`, `upload_large_file_from_source_with_progress_async`, `upload_video_original_from_source_with_progress_async` |
| `download_advertised_avatar`, `fetch_sticker`, `fetch_sticker_original`, `fetch_link_thumbnail`, `fetch_tp_media`, `fetch_tp_media_to`, `fetch_channels_video` | the same names ending in `_async`, with an `HttpTransport` (`NativeHttpTransport::new(DestinationPolicy::PublicOnly)` on native targets); `fetch_sticker_async`, `fetch_tp_media_async` and `fetch_tp_media_to_async` also take a `Clock`, and `fetch_tp_media_to_async` writes to an `AsyncDownloadSink` |

**OpenSSL backend removed from `wechat-protocol`.** The pure-Rust primitives are the only backend and are always compiled; the crate no longer depends on `openssl`.

- The `openssl-crypto` feature is gone and the default features are now `["voice-silk"]`. Remove `openssl-crypto` from your manifest. `pure-rust-crypto` still exists and selects nothing, so `default-features = false, features = ["pure-rust-crypto"]` keeps working.
- `crypto::Ecdh::generate(Nid)` and `Ecdh::from_private(Nid, ..)` are removed: use `Ecdh::generate_for(Curve)` and `Ecdh::from_private_for(Curve, ..)`. Only P-224 and P-256 are supported.
- `crypto::cbc(.., Mode)` is removed: use `crypto::cbc_encrypt` and `crypto::cbc_decrypt`.
- `CallHostRpcError::code` no longer takes the value `openssl_crypto`; a failed primitive is reported as `crypto`.
- The `experimental-calls` feature, which selected nothing, is removed.

**Unused functions removed.**

| Removed | Use |
| --- | --- |
| `wechat-protocol`: `NativeClient::sticker_pack_page` | `sticker_pack_page_raw` and `sticker_packs::decode_sticker_pack_page` |
| `NativeClient::custom_sticker_page`, `custom_sticker_metadata` | `custom_stickers_raw` with `custom_stickers::custom_sticker_list_request` or `custom_sticker_metadata_request`, then `decode_custom_stickers` |
| `AccountRequest::sticker_pack_membership_raw` | `NativeClient::set_sticker_pack_membership_raw` |
| `mmtls::Session::receive_application` | `mmtls::AsyncSession::poll_application`, which differs: it takes a timeout and returns `Option<Longlink>`, `None` when nothing arrived in time |
| `calls::audio_packet::unverified_live96_member` | `unverified_live_member`, which also accepts Live98 packets |
| `calls::personal::cloud_request_info`, `calls::video_packet::unframe_annexb_access_unit` | no replacement |
| `wechat-profile`: `derive_image_dat_key` | `ImageDatKey::derive` |
| `apply_media_resource_projection` | `apply_media_resource_variants`, which adds the supplied variants without requiring the exact stored set |
| `cache_hardlink_media_projection` | `cache_file_projection` or `cache_video_projection` |
| `ProfileReader::sticker_pack_record`, `installed_pack_stickers` and the `InstalledPackSticker` type | `installed_sticker_packs` and `sticker_pack_files` for the retained reads; there is no other replacement |

SQLCipher in `wechat-profile` and `wechat-store` still uses OpenSSL.
