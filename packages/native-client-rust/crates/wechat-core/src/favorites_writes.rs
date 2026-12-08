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
//! nothing, and adding or removing a tag again changes nothing. A name to add
//! that no stored tag has is looked up on the tag stream first, in the same
//! step, so a tag an earlier attempt created whose reply was lost is reused
//! instead of created twice.
//!
//! The profile is changed only as far as the reply confirms it, as the
//! official client does: confirmed deleted items and tags are removed, and
//! tags the server returns are stored. If that local write fails after WeChat
//! applied the change, the result still says it was applied and names the
//! local failure; the next sync brings the profile up to date. Everything
//! else, such as an item's new tag list, arrives with the sync that follows
//! every request that was sent (scene `notified`, as the server's notice of
//! the change would start it).
use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use ts_rs::TS;
use wechat_protocol::favorites::{
    favorite_web_address, safe_xml_text, FavoriteAddItem, FavoriteChangeReply,
    FavoriteChangeResult, FavoriteTagBinding, FavoriteTagOperation, FavoriteTagRename,
    TAG_NAME_LIMIT,
};

static FAVORITE_ADD_SEQUENCE: AtomicU64 = AtomicU64::new(1);

/// Input for adding a new item to Favorites (`addfavitem`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FavoriteAddInput {
    /// A plain-text favorite (`type="1"`).
    Text {
        /// Plain text body (1 to 8192 UTF-8 bytes).
        text: String,
    },
    /// A web-link favorite (`type="5"`).
    Link {
        /// Link title (1 to 256 UTF-8 bytes).
        title: String,
        /// External HTTP(S) URL.
        url: String,
    },
}

/// Result of adding one Favorites item.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteAddResult {
    /// New favorite ID returned by WeChat.
    pub id: u32,
    /// Whether the add was applied.
    pub outcome: FavoriteChangeOutcome,
    /// Service error code when rejected.
    pub service_code: Option<i32>,
}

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
    /// Why the profile could not be updated after WeChat applied the change;
    /// null when it was, or when nothing needed storing. The next sync
    /// updates it.
    pub profile_error: Option<String>,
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
    /// Why the tags WeChat created could not be stored in the profile; null
    /// when they were. The next sync stores them.
    pub profile_error: Option<String>,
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
        profile_error: None,
    }
}

/// True when a failed request stopped before it was handed to transport.
fn not_sent(error: &anyhow::Error) -> bool {
    error.is::<wechat_protocol::NativeRequestNotSubmitted>()
        || codes::UNSUPPORTED_SIMULATOR_OPERATION.is(error)
        || codes::ACCOUNT_RUNTIME_REQUIRED.is(error)
}

/// The error a failed request is reported with. A request that stopped
/// before it was sent keeps its own error, and so does a rejected session; a
/// request the server refused as a whole is `favorite_change_rejected`; any
/// other failure after sending leaves the outcome unknown.
fn change_error(error: anyhow::Error) -> anyhow::Error {
    if not_sent(&error) || authentication_required(&error) {
        error
    } else if wechat_protocol::ServiceRejected::find(&error).is_some() {
        error.context(codes::FAVORITE_CHANGE_REJECTED)
    } else {
        error.context(codes::FAVORITE_CHANGE_UNCERTAIN)
    }
}

