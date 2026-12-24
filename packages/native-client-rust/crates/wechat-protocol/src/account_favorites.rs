//! Account-owned Favorites requests: the reads (CGI 438 `getfavinfo`, 400
//! `favsync` and 402 `batchgetfavitem`) and the changes (CGI 403
//! `batchdelfavitem`, 6983 `batchbindtags`, 6926 `batchrenametags`, 6919
//! `batchdeltags`, 14387 `starfav`, 401 `addfavitem` and 426 `modfavitem`). A
//! change is sent once; when its reply is lost the outcome is unknown, so never
//! repeat it on that account's behalf: sync instead.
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

    /// Star one item, or take its star away. The reply has one zero result
    /// when WeChat made the change; a refused request is a
    /// [`crate::ServiceRejected`] with [`crate::Service::Favorites`]. The
    /// item's XML then has `<startype>` 1, or 0 without a star, and the item
    /// stream announces the change.
    pub async fn favorites_star(&self, id: u32, starred: bool) -> Result<fav::FavoriteChangeReply> {
        self.account_single_rpc(
            move |state| {
                Ok((
                    fav::STAR_CGI,
                    Cow::Borrowed(fav::STAR_PATH),
                    fav::star_request(state, id, starred)?,
                ))
            },
            move |_, raw| fav::decode_star(&raw, id),
        )
        .await
    }

    /// Add one Favorites item. A non-zero result comes back in
    /// [`fav::FavoriteAddReply::ret`], with the item ID when the server still
    /// returned one. A rejected session is reported by the transport. Sent
    /// once: repeat a lost add with the same
    /// [`fav::FavoriteAddRequest::client_id`], as the official client does.
    pub async fn favorites_add(
        &self,
        request: &fav::FavoriteAddRequest,
    ) -> Result<fav::FavoriteAddReply> {
        let request = request.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    fav::ADD_CGI,
                    Cow::Borrowed(fav::ADD_PATH),
                    fav::add_request(state, &request)?,
                ))
            },
            |_, raw| fav::decode_add(&raw),
        )
        .await
    }

    /// Move one Favorites item's time to `update_time` (Unix seconds), as the
    /// official client does when a message already in Favorites is added
    /// again. A non-zero result comes back in
    /// [`fav::FavoriteTouchReply::ret`].
    pub async fn favorites_touch(
        &self,
        id: u32,
        update_time: u32,
    ) -> Result<fav::FavoriteTouchReply> {
        self.account_single_rpc(
            move |state| {
                Ok((
                    fav::MODIFY_CGI,
                    Cow::Borrowed(fav::MODIFY_PATH),
                    fav::touch_request(state, id, update_time)?,
                ))
            },
            |_, raw| fav::decode_touch(&raw),
        )
        .await
    }

    /// Replace one Favorites item's XML with `xml`, as the official client
    /// saves an edited note (CGI 426 with the replace-object index). Build
    /// the XML with [`fav::FavoriteStoredNote::edit`]. A non-zero result,
    /// such as [`fav::EDIT_VERSION_CONFLICT`], comes back in
    /// [`fav::FavoriteEditReply::ret`]. Sent once: when the reply is lost,
    /// sync and read the item before editing it again.
    pub async fn favorites_edit(&self, id: u32, xml: &str) -> Result<fav::FavoriteEditReply> {
        let xml = xml.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    fav::MODIFY_CGI,
                    Cow::Borrowed(fav::MODIFY_PATH),
                    fav::edit_request(state, id, &xml)?,
                ))
            },
            |_, raw| fav::decode_edit(&raw),
        )
        .await
    }

    /// Ask whether up to [`fav::CHECK_LIMIT`] files are already on the
    /// Favorites CDN (CGI 8756), as the official client does before it
    /// uploads a picture's or video's files. A found file comes back with its
    /// CDN file ID and key and need not be uploaded. A refused request is a
    /// [`crate::ServiceRejected`] with [`crate::Service::Favorites`].
    pub async fn favorites_check_fast_upload(
        &self,
        checks: &[fav::FavoriteFastUploadCheck],
    ) -> Result<Vec<fav::FavoriteFastUploadResult>> {
        let checks = checks.to_vec();
        self.account_single_rpc(
            move |state| {
                Ok((
                    fav::CHECK_CGI,
                    Cow::Borrowed(fav::CHECK_PATH),
                    fav::check_request(state, &checks)?,
                ))
            },
            |_, raw| fav::decode_check(&raw),
        )
        .await
    }
}
