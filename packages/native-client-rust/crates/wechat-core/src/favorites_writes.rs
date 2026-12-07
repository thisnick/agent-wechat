//! Favorites changes: deleting a favorite, adding and removing its tags, and
//! renaming and deleting tags, as the official client sends them.
//!
//! Each change is one request, made with the account lock, the push session's
//! credentials and its session fence, like a sync step. It is sent once and
//! never repeated automatically. When the reply is lost, does not parse, or
//! the session changed while it was in flight, the outcome is unknown
//! (`favorite_change_uncertain`): nothing is written to the profile, and the
//! sync that follows shows what the server holds. The changes need no
//! idempotency key because repeating one is harmless: a second delete finds
//! nothing, adding or removing a tag again changes nothing, and a name to add
//! is matched against the stored tags first, so once the sync has stored a tag
//! the first attempt created, a retry adds that tag instead of creating
//! another.
//!
//! The profile is changed only as far as the reply confirms it, as the
//! official client does: confirmed deleted items and tags are removed, and
//! tags the server returns are stored. Everything else, such as an item's new
//! tag list, arrives with the sync that every change attempt starts (scene
//! `notified`, as the server's notice of the change would start it).
use super::*;
use ts_rs::TS;
use wechat_protocol::favorites::{
    FavoriteChangeReply, FavoriteChangeResult, FavoriteTagBinding, FavoriteTagOperation,
    FavoriteTagRename, TAG_NAME_LIMIT,
};

/// Durable intent of the profile writes a change makes.
const CHANGE_INTENT: &str = "favorites-change";
/// Most tags one change may add and remove together.
const MAX_TAG_EDITS: usize = 50;

/// A tag named in a change: a stored tag's ID, or a tag name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(untagged)]
pub enum FavoriteTagName {
    /// The ID of a stored tag, from `GET /favorite-tags`.
    Id(u32),
    /// A tag name, matched exactly. Adding a name no stored tag has creates
    /// a tag; it may have at most 28 characters.
    Name(String),
}

/// What happened to one favorite or tag of a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FavoriteChangeOutcome {
    /// WeChat made the change.
    Applied,
    /// WeChat refused this favorite or tag; `serviceCode` gives its result.
    Refused,
    /// WeChat accepted the request but did not report this favorite or tag.
    /// The sync that follows shows whether it changed.
    Unconfirmed,
}

/// The outcome of deleting a favorite, or renaming or deleting a tag.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteChange {
    /// Favorite or tag ID.
    pub id: u32,
    /// What happened.
    pub outcome: FavoriteChangeOutcome,
    /// WeChat's result code when it refused the change; null otherwise.
    pub service_code: Option<i32>,
}

/// Whether a tag was added to a favorite or removed from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FavoriteTagAction {
    /// The tag was added.
    Add,
    /// The tag was removed. Removing a tag from its last favorite deletes it.
    Remove,
}

/// One tag added to or removed from a favorite.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteTagEdit {
    /// Tag ID; null for a new tag WeChat did not report back.
    pub id: Option<u32>,
    /// Tag name.
    pub name: String,
    /// Added or removed.
    pub action: FavoriteTagAction,
    /// `applied` when WeChat accepted it, or `unconfirmed` for a new tag WeChat
    /// did not report back. The favorite's tag list updates with the sync
    /// that follows.
    pub outcome: FavoriteChangeOutcome,
}

/// The outcome of adding and removing a favorite's tags.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteTagsChange {
    /// Favorite ID.
    pub id: u32,
    /// Each tag added or removed, adds first, in request order.
    pub tags: Vec<FavoriteTagEdit>,
}

/// One resolved tag of a tag change.
#[derive(Clone)]
struct ResolvedTag {
    /// Stored tag ID, or 0 for a new tag.
    id: u32,
    name: String,
    action: FavoriteTagAction,
}

/// The outcome for `id` from the result the server returned for it.
fn outcome(id: u32, result: Option<&FavoriteChangeResult>) -> FavoriteChange {
    let ret = result
        .filter(|result| result.id == id)
        .and_then(|result| result.ret);
    FavoriteChange {
        id,
        outcome: match ret {
            Some(0) => FavoriteChangeOutcome::Applied,
            Some(_) => FavoriteChangeOutcome::Refused,
            None => FavoriteChangeOutcome::Unconfirmed,
        },
        service_code: ret.filter(|ret| *ret != 0),
    }
}

/// The error a failed request is reported with. A request that stopped
/// before it was sent keeps its own error, and so does a rejected session; a
/// request the server refused as a whole is `favorite_change_rejected`; any
/// other failure after sending leaves the outcome unknown.
fn change_error(error: anyhow::Error) -> anyhow::Error {
    let not_sent = error.is::<wechat_protocol::NativeRequestNotSubmitted>()
        || codes::UNSUPPORTED_SIMULATOR_OPERATION.is(&error)
        || codes::ACCOUNT_RUNTIME_REQUIRED.is(&error);
    if not_sent || authentication_required(&error) {
        error
    } else if wechat_protocol::ServiceRejected::find(&error).is_some() {
        error.context(codes::FAVORITE_CHANGE_REJECTED)
    } else {
        error.context(codes::FAVORITE_CHANGE_UNCERTAIN)
    }
}

