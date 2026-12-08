//! Account-owned Favorites reads (CGI 438 `getfavinfo`, 400 `favsync` and 402
//! `batchgetfavitem`). None of them changes anything on the server.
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
}
