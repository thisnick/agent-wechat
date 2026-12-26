//! Connect to WeChat, authenticate, synchronize and submit messages with [`NativeClient`].
//!
//! Most server operations are **methods on [`NativeClient`]**, rather than free
//! functions in this crate's Functions list. [`AccountState`] holds accepted
//! credentials; transfer it once into [`NativeClient::from_account_with_transport`]. Account
//! operations then share that owner. It is secret data, not an API access token.
//! On native targets, bind clients to [`transport::ProtocolTransport::native`]
//! with [`NativeClient::with_transport`] or
//! [`NativeClient::from_account_with_transport`].
//!
//! | Task | Start here |
//! | --- | --- |
//! | QR login | [`NativeClient::start_qr_login_async`], [`NativeClient::poll_login_async`], [`NativeClient::complete_login_async`] |
//! | Receive a sync page | [`NativeClient::sync`], [`wire::decode_add_message`] |
//! | Send text | [`NativeClient::send_text`], [`TextSendResult`] |
//! | Contacts and rooms | [`NativeClient::lookup_contacts`], [`NativeClient::lookup_room`] |
//! | Favorites | [`NativeClient::favorites_sync_page`], [`NativeClient::favorites_batch_get`], [`NativeClient::favorites_delete`], [`NativeClient::favorites_add`], [`favorites`] |
//! | Attachments | [`media`], [`media_send`], [`NativeClient::send_file`] |
//! | Logout and shutdown | [`NativeClient::logout`], [`NativeClient::shutdown`] |
//! | Classify a failure | [`ServiceRejected`], [`is_session_rejected`], [`AccountInterrupted`], [`NativeRequestNotSubmitted`] |
//! | Low-level encoding | [`wire`], [`protobuf`] |
//!
//! # Send one text message
//!
//! After an approved login, call the client method with the recipient's exact
//! WeChat username. Persist the task ID, timestamp and intended operation in your
//! application's recovery record before submission. A client ID is not a server
//! guarantee against duplicate sends.
//!
//! ```no_run
//! use wechat_protocol::{wire, NativeClient, TextSendOptions, TextSendResult};
//!
//! async fn send_once(
//!     client: &NativeClient,
//!     recipient: &str,
//!     text: &str,
//!     task_id: &str,
//!     created_at: u32,
//! ) -> anyhow::Result<TextSendResult> {
//!     let client_id = wire::client_message_id(task_id.as_bytes());
//!     anyhow::ensure!(client_id != 0, "Choose another task ID");
//!     client.send_text(recipient, text, TextSendOptions {
//!         created_at,
//!         client_message_id: client_id,
//!         source: None,
//!     }).await
//! }
//! ```
//!
//! The source package includes runnable `qr_login`, `send_text` and `sync_once`
//! examples. They keep credentials in memory and perform no profile writes.
//!
//! # Application responsibilities
//!
//! The crate implements supported wire operations, transport authentication and
//! response decoding. The embedding application owns credential storage, send
//! intents, uncertainty handling, sync recovery and official-profile writeback.
//! An accepted receipt establishes server acceptance, not recipient playback or
//! completed local history. An error after submission must not cause a blind resend.
//!
//! This library does not launch or load the official client. Peer responses pass
//! pinned MMTLS signature and record authentication before business decode.
//! Every client is bound to a [`transport::ProtocolTransport`] and runs each
//! request on it asynchronously.
//!
//! # Errors
//!
//! Functions return `anyhow::Error`. Branch on the types it carries rather than
//! on message text:
//!
//! - [`ServiceRejected`] holds the [`Service`] and the non-zero code of a
//!   verified response. [`is_session_rejected`] is true when the account needs
//!   a new login or renewal.
//! - [`AccountInterrupted`] says why the account owner ended a request or a
//!   notification wait: stopped, transferred, or superseded by a renewal.
//! - [`NativeRequestNotSubmitted`] says nothing was handed to transport. An
//!   interruption without it has an unknown outcome.

pub mod business;
pub mod text_status;

pub mod calls;
pub mod channels_card;
pub mod chat_history;
mod client;
mod errors;
pub use errors::{
    is_session_rejected, AccountInterrupted, CdnHttpStatus, Service, ServiceRejected,
};
mod lan_login;
pub use lan_login::login_lan_error_reason;
pub mod contact_card;
pub mod contact_fields;
pub mod contact_sync;
pub mod crypto;
pub mod favorites;
pub mod file_upload;
pub mod forward;
pub mod location;
pub mod media;
pub mod media_send;
pub mod message_reminders;
pub mod miniprogram;
pub mod mmtls;
pub mod moments;
pub mod msg_translate;
pub mod music_card;
mod notice;
pub mod official_accounts;
pub mod openim;
pub mod own_profile;
mod partial_quote;
pub mod pat;
pub mod payments;
pub mod raw_rpc;
pub use openim::{OpenImContact, OpenImServiceError};
pub use raw_rpc::{RawRpcReply, RawRpcReplyTooLarge, RawRpcRequest};
pub mod protobuf;
pub mod push;
pub mod quote_send;
pub mod read_control;
pub mod red_packets;
pub mod silk;
pub mod transport;
pub mod typing;
pub mod voice_trans;
pub mod webview_a8key;
pub mod wire;
pub(crate) mod xml;
pub(crate) mod xml_read;
pub use client::*;

pub const MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;

mod sticker_id;
pub mod sticker_packs;
pub mod sticker_send;
pub use sticker_id::{StickerId, StickerPackId};
pub mod sticker_upload;

pub mod contact_labels;
pub mod custom_stickers;