fn check_new_tag_name(name: &str) -> Result<()> {
    ensure!(
        (1..=TAG_NAME_LIMIT).contains(&name.chars().count()),
        codes::INVALID_FAVORITE_TAG
    );
    Ok(())
}

impl Core {
    /// Delete one favorite. The favorite must be stored.
    pub async fn delete_favorite(
        self: &Arc<Self>,
        account: &str,
        id: u32,
    ) -> Result<FavoriteChange> {
        self.favorite_change(
            account,
            move |core, account| {
                core.profile_reader(account)?
                    .favorite_item(id)?
                    .context(codes::FAVORITE_NOT_FOUND)?;
                Ok(())
            },
            move |upstream, state, ()| upstream.favorites_delete(state, &[id]),
            move |core, account, (), reply| {
                let change = outcome(id, reply.results.first());
                if change.outcome == FavoriteChangeOutcome::Applied {
                    let (location, keys) = core.profile_location_keys(account)?;
                    wechat_profile::apply_favorite_deletions(
                        &location,
                        &keys,
                        &[id],
                        &core.write_options(account, CHANGE_INTENT)?,
                    )?;
                }
                Ok(change)
            },
        )
        .await
    }

    /// Add tags to one favorite and remove tags from it, in one request. The
    /// favorite must be stored. A tag to remove, or one given by ID, must be
    /// stored; a name to add that no stored tag has creates the tag.
    pub async fn update_favorite_tags(
        self: &Arc<Self>,
        account: &str,
        id: u32,
        add: Vec<FavoriteTagName>,
        remove: Vec<FavoriteTagName>,
    ) -> Result<FavoriteTagsChange> {
        ensure!(
            (1..=MAX_TAG_EDITS).contains(&(add.len() + remove.len())),
            codes::INVALID_FAVORITE_TAG
        );
        self.favorite_change(
            account,
            move |core, account| core.resolve_favorite_tags(account, id, &add, &remove),
            move |upstream, state, tags: &Vec<ResolvedTag>| {
                let bindings: Vec<_> = tags
                    .iter()
                    .map(|tag| FavoriteTagBinding {
                        item: id,
                        tag: tag.id,
                        name: tag.name.clone(),
                        operation: match tag.action {
                            FavoriteTagAction::Add => FavoriteTagOperation::Bind,
                            FavoriteTagAction::Remove => FavoriteTagOperation::Unbind,
                        },
                    })
                    .collect();
                upstream.favorites_bind_tags(state, &bindings)
            },
            move |core, account, tags, reply| {
                core.store_returned_tags(account, &profile_tags(&reply.tags))?;
                let edits = tags
                    .into_iter()
                    .map(|tag| {
                        let id = if tag.id == 0 {
                            reply
                                .tags
                                .iter()
                                .find(|created| !created.deleted && created.name == tag.name)
                                .map(|created| created.id)
                        } else {
                            Some(tag.id)
                        };
                        FavoriteTagEdit {
                            id,
                            outcome: if id.is_some() {
                                FavoriteChangeOutcome::Applied
                            } else {
                                FavoriteChangeOutcome::Unconfirmed
                            },
                            name: tag.name,
                            action: tag.action,
                        }
                    })
                    .collect();
                Ok(FavoriteTagsChange { id, tags: edits })
            },
        )
        .await
    }

    /// Rename one stored tag. The new name may have at most 28 characters.
    pub async fn rename_favorite_tag(
        self: &Arc<Self>,
        account: &str,
        id: u32,
        name: String,
    ) -> Result<FavoriteChange> {
        check_new_tag_name(&name)?;
        let rename = FavoriteTagRename { id, name };
        self.favorite_change(
            account,
            move |core, account| core.stored_favorite_tag(account, id).map(|_| ()),
            move |upstream, state, ()| upstream.favorites_rename_tags(state, &[rename]),
            move |core, account, (), reply| {
                core.store_returned_tags(account, &profile_tags(&reply.tags))?;
                Ok(outcome(id, reply.results.first()))
            },
        )
        .await
    }

    /// Delete one stored tag. WeChat removes it from every favorite.
    pub async fn delete_favorite_tag(
        self: &Arc<Self>,
        account: &str,
        id: u32,
    ) -> Result<FavoriteChange> {
        self.favorite_change(
            account,
            move |core, account| core.stored_favorite_tag(account, id).map(|_| ()),
            move |upstream, state, ()| upstream.favorites_delete_tags(state, &[id]),
            move |core, account, (), reply| {
                let change = outcome(id, reply.results.first());
                if change.outcome == FavoriteChangeOutcome::Applied {
                    let deleted = wechat_profile::FavoriteTagChange {
                        id,
                        name: String::new(),
                        deleted: true,
                        seq: 0,
                    };
                    core.store_returned_tags(account, &[deleted])?;
                }
                Ok(change)
            },
        )
        .await
    }

