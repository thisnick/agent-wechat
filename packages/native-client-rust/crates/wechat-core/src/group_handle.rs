//! Account-bound group API: saved groups and members, live member lookups,
//! refreshes and group changes. Each method keeps the guard and thread its
//! operation has always used.
use crate::*;
use anyhow::Result;
use serde_json::Value;
use std::sync::Arc;
use wechat_store::Operation;

/// Whether repeating this group change leaves the same result: a remark, save
/// to Contacts, own display name, mute, pin, fold or clearing the announcement
/// sets a value, and a repeat posts nothing new. Such a change needs no
/// idempotency key, and a lost reply can simply be retried.
pub fn group_change_is_repeatable(action: &GroupMutation) -> bool {
    matches!(
        action,
        GroupMutation::Remark { .. }
            | GroupMutation::SaveToContacts { .. }
            | GroupMutation::MyName { .. }
            | GroupMutation::Mute { .. }
            | GroupMutation::Pin { .. }
            | GroupMutation::Fold { .. }
            | GroupMutation::ClearAnnouncement { .. }
    )
}

/// Group operations bound to one account.
///
/// Unlike [`Core::stickers`], binding does not look the account up. Some
/// group operations check their input, or whether the daemon is stopping,
/// before they check the account, so an unknown account keeps getting the
/// same response: each operation checks the account where it always has.
#[derive(Clone)]
pub struct GroupAccount {
    core: Arc<Core>,
    account: String,
}
impl Core {
    /// Bind group operations to one account without starting work.
    pub fn groups(self: &Arc<Self>, account: &str) -> GroupAccount {
        GroupAccount {
            core: self.clone(),
            account: account.into(),
        }
    }
}
impl GroupAccount {
    /// One page of the saved groups, read through the read pool (which holds
    /// the account guard while it takes the snapshot, or for the whole read
    /// when no parallel snapshot is available), with how long the read waited
    /// and ran.
    pub async fn list(&self, query: CatalogQuery) -> Result<(Value, ReadTimings)> {
        let account = self.account.clone();
        self.core
            .read_timed(&self.account, move |core| {
                core.catalog_page(&account, "groups", None, &query)
            })
            .await
    }
    /// One saved group with its cached details, mention permissions and your
    /// display name in it, read from a request snapshot.
    pub async fn get(&self, id: &str) -> Result<Value> {
        let account = self.account.clone();
        let id = id.to_owned();
        self.core
            .read(&self.account, move |core| core.group_info(&account, &id))
            .await
    }
    /// One page of a group's saved members, read from a request snapshot.
    pub async fn members(&self, id: &str, query: CatalogQuery) -> Result<Value> {
        let account = self.account.clone();
        let id = id.to_owned();
        self.core
            .read(&self.account, move |core| {
                core.catalog_page(&account, "members", Some(&id), &query)
            })
            .await
    }
    /// One saved member of a group, read from a request snapshot.
    pub async fn member(&self, id: &str, username: &str) -> Result<Value> {
        let account = self.account.clone();
        let id = id.to_owned();
        let username = username.to_owned();
        self.core
            .read(&self.account, move |core| {
                core.group_member(&account, &id, &username)
            })
            .await
    }
    /// Fetch a group's member list live from WeChat, from a known member-list
    /// `version`, without saving it. The request holds the account guard.
    pub async fn lookup(&self, id: &str, version: u32) -> Result<Value> {
        self.core.lookup_room(&self.account, id, version).await
    }
    /// Fetch a joined group's invite QR code live from WeChat. Nothing is saved.
    pub async fn qr_code(&self, id: &str) -> Result<crate::GroupQrImage> {
        self.core.group_qr_code(&self.account, id).await
    }
    /// Make a member an administrator of a joined group, or take the role
    /// away, and return the group's administrators as WeChat then lists them.
    /// Nothing is sent when the member already is as asked.
    pub async fn set_administrator(
        &self,
        id: &str,
        member: &str,
        administrator: bool,
    ) -> Result<crate::GroupAdministrators> {
        self.core
            .set_group_administrator(&self.account, id, member, administrator)
            .await
    }
    /// Set whether new members of a joined group need approval, and return
    /// the setting as WeChat then has it. Nothing is sent when it already is
    /// as asked.
    pub async fn set_join_approval(
        &self,
        id: &str,
        required: bool,
    ) -> Result<crate::GroupJoinApproval> {
        self.core
            .set_group_join_approval(&self.account, id, required)
            .await
    }
    /// The messages pinned in a joined group, read live from WeChat and saved
    /// in the profile.
    pub async fn pins(&self, id: &str) -> Result<crate::GroupPinList> {
        self.core.group_pins(&self.account, id).await
    }
    /// Pin a stored message for every member of its group, and return its pin.
    /// A message that is already pinned is returned without a request, and a
    /// full group is a [`crate::GroupPinLimit`] unless `request` allows
    /// replacing its earliest pin.
    pub async fn pin_message(
        &self,
        id: &str,
        request: &crate::GroupPinRequest,
    ) -> Result<crate::GroupPin> {
        self.core
            .pin_group_message(&self.account, id, request)
            .await
    }
    /// Remove a pin, named by its ID in the list, for every member of the
    /// group, and return the pin that was removed.
    pub async fn unpin_message(&self, id: &str, pin_id: u32) -> Result<crate::GroupPin> {
        self.core
            .unpin_group_message(&self.account, id, pin_id)
            .await
    }
    /// Start an operation that asks WeChat for one group's latest details.
    pub fn refresh(&self, id: &str) -> Result<Operation> {
        self.core.start_metadata(
            &self.account,
            MetadataAction::Group {
                group_id: id.into(),
            },
        )
    }
    /// Start an operation that asks WeChat for one group's member list, from
    /// a known member-list `version`.
    pub fn refresh_members(&self, id: &str, version: u32) -> Result<Operation> {
        self.core.start_metadata(
            &self.account,
            MetadataAction::Members {
                group_id: id.into(),
                version,
            },
        )
    }
    /// Start an operation that reads up to `max_pages` pages of the account's
    /// groups from WeChat.
    pub fn sync(&self, max_pages: u32) -> Result<Operation> {
        self.core
            .start_metadata(&self.account, MetadataAction::GroupSync { max_pages })
    }
    /// Admit one group or chat change under its idempotency key and start its
    /// single attempt. Repeating a key with the same change returns the
    /// operation it first created.
    pub async fn mutate(&self, action: GroupMutation, key: &str) -> Result<Operation> {
        self.core.mutate_group(&self.account, action, key).await
    }
}
