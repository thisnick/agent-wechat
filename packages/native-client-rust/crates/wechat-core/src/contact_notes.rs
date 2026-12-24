//! An ordinary contact's private description and remark image. Only this
//! account sees them.
//!
//! WeChat keeps both in the contact's record, and the profile stores them as
//! the official Linux client does: the description in the `description` column
//! and the image's address in `extra_buffer` field 35. A change here is sent to
//! WeChat, and an exact lookup of the contact then saves WeChat's copy, as for
//! a remark. The sidecar holds no second copy to read them from: the record of a
//! description change only keeps the text it sent, as for a remark.
//!
//! The image is uploaded in pieces within one request, so nothing about it is
//! kept for later: when a piece fails, the caller sends the image again, which
//! replaces whatever WeChat had.
use super::*;
use crate::own_profile::projection::wrap_if_unclassified;
use crate::own_profile_types::{detect_image_media_type, short_bytes_hash};

/// A contact's private remark image.
#[derive(Clone, Debug)]
pub struct ContactRemarkImage {
    /// Image bytes as WeChat serves them.
    pub bytes: Vec<u8>,
    /// `image/jpeg` or `image/png`.
    pub media_type: String,
    /// The contact's `remarkImageRevision` for this image.
    pub revision: String,
}

/// What to do with a contact's remark image.
enum ImageChange {
    Set(Vec<u8>),
    Remove,
}

impl Core {
    /// The description write for an ordinary contact. It is sent even when the
    /// saved text is the same, since the saved copy can lag a change made on
    /// another device.
    pub(super) fn description_rpc(
        &self,
        account: &str,
        username: &str,
        description: Option<&str>,
        expected_version: &str,
    ) -> Result<ContactRpc> {
        ensure!(!is_wecom(username), codes::ORDINARY_CONTACT_REQUIRED);
        self.current_contact_privacy(account, username, Some(expected_version))?;
        wechat_protocol::contact_description_request(username, description.unwrap_or(""))
    }

    /// Describe an accepted description write in the operation's result, and
    /// queue the lookup that saves it: WeChat versions the text.
    pub(super) fn project_description(
        &self,
        account: &str,
        username: &str,
        description: Option<&str>,
        id: &str,
        op: &mut Operation,
    ) -> Result<()> {
        let saved = crate::contact_profile::saved_description(
            &self.profile_reader_owned(account)?.contact(username)?,
        );
        op.result["peerId"] = json!(username);
        op.result["description"] = json!(description);
        op.result["changed"] = json!(saved.as_deref() != description);
        self.queue_remark_refresh(account, username, id)
    }

    /// After a remark or description request whose reply never arrived, look
    /// the contact up again: WeChat may have saved the change.
    pub(super) fn queue_refresh_after_lost_reply(
        &self,
        account: &str,
        action: &ContactMutation,
        id: &str,
    ) {
        let (ContactMutation::UpdateRemark { username, .. }
        | ContactMutation::UpdateDescription { username, .. }) = action
        else {
            return;
        };
        if is_wecom(username) {
            return;
        }
        if let Err(error) = self.queue_remark_refresh(account, username, id) {
            eprintln!("[wechat-contacts] a contact lookup was not queued: {error:#}");
        }
    }

    /// The address of the contact's remark image in its saved record. Anyone who
    /// has it can open the image, so it stays inside the daemon.
    async fn remark_image_address(
        self: &Arc<Self>,
        account: &str,
        username: &str,
    ) -> Result<String> {
        let (id, owner) = (username.to_owned(), account.to_owned());
        self.read(account, move |core| {
            let contact = core.profile_reader_owned(&owner)?.contact(&id)?;
            wechat_profile::contact_profile(&contact)?
                .remark_image_url
                .context(codes::CONTACT_REMARK_IMAGE_NOT_SET)
        })
        .await
    }

    /// The contact's `remarkImageRevision`, without downloading the image.
    pub(crate) async fn contact_remark_image_revision(
        self: &Arc<Self>,
        account: &str,
        username: &str,
    ) -> Result<String> {
        let address = self.remark_image_address(account, username).await?;
        Ok(short_bytes_hash(address.as_bytes()))
    }

    /// Download the remark image whose address the contact's saved record has.
    pub(crate) async fn contact_remark_image(
        self: &Arc<Self>,
        account: &str,
        username: &str,
    ) -> Result<ContactRemarkImage> {
        let address = self.remark_image_address(account, username).await?;
        self.session_request(account, "contact_remark_image", |fence| async move {
            let core = self.clone();
            let account = account.to_owned();
            blocking(move || {
                let mut state = core.session_state(&account, &fence)?;
                let bytes = core
                    .account_upstream(&account)?
                    .download_contact_remark_image(&mut state, &address)
                    .map_err(|error| {
                        wrap_if_unclassified(error, codes::CONTACT_REMARK_IMAGE_UNAVAILABLE)
                    })?;
                let media_type = detect_image_media_type(&bytes)
                    .context(codes::CONTACT_REMARK_IMAGE_UNAVAILABLE)?
                    .to_owned();
                Ok(ContactRemarkImage {
                    bytes,
                    media_type,
                    revision: short_bytes_hash(address.as_bytes()),
                })
            })
            .await
        })
        .await
    }