    /// The stored tag with this ID.
    fn stored_favorite_tag(&self, account: &str, id: u32) -> Result<wechat_profile::FavoriteTag> {
        self.profile_reader(account)?
            .favorite_tags()?
            .into_iter()
            .find(|tag| id != 0 && tag.id == id)
            .context(codes::FAVORITE_TAG_NOT_FOUND)
    }

    /// The tags of a tag change, adds first, each once, matched against the
    /// stored tags.
    fn resolve_favorite_tags(
        &self,
        account: &str,
        item: u32,
        add: &[FavoriteTagName],
        remove: &[FavoriteTagName],
    ) -> Result<Vec<ResolvedTag>> {
        let reader = self.profile_reader(account)?;
        reader
            .favorite_item(item)?
            .context(codes::FAVORITE_NOT_FOUND)?;
        let stored = reader.favorite_tags()?;
        let mut resolved: Vec<ResolvedTag> = vec![];
        let requested = add
            .iter()
            .map(|tag| (tag, FavoriteTagAction::Add))
            .chain(remove.iter().map(|tag| (tag, FavoriteTagAction::Remove)));
        for (tag, action) in requested {
            let found = stored.iter().find(|candidate| match tag {
                FavoriteTagName::Id(id) => *id != 0 && candidate.id == *id,
                FavoriteTagName::Name(name) => candidate.name == *name,
            });
            let tag = match (found, tag, action) {
                (Some(found), _, _) => ResolvedTag {
                    id: found.id,
                    name: found.name.clone(),
                    action,
                },
                (None, FavoriteTagName::Name(name), FavoriteTagAction::Add) => {
                    check_new_tag_name(name)?;
                    ResolvedTag {
                        id: 0,
                        name: name.clone(),
                        action,
                    }
                }
                (None, _, _) => bail!(codes::FAVORITE_TAG_NOT_FOUND),
            };
            let same = |other: &ResolvedTag| {
                if tag.id == 0 {
                    other.id == 0 && other.name == tag.name
                } else {
                    other.id == tag.id
                }
            };
            match resolved.iter().find(|other| same(other)) {
                // Adding and removing the same tag at once is refused.
                Some(other) => ensure!(other.action == tag.action, codes::INVALID_FAVORITE_TAG),
                None => resolved.push(tag),
            }
        }
        Ok(resolved)
    }

    /// Store tags a tag request returned, or a confirmed tag deletion,
    /// without moving the tag cursor.
    fn store_returned_tags(
        &self,
        account: &str,
        changes: &[wechat_profile::FavoriteTagChange],
    ) -> Result<()> {
        if changes.is_empty() {
            return Ok(());
        }
        let (location, keys) = self.profile_location_keys(account)?;
        wechat_profile::apply_favorite_tags(
            &location,
            &keys,
            changes,
            &self.write_options(account, CHANGE_INTENT)?,
        )?;
        Ok(())
    }

    /// Run one change: `prepare` from the profile, `submit` once, then
    /// `store` what the reply confirms. Starts a sync afterwards whatever
    /// happened, as the server's notice of a change would.
    async fn favorite_change<P, T>(
        self: &Arc<Self>,
        account: &str,
        prepare: impl FnOnce(&Core, &str) -> Result<P> + Send + 'static,
        submit: impl FnOnce(
                &dyn crate::upstream::Upstream,
                &mut AccountState,
                &P,
            ) -> Result<FavoriteChangeReply>
            + Send
            + 'static,
        store: impl FnOnce(&Core, &str, P, &FavoriteChangeReply) -> Result<T> + Send + 'static,
    ) -> Result<T>
    where
        P: Send + 'static,
        T: Send + 'static,
    {
        let result = self
            .session_request(account, "favorites", |fence| {
                let core = self.clone();
                let account = account.to_owned();
                async move {
                    core.favorites_step(&account, &fence, move |core, account, call| {
                        let prepared = prepare(core, account)?;
                        // A failed fence check after the request leaves its
                        // outcome unknown.
                        let reply = call
                            .fetch(core, account, |state| {
                                submit(&*core.account_upstream(account)?, state, &prepared)
                            })
                            .context(codes::FAVORITE_CHANGE_UNCERTAIN)?;
                        let reply = match reply {
                            Ok(reply) => reply,
                            Err(error) => return Err(change_error(error)),
                        };
                        store(core, account, prepared, &reply)
                    })
                    .await
                }
            })
            .await;
        self.start_favorites_sync(account, FavoriteSyncScene::Notified);
        result
    }
}

/// Tags a reply returned, as the profile stores them.
fn profile_tags(
    tags: &[wechat_protocol::favorites::FavoriteTagChange],
) -> Vec<wechat_profile::FavoriteTagChange> {
    tags.iter()
        .map(|tag| wechat_profile::FavoriteTagChange {
            id: tag.id,
            name: tag.name.clone(),
            deleted: tag.deleted,
            seq: tag.seq,
        })
        .collect()
}

#[cfg(test)]
#[path = "favorites_writes_tests.rs"]
mod tests;
