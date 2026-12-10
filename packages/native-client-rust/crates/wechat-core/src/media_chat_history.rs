//! Attachments of the items inside a forwarded chat history (Combine and Forward, `49/19`).
//!
//! An item that carries an image, video or file is listed and downloaded like a message's
//! attachment, on its own route: a message's media list stays the copies of one attachment. The
//! bytes are kept in the daemon's media cache only (`officialWriteback: unsupported`); the official
//! client keeps downloaded record items under `msg/attach/…/Rec/`, which is not written yet.
use super::*;

impl Core {
    /// The attachments of one chat-history item, each with whether its bytes are available.
    /// `chat_history_item_not_found` when the message lists no such item.
    pub fn chat_history_item_assets(
        &self,
        account: &str,
        message_id: &str,
        item_id: &str,
    ) -> Result<Vec<MediaAsset>> {
        let reader = self.profile_reader_owned(account)?;
        self.ensure_message_not_recalled_with_reader(account, message_id, &reader)?;
        let own = self.profile_username(account)?;
        let msg = reader.message(&source_message_id(message_id)?, own.as_deref())?;
        // Only a history the message's `chatHistory` shows: the stored subtype must agree too.
        ensure!(
            crate::quotes::forwarded_message(&msg).is_some_and(|f| f.history.is_some()),
            codes::CHAT_HISTORY_ITEM_NOT_FOUND
        );
        let content =
            crate::quotes::forwarded_content(&msg).context(codes::CHAT_HISTORY_ITEM_NOT_FOUND)?;
        let (item, media) = crate::chat_history::item_media(content, item_id)
            .context(codes::CHAT_HISTORY_ITEM_NOT_FOUND)?;
        let binding = identity::capture(&msg)?;
        let listing = listing::AssetListing {
            account,
            message_id,
            reader: &reader,
            msg: &msg,
            binding: &binding,
            content,
            item: Some(item_id),
            sidecar_only: true,
            limit: self
                .store
                .account_settings(account)?
                .auto_download_max_bytes,
            restore_profile_voice: false,
        };
        discovery::chat_history_item_media(&item, &media)?
            .into_iter()
            .map(|(kind, variant, plan, filename)| {
                self.list_planned_asset(listing, kind, variant, plan, filename)
            })
            .collect()
    }

    /// [`Self::chat_history_item_assets`] for an API request. Listing creates an item's asset
    /// records on first use, which needs the account writer, so it runs under the account lock
    /// rather than in a read-only view.
    pub(crate) async fn chat_history_item_assets_locked(
        self: &Arc<Self>,
        account: &str,
        message_id: &str,
        item_id: &str,
    ) -> Result<Vec<MediaAsset>> {
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let (account, message_id, item_id) = (
            account.to_owned(),
            message_id.to_owned(),
            item_id.to_owned(),
        );
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            core.chat_history_item_assets(&account, &message_id, &item_id)
        })
        .await?
    }

    /// Start downloading one copy of a chat-history item: the requested asset, or the copy that
    /// matches `quality`. The item's assets are listed first, as for a message.
    pub(crate) fn start_chat_history_item_transfer(
        self: &Arc<Self>,
        account: &str,
        item_id: &str,
        mut request: MediaTransferRequest,
    ) -> Result<MediaJob> {
        let assets = self.chat_history_item_assets(account, &request.message_id, item_id)?;
        let asset = match &request.asset_id {
            Some(id) => assets
                .into_iter()
                .find(|asset| &asset.id == id)
                .context(codes::MEDIA_ASSET_NOT_FOUND)?,
            None => select_asset(assets, request.quality)?,
        };
        request.asset_id = Some(asset.id);
        self.start_media_transfer(account, request)
    }
}

#[cfg(test)]
#[path = "media_chat_history_tests.rs"]
mod tests;
