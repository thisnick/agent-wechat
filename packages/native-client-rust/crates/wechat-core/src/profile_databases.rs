//! Add an official database that an existing profile does not have yet, such
//! as `emoticon/emoticon.db` or `favorite/favorite.db`, and keep the account's
//! protected key manifest in step with it.
use crate::Core;
use anyhow::Result;

/// Creates one missing official database keyed with the account database
/// password and returns its key; for example
/// `wechat_profile::apply_initialize_favorites`.
pub(crate) type CreateDatabase = fn(
    &wechat_profile::ProfileLocation,
    &wechat_profile::KeyFile,
    &[u8],
    &wechat_profile::WriteOptions,
) -> wechat_profile::Result<wechat_profile::DatabaseKey>;

impl Core {
    /// Verify ownership, ensure `message/biz_message_0.db` exists and is keyed
    /// when `peer` routes to the business message shard, and load the profile
    /// location and key manifest.
    pub(crate) fn message_write_profile(
        &self,
        account: &str,
        intent: &str,
        peer: Option<&str>,
    ) -> Result<(
        wechat_profile::WriteOptions,
        wechat_profile::ProfileLocation,
        wechat_profile::KeyFile,
    )> {
        let options = self.write_options(account, intent)?;
        if let Some(peer) = peer {
            self.ensure_biz_message_database_for_peer(account, intent, peer)?;
        }
        let (location, keys) = self.profile_location_keys(account)?;
        Ok((options, location, keys))
    }

    /// Make sure `message/biz_message_0.db` exists and is keyed when `peer`
    /// routes to the business message shard. No-op for ordinary peers.
    pub(crate) fn ensure_biz_message_database_for_peer(
        &self,
        account: &str,
        intent: &str,
        peer: &str,
    ) -> Result<()> {
        if !wechat_profile::is_business_message_peer(peer) {
            return Ok(());
        }
        self.ensure_profile_database(
            account,
            intent,
            wechat_profile::BIZ_MESSAGE_DATABASE,
            wechat_profile::apply_initialize_biz_messages,
        )
    }

    /// Make sure the profile has the database at `relative` (under
    /// `db_storage`) and that the key manifest holds its key. A missing file is
    /// created with `create` and its key published; a file published before its
    /// key (a crash in between) is admitted with keys derived again from the
    /// accepted password. A present file is never replaced, and no new password
    /// is inferred.
    pub(crate) fn ensure_profile_database(
        &self,
        account: &str,
        intent: &str,
        relative: &str,
        create: CreateDatabase,
    ) -> Result<()> {
        let (location, mut keys) = self.profile_location_keys(account)?;
        if location.root().join("db_storage").join(relative).exists() {
            if !keys.databases.contains_key(relative) {
                // Verify the accepted password against every existing database.
                self.write_options(account, intent)?;
                let state = self.account_state(account)?;
                let mut derived = wechat_profile::keys_from_password(
                    location,
                    &state.database_password,
                    wechat_profile::ReadOptions {
                        stopped_or_consistent_snapshot: true,
                        ..Default::default()
                    },
                )?;
                derived.image_dat = keys.image_dat;
                self.publish_profile_keys(account, &derived)?;
            }
            return Ok(());
        }
        let options = self.write_options(account, intent)?;
        let state = self.account_state(account)?;
        let key = create(&location, &keys, &state.database_password, &options)?;
        keys.databases.insert(relative.into(), key);
        self.publish_profile_keys(account, &keys)
    }

    fn publish_profile_keys(&self, account: &str, keys: &wechat_profile::KeyFile) -> Result<()> {
        let target = self
            .store
            .root
            .join("accounts")
            .join(account)
            .join("agent")
            .join(format!(
                "profile-keys-derived-{}.json",
                uuid::Uuid::new_v4()
            ));
        keys.write_new(&target)?;
        self.store.set_keys_file(account, &target)?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "biz_message_routing_tests.rs"]
mod biz_message_routing_tests;
