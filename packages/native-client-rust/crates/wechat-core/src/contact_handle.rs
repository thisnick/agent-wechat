//! Account-bound contact API: the contact list, live lookup and discovery,
//! friend requests, removal, privacy, remark and label changes, metadata
//! refreshes and avatars. Most methods call the one `Core` operation that does
//! the work, which keeps its own account guard and thread; `update` builds its
//! mutation here and `mutation_by_key` reads the store directly.
pub use crate::runtime::contact_requests::ContactRemarkImage;
use crate::runtime::contact_requests::{ContactFlag, ContactMutation};
use crate::*;
use anyhow::{bail, ensure, Context, Result};
use serde_json::Value;
use std::sync::Arc;
use wechat_error::codes;
use wechat_profile::CachedBytes;
use wechat_store::Operation;

/// Contact operations bound to one account name. Mutations return the contact or
/// metadata operation, which the existing operation APIs report on.
#[derive(Clone)]
pub struct ContactAccount {
    core: Arc<Core>,
    account: String,
}
impl Core {
    /// Bind contact operations to one account without starting work. Unlike
    /// `stickers`, this does not check that the account exists: each operation
    /// checks it at the step it always has, after the input checks that come
    /// first, so an unknown account and a bad input get the same error as before.
    pub fn contact_account(self: &Arc<Self>, account: &str) -> ContactAccount {
        ContactAccount {
            core: self.clone(),
            account: account.into(),
        }
    }
}
impl ContactAccount {
    /// Run a read on the account's read pool.
    async fn read<T: Send + 'static>(
        &self,
        query: impl FnOnce(&Core, &str) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let account = self.account.clone();
        self.core
            .read(&self.account, move |core| query(core, &account))
            .await
    }
    /// List one page of cached people, with privacy where it is known, and the
    /// read's timings.
    pub async fn list(&self, query: CatalogQuery) -> Result<(Value, ReadTimings)> {
        let account = self.account.clone();
        self.core
            .read_timed(&self.account, move |core| {
                core.catalog_page(&account, "contacts", None, &query)
            })
            .await
    }
    /// Read one cached person with their current version.
    pub async fn get(&self, id: &str) -> Result<Value> {
        let id = id.to_owned();
        self.read(move |core, account| core.catalog_item(account, "contacts", &id))
            .await
    }
    /// Look up one or two contacts live on WeChat without saving the result.
    pub async fn lookup(&self, ids: Vec<String>) -> Result<Value> {
        self.core.lookup_contacts(&self.account, ids).await
    }
    /// Search WeChat once and return a session-bound recipient reference. A
    /// WeCom (`@openim`) query is looked up in `group`, an `@chatroom` it is a
    /// member of, or with the ticket saved for that person.
    pub async fn search(&self, query: &str, group: Option<&str>) -> Result<Value> {
        self.core.search_contacts(&self.account, query, group).await
    }
    /// List saved request conversations.
    pub async fn requests(&self, query: ContactRequestQuery) -> Result<Value> {
        self.read(move |core, account| core.contact_requests(account, &query))
            .await
    }
    /// Read one request conversation and its current version.
    pub async fn request(&self, id: &str) -> Result<Value> {
        let id = id.to_owned();
        self.read(move |core, account| core.contact_request(account, &id))
            .await
    }
    /// Send one friend request using a recipient reference from `search` or a
    /// received contact card.
    pub async fn send_request(
        &self,
        key: &str,
        recipient_ref: String,
        message: String,
        privacy: Option<ContactPrivacySettings>,
    ) -> Result<Operation> {
        let action = ContactMutation::SendRequest {
            recipient_ref,
            message,
            privacy,
        };
        self.core.mutate_contact(&self.account, action, key).await
    }
    /// Accept exactly the inspected version of an incoming request.
    pub async fn accept_request(
        &self,
        key: &str,
        id: String,
        expected_version: String,
        privacy: Option<ContactPrivacySettings>,
    ) -> Result<Operation> {
        let action = ContactMutation::AcceptRequest {
            id,
            expected_version,
            privacy,
        };
        self.core.mutate_contact(&self.account, action, key).await
    }
    /// Delete a request conversation's local history; WeChat is not told.
    pub async fn delete_request(
        &self,
        key: &str,
        id: String,
        expected_version: String,
    ) -> Result<Operation> {
        let action = ContactMutation::DeleteRequest {
            id,
            expected_version,
        };
        self.core.mutate_contact(&self.account, action, key).await
    }
    /// Remove a contact, keeping the chat history.
    pub async fn remove(&self, key: &str, username: String) -> Result<Operation> {
        let action = ContactMutation::RemoveContact { username };
        self.core.mutate_contact(&self.account, action, key).await
    }
    /// Change a contact's relationship privacy, remark, description, labels,
    /// star or block against its version, one of them per request. The input is checked
    /// before the account.
    pub async fn update(
        &self,
        key: &str,
        username: &str,
        update: ContactUpdate,
    ) -> Result<Operation> {
        if let Some(Some(text)) = &update.remark {
            let text = text.trim();
            ensure!(
                text.len() <= wechat_protocol::MAX_CONTACT_REMARK_BYTES
                    && !text.chars().any(char::is_control),
                codes::INVALID_CONTACT_INPUT
            );
        }
        // Like the official editor, outer whitespace is not part of the text,
        // and an empty text clears it.
        let trimmed = |text: Option<String>| {
            text.map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty())
        };
        // Text from Windows ends its lines with CRLF.
        let description = update
            .description
            .map(|text| trimmed(text.map(|text| text.replace("\r\n", "\n"))));
        if let Some(Some(text)) = &description {
            wechat_protocol::validate_contact_description(text)?;
        }
        // Privacy, remark, description, labels, star and block use different WeChat
        // requests, and one mutation submits exactly one request.
        let changes = [
            update.privacy.is_some(),
            update.remark.is_some(),
            description.is_some(),
            update.label_ids.is_some(),
            update.starred.is_some(),
            update.blocked.is_some(),
        ];
        ensure!(
            changes.iter().filter(|change| **change).count() <= 1,
            codes::ONE_CONTACT_CHANGE_PER_REQUEST
        );
        if let Some(ids) = &update.label_ids {
            // Refuses ID 0 and repeated IDs.
            wechat_protocol::contact_labels::join_label_ids(ids)?;
        }
        let username = username.to_owned();
        let expected_version = update.expected_version;
        let action = if let Some(privacy) = update.privacy {
            ContactMutation::UpdatePrivacy {
                username,
                privacy,
                expected_version,
            }
        } else if let Some(remark) = update.remark {
            ContactMutation::UpdateRemark {
                username,
                remark: trimmed(remark),
                expected_version,
            }
        } else if let Some(description) = description {
            ContactMutation::UpdateDescription {
                username,
                description,
                expected_version,
            }
        } else if let Some(label_ids) = update.label_ids {
            ContactMutation::SetLabels {
                username,
                label_ids,
                expected_version,
            }
        } else if let Some((flag, on)) = update
            .starred
            .map(|on| (ContactFlag::Star, on))
            .or(update.blocked.map(|on| (ContactFlag::Block, on)))
        {
            ContactMutation::SetContactFlag {
                username,
                flag,
                on,
                expected_version: Some(expected_version),
            }
        } else {
            bail!(codes::NO_CONTACT_CHANGE)
        };
        self.core.mutate_contact(&self.account, action, key).await
    }
    /// Find a contact mutation by the idempotency key it was submitted with.
    /// It takes no account guard and runs on a blocking thread.
    pub async fn mutation_by_key(&self, key: &str) -> Result<Option<Operation>> {
        let core = self.core.clone();
        let account = self.account.clone();
        let key = key.to_owned();
        let found = tokio::task::spawn_blocking(move || {
            core.store.contact_mutation_by_key(&account, &key, None)
        })
        .await
        .context("account worker stopped")??;
        Ok(found.map(|stored| stored.operation))
    }
    /// Start a metadata operation that fetches one contact from WeChat.
    pub fn refresh(&self, contact_id: String) -> Result<Operation> {
        self.core
            .start_metadata(&self.account, MetadataAction::Contact { contact_id })
    }
    /// Start a metadata operation that fetches one contact's latest avatar, with
    /// the group that gives an OpenIM member context.
    pub fn refresh_avatar(&self, contact_id: String, room_id: Option<String>) -> Result<Operation> {
        self.core.start_metadata(
            &self.account,
            MetadataAction::Avatar {
                contact_id,
                room_id,
            },
        )
    }
    /// The account's contact labels as saved in the profile.
    pub async fn labels(&self) -> Result<Value> {
        self.read(|core, account| core.contact_labels_page(account))
            .await
    }
    /// Start a metadata operation that fetches the account's contact labels
    /// from WeChat and rewrites the profile's list.
    pub fn refresh_labels(&self) -> Result<Operation> {
        self.core
            .start_metadata(&self.account, MetadataAction::ContactLabels {})
    }
    /// Create a contact label, or return the one that already has the name.
    /// The finished operation's result carries the label's ID and name, and
    /// `reused` when it already existed.
    pub async fn create_label(&self, name: String) -> Result<Operation> {
        wechat_protocol::contact_labels::validate_label_name(&name)?;
        self.mutate_label(ContactMutation::CreateLabel { name })
            .await
    }
    /// Rename a saved contact label.
    pub async fn rename_label(&self, label_id: u32, name: String) -> Result<Operation> {
        wechat_protocol::contact_labels::validate_label_name(&name)?;
        self.mutate_label(ContactMutation::RenameLabel { label_id, name })
            .await
    }
    /// Delete a saved contact label; it no longer shows on any contact.
    pub async fn delete_label(&self, label_id: u32) -> Result<Operation> {
        self.mutate_label(ContactMutation::DeleteLabel { label_id })
            .await
    }
    /// Admit a label edit. Label edits take no idempotency key: each request
    /// is its own operation, admitted under a new key, so a lost reply still
    /// stops at `needs_review` and is never sent again.
    async fn mutate_label(&self, action: ContactMutation) -> Result<Operation> {
        let key = uuid::Uuid::new_v4().to_string();
        self.core.mutate_contact(&self.account, action, &key).await
    }
    /// Start a metadata operation that syncs the contact list, up to `max_pages` pages.
    pub fn sync(&self, max_pages: u32) -> Result<Operation> {
        self.core
            .start_metadata(&self.account, MetadataAction::ContactSync { max_pages })
    }
    /// Read a contact's or group's cached avatar; never downloads one.
    pub async fn avatar(&self, id: &str) -> Result<CachedBytes> {
        let id = id.to_owned();
        self.read(move |core, account| core.avatar(account, &id))
            .await
    }
    /// Download the private image this account added to a contact's remark.
    pub async fn remark_image(&self, username: &str) -> Result<ContactRemarkImage> {
        self.core
            .contact_remark_image(&self.account, username)
            .await
    }
    /// The contact's `remarkImageRevision`, without downloading the image.
    pub async fn remark_image_revision(&self, username: &str) -> Result<String> {
        self.core
            .contact_remark_image_revision(&self.account, username)
            .await
    }
    /// Set or replace a contact's private remark image and return the contact.
    pub async fn set_remark_image(&self, username: &str, source: Vec<u8>) -> Result<Value> {
        self.core
            .set_contact_remark_image(&self.account, username, source)
            .await
    }
    /// Remove a contact's private remark image and return the contact.
    pub async fn remove_remark_image(&self, username: &str) -> Result<Value> {
        self.core
            .remove_contact_remark_image(&self.account, username)
            .await
    }
    /// Read the avatar a saved contact-card message advertises, downloading and
    /// caching it when it is not stored locally.
    pub async fn card_avatar(&self, message_id: &str) -> Result<CachedBytes> {
        self.core
            .message_card_avatar(&self.account, message_id)
            .await
    }
}