    /// Prepare and upload a contact's remark image, replacing any other.
    pub(crate) async fn set_contact_remark_image(
        self: &Arc<Self>,
        account: &str,
        username: &str,
        source: Vec<u8>,
    ) -> Result<Value> {
        let prepared = blocking(move || {
            wechat_media::prepare_contact_remark_image(&source).map_err(|error| {
                if codes::IMAGE_SIZE_LIMIT.is(&error) {
                    error
                } else {
                    error.context(codes::INVALID_CONTACT_REMARK_IMAGE)
                }
            })
        })
        .await?;
        self.change_contact_remark_image(account, username, ImageChange::Set(prepared.bytes))
            .await
    }

    /// Remove a contact's remark image.
    pub(crate) async fn remove_contact_remark_image(
        self: &Arc<Self>,
        account: &str,
        username: &str,
    ) -> Result<Value> {
        self.change_contact_remark_image(account, username, ImageChange::Remove)
            .await
    }

    async fn change_contact_remark_image(
        self: &Arc<Self>,
        account: &str,
        username: &str,
        change: ImageChange,
    ) -> Result<Value> {
        ensure!(!is_wecom(username), codes::ORDINARY_CONTACT_REQUIRED);
        ensure!(
            !self.stopping.load(Ordering::Acquire),
            codes::SERVICE_STOPPING
        );
        // One contact change at a time, so two uploads' pieces can't mix.
        let operation = self.lock_operation(account, "group_recall").await?;
        self.session_request(account, "contact_remark_image_update", |fence| async move {
            let guard = self.lock_account(account).await?;
            let core = self.clone();
            let (account, username) = (account.to_owned(), username.to_owned());
            blocking(move || {
                let _operation = operation;
                let mut permit = crate::account_network::AccountNetworkPermit {
                    guard: Some(guard),
                    runtime: tokio::runtime::Handle::current(),
                };
                // Checks that this is a saved ordinary contact.
                core.current_contact_privacy(&account, &username, None)?;
                core.authorized_contact_admission(&account)?;
                // Whatever comes of it, WeChat's copy may change: a reply can be
                // lost, the session renewed or the daemon stopped after WeChat
                // took the last piece. So the lookup is queued before sending,
                // and again after, since the first may run during the upload.
                let source = format!("remark-image:{}", uuid::Uuid::new_v4());
                core.queue_remark_refresh(&account, &username, &source)?;
                let sent = core.send_remark_image(&account, &username, &fence, change, &mut permit);
                core.queue_remark_refresh(&account, &username, &source)?;
                sent.map_err(|error| {
                    wrap_if_unclassified(error, codes::CONTACT_REMARK_IMAGE_UPDATE_FAILED)
                })?;
                core.store.append_event(
                    &account,
                    &crate::ContactUpdatedEvent {
                        action: Some("update_remark_image".into()),
                        ..crate::ContactUpdatedEvent::of(&username)
                    },
                )?;
                core.catalog_item(&account, "contacts", &username)
            })
            .await
        })
        .await
    }

    /// Send the requests of one image change, each on the session the one
    /// before left.
    fn send_remark_image(
        &self,
        account: &str,
        username: &str,
        fence: &crate::SessionFence,
        change: ImageChange,
        permit: &mut crate::account_network::AccountNetworkPermit,
    ) -> Result<()> {
        let mut send = |build: &dyn Fn(&AccountState) -> Result<ContactRpc>| {
            let (mut state, expected, desired) = self.load_network_inputs(account, fence)?;
            let rpc = build(&state)?;
            let reply = permit.transfer(self, account, || {
                self.account_upstream(account)?
                    .contact_rpc_raw(&mut state, &rpc)
            })?;
            self.save_network_state(account, &state, &expected, fence, desired.as_deref())?;
            Ok::<_, anyhow::Error>(reply)
        };
        let image = match change {
            ImageChange::Remove => {
                let reply = send(&|state| {
                    wechat_protocol::delete_contact_remark_image_request(state, username)
                })?;
                return wechat_protocol::decode_contact_remark_image_delete(&reply);
            }
            ImageChange::Set(image) => image,
        };
        let client_id = uuid::Uuid::new_v4().simple().to_string();
        let mut offset = 0;
        while offset < image.len() {
            let reply = send(&|state| {
                wechat_protocol::contact_remark_image_piece_request(
                    state, username, &client_id, &image, offset,
                )
            })?;
            let reply = wechat_protocol::decode_contact_remark_image_piece(&reply)?;
            let next = image
                .len()
                .min(offset + wechat_protocol::CONTACT_REMARK_IMAGE_PIECE_BYTES);
            if next == image.len() {
                // WeChat gives the saved image's address once it has it all.
                ensure!(
                    reply.url.is_some(),
                    codes::CONTACT_REMARK_IMAGE_UPDATE_FAILED
                );
            } else {
                // The position may be the piece's own, the next one, or absent.
                // Any other means WeChat holds something else than was sent.
                let position = usize::try_from(reply.start_pos)?;
                ensure!(
                    position == 0 || position == offset || position == next,
                    codes::CONTACT_REMARK_IMAGE_UPDATE_FAILED
                );
            }
            offset = next;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "contact_notes_tests.rs"]
mod tests;