/// The code a failed local write after an applied change is reported with.
fn profile_error(result: Result<()>) -> Option<String> {
    result
        .err()
        .map(|error| failure_code(&error, codes::FAVORITE_PROFILE_WRITE_FAILED).to_owned())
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
            move |core, account, _| {
                core.profile_reader(account)?
                    .favorite_item(id)?
                    .context(codes::FAVORITE_NOT_FOUND)?;
                Ok(Prepared::Send(()))
            },
            move |upstream, state, ()| upstream.favorites_delete(state, &[id]),
            move |core, account, (), reply| {
                let mut change = outcome(id, reply.results.first());
                if change.outcome == FavoriteChangeOutcome::Applied {
                    change.profile_error = profile_error(core.store_deletion(account, id));
                }
                change
            },
        )
        .await
    }

    /// Add tags to one favorite and remove tags from it, in one request. The
    /// favorite must be stored. A tag to remove, or one given by ID, must be
    /// stored; a name to add that no stored tag has, even after reading the
    /// tag stream, creates the tag.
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
            move |core, account, call| {
                let tags = core.resolve_favorite_tags(account, id, &add, &remove)?;
                if tags.iter().all(|tag| tag.id != 0) {
                    return Ok(Prepared::Send(tags));
                }
                // A new name may belong to a tag an earlier request created
                // whose reply was lost: read the tag stream, then look again.
                core.read_favorite_tag_stream(account, call)?;
                core.resolve_favorite_tags(account, id, &add, &remove)
                    .map(Prepared::Send)
            },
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
                let profile_error =
                    profile_error(core.store_returned_tags(account, &profile_tags(&reply.tags)));
                FavoriteTagsChange {
                    id,
                    tags: tag_edits(tags, reply),
                    profile_error,
                }
            },
        )
        .await
    }

    /// Rename one stored tag. The new name may have at most 28 characters and
    /// may not be another stored tag's name.
    pub async fn rename_favorite_tag(
        self: &Arc<Self>,
        account: &str,
        id: u32,
        name: String,
    ) -> Result<FavoriteChange> {
        check_new_tag_name(&name)?;
        let wanted = name.clone();
        let rename = FavoriteTagRename { id, name };
        self.favorite_change(
            account,
            move |core, account, call| {
                // WeChat deletes a tag renamed to the name it already has, and
                // the official client sends nothing then, so a repeated rename
                // is applied without a request. Read the tag stream first so
                // the name compared is the server's, even after a rename made
                // elsewhere or one whose reply carried no tag.
                core.read_favorite_tag_stream(account, call)?;
                if core.stored_favorite_tag(account, id)?.name == wanted {
                    return Ok(Prepared::Done(FavoriteChange {
                        id,
                        outcome: FavoriteChangeOutcome::Applied,
                        service_code: None,
                        profile_error: None,
                    }));
                }
                let taken = core
                    .profile_reader(account)?
                    .favorite_tags()?
                    .iter()
                    .any(|tag| tag.id != id && tag.name == wanted);
                ensure!(!taken, codes::INVALID_FAVORITE_TAG);
                Ok(Prepared::Send(()))
            },
            move |upstream, state, ()| upstream.favorites_rename_tags(state, &[rename]),
            move |core, account, (), reply| {
                let mut change = outcome(id, reply.results.first());
                change.profile_error =
                    profile_error(core.store_returned_tags(account, &profile_tags(&reply.tags)));
                change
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
            move |core, account, _| {
                core.stored_favorite_tag(account, id)
                    .map(|_| Prepared::Send(()))
            },
            move |upstream, state, ()| upstream.favorites_delete_tags(state, &[id]),
            move |core, account, (), reply| {
                let mut change = outcome(id, reply.results.first());
                if change.outcome == FavoriteChangeOutcome::Applied {
                    let deleted = wechat_profile::FavoriteTagChange {
                        id,
                        name: String::new(),
                        deleted: true,
                        seq: 0,
                    };
                    change.profile_error =
                        profile_error(core.store_returned_tags(account, &[deleted]));
                }
                change
            },
        )
        .await
    }

    /// Add one text or web-link favorite on WeChat. Sent once; starts a Favorites
    /// sync on completion so the new item appears in the local profile.
    pub async fn add_favorite(
        self: &Arc<Self>,
        account: &str,
        input: FavoriteAddInput,
    ) -> Result<FavoriteAddResult> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| u32::try_from(d.as_secs()).unwrap_or(u32::MAX))
            .unwrap_or(1)
            .max(1);
        let seq = FAVORITE_ADD_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let client_id = format!("{now}{:06}", seq % 1_000_000);
        let item = match input {
            FavoriteAddInput::Text { text } => {
                ensure!(
                    !text.trim().is_empty() && text.len() <= 8192 && safe_xml_text(&text),
                    codes::INVALID_REQUEST
                );
                FavoriteAddItem::Text {
                    client_id,
                    text,
                    created: now,
                }
            }
            FavoriteAddInput::Link { title, url } => {
                ensure!(
                    !title.trim().is_empty() && title.len() <= 256 && safe_xml_text(&title),
                    codes::INVALID_REQUEST
                );
                let address = favorite_web_address(&url)
                    .map_err(|_| anyhow::Error::from(codes::INVALID_REQUEST))?;
                FavoriteAddItem::Link {
                    client_id,
                    title,
                    address,
                    created: now,
                }
            }
        };
        self.favorite_change(
            account,
            move |_, _, _| Ok(Prepared::Send(())),
            move |upstream, state, ()| {
                let id = upstream.favorites_add(state, &item)?;
                Ok(FavoriteChangeReply {
                    results: vec![FavoriteChangeResult { id, ret: Some(0) }],
                    tags: vec![],
                    raw: vec![],
                })
            },
            move |_, _, (), reply| FavoriteAddResult {
                id: reply.results.first().map_or(0, |r| r.id),
                outcome: FavoriteChangeOutcome::Applied,
                service_code: None,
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

    /// Read and store the tag stream from its cursor within a step, up to
    /// [`MAX_PAGES`] pages.
    fn read_favorite_tag_stream(&self, account: &str, call: &mut FavoritesCall) -> Result<()> {
        for _ in 0..MAX_PAGES {
            let (more, _) = self.read_favorite_page(
                account,
                call,
                FavoriteSyncSelector::Tags,
                FavoriteSyncScene::Notified,
            )?;
            if !more {
                break;
            }
        }
        Ok(())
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

    /// Remove a favorite WeChat confirmed deleted from the profile.
    fn store_deletion(&self, account: &str, id: u32) -> Result<()> {
        let (location, keys) = self.profile_location_keys(account)?;
        wechat_profile::apply_favorite_deletions(
            &location,
            &keys,
            &[id],
            &self.write_options(account, CHANGE_INTENT)?,
        )?;
        Ok(())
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

    /// Run one change: check that the profile can be written, `prepare` from
    /// the profile, `submit` once, then `store` what the reply confirms. A
    /// change `prepare` finds already applied returns without a request.
    /// Starts a sync afterwards when the request was sent, as the server's
    /// notice of a change would.
    async fn favorite_change<P, T>(
        self: &Arc<Self>,
        account: &str,
        prepare: impl FnOnce(&Core, &str, &mut FavoritesCall) -> Result<Prepared<P, T>> + Send + 'static,
        submit: impl FnOnce(
                &dyn crate::upstream::Upstream,
                &mut AccountState,
                &P,
            ) -> Result<FavoriteChangeReply>
            + Send
            + 'static,
        store: impl FnOnce(&Core, &str, P, &FavoriteChangeReply) -> T + Send + 'static,
    ) -> Result<T>
    where
        P: Send + 'static,
        T: Send + 'static,
    {
        let sent = Arc::new(AtomicBool::new(false));
        let marker = sent.clone();
        let result = self
            .session_request(account, "favorites", |fence| {
                let core = self.clone();
                let account = account.to_owned();
                async move {
                    core.favorites_step(&account, &fence, move |core, account, call| {
                        // Refuse a change whose result could not be stored
                        // before anything is sent.
                        core.profile_location_keys(account)?;
                        core.write_options(account, CHANGE_INTENT)?;
                        let prepared = match prepare(core, account, call)? {
                            Prepared::Send(prepared) => prepared,
                            Prepared::Done(done) => return Ok(done),
                        };
                        marker.store(true, Ordering::Release);
                        // A failed fence check after the request leaves its
                        // outcome unknown.
                        let reply = call
                            .fetch(core, account, |state| {
                                submit(&*core.account_upstream(account)?, state, &prepared)
                            })
                            .context(codes::FAVORITE_CHANGE_UNCERTAIN)?;
                        let reply = match reply {
                            Ok(reply) => reply,
                            Err(error) => {
                                if not_sent(&error) {
                                    marker.store(false, Ordering::Release);
                                }
                                return Err(change_error(error));
                            }
                        };
                        Ok(store(core, account, prepared, &reply))
                    })
                    .await
                }
            })
            .await;
        if sent.load(Ordering::Acquire) {
            self.start_favorites_sync(account, FavoriteSyncScene::Notified);
        }
        result
    }
}

/// What a change's `prepare` step decided.
enum Prepared<P, T> {
    /// Send the request built from this.
    Send(P),
    /// Nothing needs sending: the change is already applied.
    Done(T),
}

/// Each requested tag's outcome: a tag already stored was applied, and a new
/// one was applied when the reply returned a tag with its name.
fn tag_edits(tags: Vec<ResolvedTag>, reply: &FavoriteChangeReply) -> Vec<FavoriteTagEdit> {
    tags.into_iter()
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
        .collect()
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
