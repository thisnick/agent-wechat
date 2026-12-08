//! Account-owned Favorites requests: the reads (CGI 438 `getfavinfo`, 400
//! `favsync` and 402 `batchgetfavitem`) and the changes (CGI 403
//! `batchdelfavitem`, 6983 `batchbindtags`, 6926 `batchrenametags` and 6919
//! `batchdeltags`). A change is sent once; when its reply is lost the outcome
//! is unknown, so never repeat it on that account's behalf: sync instead.
use super::*;
use crate::favorites as fav;

impl NativeClient {
    /// Read the account's Favorites storage usage and configuration.
    pub async fn favorites_info(&self) -> Result<fav::FavoritesInfo> {
        self.account_single_rpc(
            |state| {
                Ok((
                    fav::INFO_CGI,
                    Cow::Borrowed(fav::INFO_PATH),
                    fav::info_request(state)?,
                ))
            },
            |_, raw| fav::decode_info(&raw),
        )
        .await
    }

    /// Read one page of the `selector` stream, starting from `key` (empty on
    /// the first sync). Store the page's changes and, when
    /// [`fav::FavoriteSyncPage::stores_key`] is true, its next key together, and
    /// read on while [`fav::FavoriteSyncPage::continues`] is true. Skipped
    /// commands come back with their raw bytes; the page still applies.
    pub async fn favorites_sync_page(
        &self,
        selector: fav::FavoriteSyncSelector,
        key: &[u8],
        scene: fav::FavoriteSyncScene,
    ) -> Result<fav::FavoriteSyncPage> {
        // The request has no BaseRequest, so it is built before admission.
        let request = fav::sync_request(selector, key, scene)?;
        self.account_single_rpc(
            move |_| Ok((fav::SYNC_CGI, Cow::Borrowed(fav::SYNC_PATH), request)),
            move |_, raw| fav::decode_sync_page(&raw, selector),
        )
        .await
    }

    /// Read the detail of up to [`fav::BATCH_GET_LIMIT`] distinct, non-zero item
    /// ids. A per-item non-zero status is reported in the result, not as an
    /// error; ids the server did not return are listed in
    /// [`fav::FavoriteBatch::missing`].
    pub async fn favorites_batch_get(&self, ids: &[u32]) -> Result<fav::FavoriteBatch> {
        let ids = ids.to_vec();
        let requested = ids.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    fav::BATCH_GET_CGI,
                    Cow::Borrowed(fav::BATCH_GET_PATH),
                    fav::batch_get_request(state, &ids)?,
                ))
            },
            move |_, raw| fav::decode_batch(&raw, &requested),
        )
        .await
    }

    /// Delete up to [`fav::DELETE_LIMIT`] distinct, non-zero items. The reply
    /// has one result per id in request order; only ids with
    /// [`fav::FavoriteChangeResult::applied`] were deleted. A refused request
    /// is a [`crate::ServiceRejected`] with [`crate::Service::Favorites`].
    pub async fn favorites_delete(&self, ids: &[u32]) -> Result<fav::FavoriteChangeReply> {
        let ids = ids.to_vec();
        let requested = ids.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    fav::DELETE_CGI,
                    Cow::Borrowed(fav::DELETE_PATH),
                    fav::delete_request(state, &ids)?,
                ))
            },
            move |_, raw| fav::decode_delete(&raw, &requested),
        )
        .await
    }

    /// Add tags to items and remove them, all in one request. An entry with
    /// tag id 0 creates a tag; the tags created come back in
    /// [`fav::FavoriteChangeReply::tags`]. The reply has no per-entry result:
    /// the items' tag lists change on the item stream afterwards.
    pub async fn favorites_bind_tags(
        &self,
        bindings: &[fav::FavoriteTagBinding],
    ) -> Result<fav::FavoriteChangeReply> {
        let bindings = bindings.to_vec();
        self.account_single_rpc(
            move |state| {
                Ok((
                    fav::BIND_TAGS_CGI,
                    Cow::Borrowed(fav::BIND_TAGS_PATH),
                    fav::bind_tags_request(state, &bindings)?,
                ))
            },
            |_, raw| fav::decode_bind_tags(&raw),
        )
        .await
    }

    /// Rename tags, distinct and non-zero ids. The reply has one result per
    /// tag in request order, and the renamed tags in
    /// [`fav::FavoriteChangeReply::tags`].
    pub async fn favorites_rename_tags(
        &self,
        renames: &[fav::FavoriteTagRename],
    ) -> Result<fav::FavoriteChangeReply> {
        let renames = renames.to_vec();
        let ids: Vec<u32> = renames.iter().map(|rename| rename.id).collect();
        self.account_single_rpc(
            move |state| {
                Ok((
                    fav::RENAME_TAGS_CGI,
                    Cow::Borrowed(fav::RENAME_TAGS_PATH),
                    fav::rename_tags_request(state, &renames)?,
                ))
            },
            move |_, raw| fav::decode_rename_tags(&raw, &ids),
        )
        .await
    }

    /// Delete tags, distinct and non-zero ids. The reply has one result per
    /// tag in request order; the server removes a deleted tag from every item,
    /// and those items then change on the item stream.
    pub async fn favorites_delete_tags(&self, ids: &[u32]) -> Result<fav::FavoriteChangeReply> {
        let ids = ids.to_vec();
        let requested = ids.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    fav::DELETE_TAGS_CGI,
                    Cow::Borrowed(fav::DELETE_TAGS_PATH),
                    fav::delete_tags_request(state, &ids)?,
                ))
            },
            move |_, raw| fav::decode_delete_tags(&raw, &requested),
        )
        .await
    }

    /// Add one text or web-link item to Favorites (`addfavitem`, CGI 401). Sent once.
    pub async fn favorites_add(&self, item: &fav::FavoriteAddItem) -> Result<u32> {
        let item = item.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    fav::ADD_CGI,
                    Cow::Borrowed(fav::ADD_PATH),
                    fav::add_request(state, &item)?,
                ))
            },
            |_, raw| fav::decode_add_reply(&raw),
        )
        .await
    }
}
