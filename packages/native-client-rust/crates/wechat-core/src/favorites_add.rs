//! Adding a chat message to Favorites, as the official client does when a
//! message is added from its menu.
//!
//! The message is read from the official profile and turned into the
//! client's `<favitem>` XML. The official client first looks the message up
//! by its source ID: when a favorite with a server ID already has it, only
//! that favorite's time moves (CGI 426), so adding again is harmless. When a
//! row without a server ID has it, an earlier add's outcome is unknown, and
//! the add is sent again with that row's client ID (its row ID and time).
//! The official client's own retries keep the client ID too, and the server
//! appears to use it to find a repeat (inferred, not verified). When the user
//! adds such a message again, the official client first sets the row's time
//! to now, which gives a new client ID; this daemon keeps the stored one, so
//! every repeat of a pending add is the same request. Otherwise a new row is
//! stored, as the official client stores it, before the add (CGI 401) is
//! sent. Adds of one account run one at a time, as the official client keeps
//! the messages it is adding in a set, so two concurrent adds of a message
//! never make two favorites. That is why adding needs no idempotency key.
//!
//! The request is made like every Favorites change: with the account lock,
//! the push session's credentials and its session fence, checked after the
//! request and before the answer is stored. It is sent once. When its outcome
//! is unknown, one Favorites sync runs in the same request: if the favorite
//! arrived, the add is reported applied; otherwise it is reported
//! unconfirmed and the row stays pending, so a later add sends it again with
//! the same client ID, as the official client's retry does. A favorite that
//! arrives by sync replaces the pending row of its message, so it is never
//! listed twice. After every other
//! request that was sent, a sync starts in the background, as the server's
//! notice of the change would start it.
//!
//! Texts, links, locations, pictures and videos are supported. A picture's
//! or video's files go to the Favorites CDN first; see
//! `favorites_add_media.rs`.
//!
//! A piece of text can also be added on its own, from no chat, as the
//! official client's `favorites::create_notes` call adds it: a text favorite
//! of source type 6 whose source ID is the MD5 of the text. Adding the same
//! text again finds that favorite by its source ID and moves its time, the
//! same way as a message.
//!
//! A note of plain text is added like the official note editor creates one:
//! a note favorite (type 18) whose body file goes to the Favorites CDN
//! first; see `favorites_add_note.rs`.
use super::*;
use crate::downloads::{
    MSG_TYPE_APP, MSG_TYPE_IMAGE, MSG_TYPE_LOCATION, MSG_TYPE_RECALLED_SYS, MSG_TYPE_TEXT,
    MSG_TYPE_VIDEO,
};
use ts_rs::TS;
use wechat_protocol::favorites::{
    favorite_data_id, FavoriteAddReply, FavoriteAddRequest, FavoriteChatItem, FavoriteLinkContent,
    FavoriteLocationContent, FavoriteMediaContent, FavoriteMessageContent, FavoriteMessageSource,
    FavoriteTextItem, FavoriteTouchReply, ADD_MISSING_FILES,
};

#[path = "favorites_add_media.rs"]
mod media;
use media::FavoriteMediaBytes;
pub(super) use media::{found_file, video_seconds};

#[path = "favorites_add_note.rs"]
mod note;
use super::note_media::{PreparedNoteBlock, PreparedNoteMedia};
pub(super) use note::{check_note_text, unique_data_id};

/// Durable intent of the profile writes an add makes.
const ADD_INTENT: &str = "favorites-add";
/// Most bytes of message XML read for a link.
const MAX_APP_XML: usize = 256 * 1024;
/// Most bytes of text added on its own. The official client sets no limit;
/// this keeps the item within the XML size the protocol accepts even when
/// every character is escaped (at most five bytes each).
const MAX_TEXT: usize = 512 * 1024;

/// The outcome of adding a chat message to Favorites.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteAdd {
    /// Favorite ID. Null when WeChat has not reported one.
    pub id: Option<u32>,
    /// `applied` when WeChat added the message, or moved the time of the
    /// favorite that already holds it, as adding a message again in WeChat
    /// does. `refused` when WeChat refused; `serviceCode` gives its result.
    /// `unconfirmed` when WeChat's answer was lost and the sync that followed
    /// did not show the favorite: adding the message again sends the same
    /// request with the same client ID, unless the favorite has arrived by
    /// then. A note is different: adding the same text again makes another
    /// note.
    pub outcome: FavoriteChangeOutcome,
    /// WeChat's result code when it refused; null otherwise.
    pub service_code: Option<i32>,
    /// The favorite, as `GET /favorites/{id}` returns it. Null when it has no
    /// ID yet.
    pub favorite: Option<Favorite>,
    /// Why the profile could not be updated after WeChat answered; null when
    /// it was. The next sync updates it.
    pub profile_error: Option<String>,
}

/// What one add sends.
enum AddPlan {
    /// The message is already a favorite on the server: move its time.
    Touch {
        local_id: i64,
        id: u32,
        update_time: u32,
    },
    /// Send the add for the stored row `local_id`.
    Add {
        local_id: i64,
        request: FavoriteAddRequest,
    },
    /// The official client is still copying the favorite's media; it sends
    /// nothing then.
    Wait { id: u32 },
}

enum AddReply {
    Added(FavoriteAddReply),
    Touched(FavoriteTouchReply),
}

/// What the request step found.
enum AddStep {
    Done(Box<FavoriteAdd>),
    /// The request was sent and its outcome is unknown.
    Unknown {
        source_id: String,
    },
}

/// What an add starts from.
enum AddSource {
    /// A chat message, by its API ID.
    Message(String),
    /// A piece of text added on its own.
    Text(String),
    /// A note of plain text.
    Note(String),
    /// A note with ordered text and media blocks.
    RichNote(Vec<FavoriteNoteBlock>),
}

/// Prepared media resolved outside the account lock for an add.
enum PreparedAddMedia {
    None,
    Chat(Option<FavoriteMediaBytes>),
    Note(Vec<PreparedNoteBlock>),
}

/// The favorite one add builds.
enum AddItem {
    Chat(Box<FavoriteChatItem>),
    Text(FavoriteTextItem),
    Note(Box<wechat_protocol::favorites::FavoriteNoteItem>),
    RichNote(Box<wechat_protocol::favorites::FavoriteRichNoteItem>),
}

impl AddItem {
    fn xml(&self) -> Result<String> {
        match self {
            Self::Chat(item) => item.xml(),
            Self::Text(item) => item.xml(),
            Self::Note(item) => item.xml(),
            Self::RichNote(item) => item.xml(),
        }
    }

    fn item_type(&self) -> u32 {
        match self {
            Self::Chat(item) => item.item_type(),
            Self::Text(item) => item.item_type(),
            Self::Note(item) => item.item_type(),
            Self::RichNote(item) => item.item_type(),
        }
    }

    fn source_type(&self) -> u32 {
        match self {
            Self::Chat(item) => item.source.source_type().code(),
            Self::Text(item) => item.source_type().code(),
            Self::Note(item) => item.source_type().code(),
            Self::RichNote(item) => item.source_type().code(),
        }
    }

    /// The `<fromusr>` and `<realchatname>` the row stores.
    fn chat_names(&self) -> (&str, &str) {
        match self {
            Self::Chat(item) => item.source.chat_names(),
            Self::Text(item) => (&item.own_username, ""),
            Self::Note(item) => (&item.own_username, ""),
            Self::RichNote(item) => (&item.own_username, ""),
        }
    }

    fn created_at(&self) -> u32 {
        match self {
            Self::Chat(item) => item.created_at,
            Self::Text(item) => item.created_at,
            Self::Note(item) => item.created_at,
            Self::RichNote(item) => item.created_at,
        }
    }

    /// The chat message, for an item made from one.
    fn message_source(&self) -> Option<FavoriteMessageSource> {
        match self {
            Self::Chat(item) => Some(item.source.clone()),
            Self::Text(_) | Self::Note(_) | Self::RichNote(_) => None,
        }
    }
}

/// What the add source gives: the favorite to build and its source ID.
struct AddDraft {
    item: AddItem,
    source_id: String,
}

fn done(id: Option<u32>, outcome: FavoriteChangeOutcome) -> FavoriteAdd {
    FavoriteAdd {
        id,
        outcome,
        service_code: None,
        favorite: None,
        profile_error: None,
    }
}

/// Run `repair` for a profile the first time it succeeds in this process.
fn repair_sources_once(
    location: &wechat_profile::ProfileLocation,
    repair: impl FnOnce() -> std::result::Result<(), wechat_profile::ProfileError>,
) -> Result<()> {
    static REPAIRED: std::sync::OnceLock<Mutex<std::collections::HashSet<std::path::PathBuf>>> =
        std::sync::OnceLock::new();
    let repaired = REPAIRED.get_or_init(Default::default);
    let key = location.root().to_path_buf();
    if repaired
        .lock()
        .map_err(|_| anyhow::anyhow!("Favorites repair state is poisoned"))?
        .contains(&key)
    {
        return Ok(());
    }
    repair()?;
    repaired
        .lock()
        .map_err(|_| anyhow::anyhow!("Favorites repair state is poisoned"))?
        .insert(key);
    Ok(())
}

/// The current time in milliseconds.
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_millis() as u64)
}

impl Core {
    /// Add one chat message to Favorites. The message must be in the profile,
    /// with a server ID, and be a text, link, location, picture or video.
    pub async fn add_favorite(
        self: &Arc<Self>,
        account: &str,
        message_id: &str,
    ) -> Result<FavoriteAdd> {
        self.add_favorite_from(account, AddSource::Message(message_id.to_owned()))
            .await
    }

    /// Add a piece of text to Favorites on its own, from no chat, as the
    /// official client's `favorites::create_notes` call does. Adding the same
    /// text again moves the favorite that holds it.
    pub async fn add_favorite_text(
        self: &Arc<Self>,
        account: &str,
        text: &str,
    ) -> Result<FavoriteAdd> {
        ensure!(
            !text.is_empty() && text.len() <= MAX_TEXT && !text.contains('\0'),
            codes::INVALID_FAVORITE_TEXT
        );
        self.add_favorite_from(account, AddSource::Text(text.to_owned()))
            .await
    }

    /// Run one add as a task of its own. When the caller stops waiting (a
    /// client that disconnects or gives up), the add still finishes and holds
    /// the add lock until it has, so a repeat never runs beside it: the
    /// uploads and the request run in blocking work that dropping a future
    /// would not stop.
    async fn add_favorite_from(
        self: &Arc<Self>,
        account: &str,
        source: AddSource,
    ) -> Result<FavoriteAdd> {
        let core = self.clone();
        let account = account.to_owned();
        tokio::spawn(async move { core.run_favorite_add(&account, source).await })
            .await
            .map_err(|error| anyhow::anyhow!("Favorites add stopped: {error}"))?
    }

    async fn run_favorite_add(
        self: &Arc<Self>,
        account: &str,
        source: AddSource,
    ) -> Result<FavoriteAdd> {
        // One add at a time per account, held across the uploads, the
        // request and the sync that confirms it, so a message is never added
        // twice at once.
        let _adding = self.lock_operation(account, "favorite_add").await?;
        let sent = Arc::new(AtomicBool::new(false));
        let synced = Arc::new(AtomicBool::new(false));
        let (marker, sync_marker) = (sent.clone(), synced.clone());
        let media = match &source {
            AddSource::Message(id) => {
                PreparedAddMedia::Chat(self.favorite_media_bytes(account, id).await?)
            }
            AddSource::RichNote(blocks) => {
                PreparedAddMedia::Note(self.prepare_note_blocks(account, blocks).await?)
            }
            AddSource::Text(_) | AddSource::Note(_) => PreparedAddMedia::None,
        };
        let source = Arc::new(source);
        let result = self
            .session_request(account, "favorites", |fence| {
                let core = self.clone();
                let account = account.to_owned();
                async move {
                    let step = core
                        .favorites_step(&account, &fence, move |core, account, call| {
                            core.add_favorite_step(account, call, &source, media, &marker)
                        })
                        .await?;
                    match step {
                        AddStep::Done(add) => Ok(*add),
                        AddStep::Unknown { source_id } => {
                            sync_marker.store(true, Ordering::Release);
                            core.confirm_favorite_add(&account, fence, source_id).await
                        }
                    }
                }
            })
            .await;
        if sent.load(Ordering::Acquire) && !synced.load(Ordering::Acquire) {
            self.start_favorites_sync(account, FavoriteSyncScene::Notified);
        }
        let mut add = result?;
        if let Some(id) = add.id {
            add.favorite = self.favorite(account, id).await.ok();
        }
        Ok(add)
    }

    fn build_add_draft(
        &self,
        account: &str,
        state: &AccountState,
        source: &AddSource,
        media: PreparedAddMedia,
    ) -> Result<(
        AddDraft,
        Option<FavoriteMediaBytes>,
        Vec<Option<PreparedNoteMedia>>,
    )> {
        match (source, media) {
            (AddSource::Message(id), PreparedAddMedia::Chat(bytes)) => Ok((
                self.favorite_draft(account, id, &state.own_username)?,
                bytes,
                vec![],
            )),
            (AddSource::Text(text), _) => {
                let item = FavoriteTextItem {
                    text: text.clone(),
                    own_username: state.own_username.clone(),
                    created_at: wechat_protocol::wire::unix_time()?,
                };
                let draft = AddDraft {
                    source_id: item.source_id(),
                    item: AddItem::Text(item),
                };
                Ok((draft, None, vec![]))
            }
            (AddSource::Note(text), _) => Ok((note::note_draft(text, state)?, None, vec![])),
            (AddSource::RichNote(_), PreparedAddMedia::Note(prepared)) => {
                let (draft, media_bytes) = note::rich_note_draft(&prepared, state)?;
                Ok((draft, None, media_bytes))
            }
            _ => bail!(codes::INVALID_FAVORITE_NOTE),
        }
    }

    /// Plan, send and store one add within a step.
    fn add_favorite_step(
        &self,
        account: &str,
        call: &mut FavoritesCall,
        source: &AddSource,
        media: PreparedAddMedia,
        sent: &AtomicBool,
    ) -> Result<AddStep> {
        self.ensure_profile_database(
            account,
            ADD_INTENT,
            wechat_profile::FAVORITE_DATABASE,
            wechat_profile::apply_initialize_favorites,
        )?;
        // Refuse an add whose result could not be stored before anything is
        // written or sent.
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, ADD_INTENT)?;
        let (draft, chat_media, note_media) =
            self.build_add_draft(account, &call.state, source, media)?;
        let source = draft.item.message_source();
        let note = matches!(draft.item, AddItem::Note(_) | AddItem::RichNote(_));
        let plan = self.plan_favorite_add(account, call, draft, chat_media, &note_media)?;
        let (local_id, update_time) = match &plan {
            AddPlan::Wait { id } => {
                let id = Some(*id).filter(|id| *id != 0);
                return Ok(AddStep::Done(Box::new(done(
                    id,
                    FavoriteChangeOutcome::Unconfirmed,
                ))));
            }
            AddPlan::Touch {
                local_id,
                update_time,
                ..
            } => (*local_id, *update_time),
            AddPlan::Add { local_id, .. } => (*local_id, 0),
        };
        sent.store(true, Ordering::Release);
        let reply = call
            .fetch(self, account, |state| {
                let upstream = self.account_upstream(account)?;
                match &plan {
                    AddPlan::Touch {
                        id, update_time, ..
                    } => upstream
                        .favorites_touch(state, *id, *update_time)
                        .map(AddReply::Touched),
                    AddPlan::Add { request, .. } => {
                        upstream.favorites_add(state, request).map(AddReply::Added)
                    }
                    AddPlan::Wait { .. } => bail!("A waiting Favorites add sends nothing"),
                }
            })
            .context(codes::FAVORITE_CHANGE_UNCERTAIN)?;
        let (source_id, touched) = match &plan {
            AddPlan::Add { request, .. } => (request.source_id.clone(), None),
            AddPlan::Touch { id, .. } => (String::new(), Some(*id)),
            AddPlan::Wait { .. } => (String::new(), None),
        };
        let reply = match reply {
            Ok(reply) => reply,
            Err(error) if not_sent(&error) || authentication_required(&error) => {
                if not_sent(&error) {
                    sent.store(false, Ordering::Release);
                }
                if note {
                    note::forget_unsent(&location, &keys, local_id, &options);
                }
                return Err(error);
            }
            // A touch whose answer was lost changed at most the time.
            Err(_) if touched.is_some() => {
                return Ok(AddStep::Done(Box::new(done(
                    touched,
                    FavoriteChangeOutcome::Unconfirmed,
                ))))
            }
            Err(_) => return Ok(AddStep::Unknown { source_id }),
        };
        let (result, mut add) = match (reply, &plan) {
            (AddReply::Added(reply), _) if reply.applied() => (
                wechat_profile::FavoriteUploadResult::Added {
                    id: reply.id,
                    update_seq: reply.update_seq,
                    version: reply.version,
                    update_time: wechat_protocol::wire::unix_time()?,
                },
                done(Some(reply.id), FavoriteChangeOutcome::Applied),
            ),
            // Accepted without an ID: the sync shows whether it was added.
            (AddReply::Added(reply), _) if reply.ret == 0 => {
                return Ok(AddStep::Unknown { source_id })
            }
            (AddReply::Added(reply), AddPlan::Add { request, .. }) => {
                if let (ADD_MISSING_FILES, Some(source)) = (reply.ret, source) {
                    self.forget_missing_files(account, local_id, source, request, &reply)?;
                }
                let id = Some(reply.id).filter(|id| *id != 0);
                let mut add = done(id, FavoriteChangeOutcome::Refused);
                add.service_code = Some(reply.ret);
                (
                    wechat_profile::FavoriteUploadResult::Refused {
                        code: reply.ret,
                        id,
                    },
                    add,
                )
            }
            (AddReply::Touched(reply), AddPlan::Touch { id, .. }) if reply.ret == 0 => (
                wechat_profile::FavoriteUploadResult::Touched { update_time },
                done(Some(*id), FavoriteChangeOutcome::Applied),
            ),
            (AddReply::Touched(reply), AddPlan::Touch { id, .. }) => {
                let mut add = done(Some(*id), FavoriteChangeOutcome::Refused);
                add.service_code = Some(reply.ret);
                (
                    wechat_profile::FavoriteUploadResult::Refused {
                        code: reply.ret,
                        id: None,
                    },
                    add,
                )
            }
            (AddReply::Added(_), _) | (AddReply::Touched(_), _) => {
                bail!("Favorites reply does not match its request")
            }
        };
        add.profile_error = profile_error(
            wechat_profile::apply_favorite_upload_result(
                &location, &keys, local_id, &result, &options,
            )
            .map(|_| ())
            .map_err(anyhow::Error::from),
        );
        Ok(AddStep::Done(Box::new(add)))
    }

    /// Decide what to send, as the official client does: move the time of a
    /// favorite that already holds the message, send again the add of a row
    /// that holds it without a server ID, or put a new favorite's files on
    /// the Favorites CDN and store its row to add. Marks the row as uploading
    /// before the add is sent.
    fn plan_favorite_add(
        &self,
        account: &str,
        call: &mut FavoritesCall,
        mut draft: AddDraft,
        media: Option<FavoriteMediaBytes>,
        note_media: &[Option<PreparedNoteMedia>],
    ) -> Result<AddPlan> {
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, ADD_INTENT)?;
        // Favorites earlier builds synced without their source ID are found
        // by it once it is filled in from their XML, once per profile and
        // process.
        repair_sources_once(&location, || {
            wechat_profile::apply_favorite_source_repair(&location, &keys, &options).map(|_| ())
        })?;
        let rows = self
            .profile_reader(account)?
            .favorite_source_rows(&draft.source_id)?;
        let source_type = draft.item.source_type();
        if let Some(row) = rows.first() {
            if row
                .trans_res_status
                .is_some_and(|status| status.blocks_add())
            {
                return Ok(AddPlan::Wait { id: row.id });
            }
            wechat_profile::apply_favorite_upload_started(
                &location,
                &keys,
                row.local_id,
                &options,
            )?;
            if row.id != 0 {
                return Ok(AddPlan::Touch {
                    local_id: row.local_id,
                    id: row.id,
                    update_time: wechat_protocol::wire::unix_time()?,
                });
            }
            let stored = match &draft.item {
                AddItem::Chat(_) => media::stored_for_upload(row),
                AddItem::Text(_) | AddItem::Note(_) | AddItem::RichNote(_) => None,
            };
            let xml = match (stored, &mut draft.item) {
                // Files the server did not find go up again first.
                (Some(stored), AddItem::Chat(item)) => {
                    item.content = stored.content;
                    item.created_at = stored.created_at;
                    self.attach_favorite_media(account, call, item, media)?;
                    let xml = item.xml()?;
                    wechat_profile::apply_favorite_pending_content(
                        &location,
                        &keys,
                        row.local_id,
                        &xml,
                        &options,
                    )?;
                    xml
                }
                (_, item) if row.content.is_empty() => item.xml()?,
                _ => row.content.clone(),
            };
            return Ok(AddPlan::Add {
                local_id: row.local_id,
                request: FavoriteAddRequest {
                    client_id: format!("{}{}", row.local_id, row.update_time),
                    item_type: u32::try_from(row.item_type).unwrap_or(draft.item.item_type()),
                    source_type,
                    source_id: draft.source_id,
                    xml,
                },
            });
        }
        match &mut draft.item {
            AddItem::Chat(item) => self.attach_favorite_media(account, call, item, media)?,
            AddItem::Note(item) => self.attach_favorite_note_body(account, call, item)?,
            AddItem::RichNote(item) => {
                self.attach_favorite_rich_note_files(account, call, item, note_media)?;
            }
            AddItem::Text(_) => {}
        }
        let xml = draft.item.xml()?;
        let (from_user, real_chat_name) = draft.item.chat_names();
        let new = wechat_profile::FavoriteNewItem {
            item_type: draft.item.item_type() as i32,
            source_id: draft.source_id.clone(),
            from_user: from_user.to_owned(),
            real_chat_name: real_chat_name.to_owned(),
            xml: xml.clone(),
            update_time: draft.item.created_at(),
        };
        let local_id = wechat_profile::apply_favorite_new_item(&location, &keys, &new, &options)?;
        Ok(AddPlan::Add {
            local_id,
            request: FavoriteAddRequest {
                client_id: format!("{local_id}{}", draft.item.created_at()),
                item_type: draft.item.item_type(),
                source_type,
                source_id: draft.source_id,
                xml,
            },
        })
    }

    /// After an add whose outcome is unknown, run one Favorites sync and look
    /// for the message again: applied when a favorite with a server ID now
    /// holds it, otherwise unconfirmed with the row left pending.
    async fn confirm_favorite_add(
        self: &Arc<Self>,
        account: &str,
        fence: SessionFence,
        source_id: String,
    ) -> Result<FavoriteAdd> {
        match self
            .sync_favorites(account, fence, FavoriteSyncScene::Notified)
            .await
        {
            Err(error) if authentication_required(&error) => return Err(error),
            _ => {}
        }
        // Outside the account lock: read in a read view, which the daemon's
        // own writes don't disturb.
        let owned = account.to_owned();
        self.read(account, move |view| {
            let rows = view
                .profile_reader_owned(&owned)?
                .favorite_source_rows(&source_id)?;
            Ok(match rows.iter().find(|row| row.id != 0) {
                Some(row) => done(Some(row.id), FavoriteChangeOutcome::Applied),
                None => done(None, FavoriteChangeOutcome::Unconfirmed),
            })
        })
        .await
    }

    /// The favorite a profile message makes. Called within an add's step,
    /// which holds the account lock, or in a read view.
    fn favorite_draft(&self, account: &str, message_id: &str, own: &str) -> Result<AddDraft> {
        let id = crate::source_message_id(message_id).context(codes::MESSAGE_NOT_FOUND)?;
        let msg = match self.profile_reader_owned(account)?.message(&id, Some(own)) {
            Ok(msg) => msg,
            Err(
                wechat_profile::ProfileError::NotCached
                | wechat_profile::ProfileError::InvalidQuery,
            ) => bail!(codes::MESSAGE_NOT_FOUND),
            Err(error) => return Err(error.into()),
        };
        let peer = msg
            .peer
            .clone()
            .filter(|peer| !peer.is_empty())
            .context(codes::MESSAGE_NOT_FOUND)?;
        ensure!(
            msg.message_type != MSG_TYPE_RECALLED_SYS,
            codes::MESSAGE_RECALLED
        );
        if let Some(server) = msg.server_message_id.as_deref() {
            ensure!(
                self.store.recall_marker(account, &peer, server)?.is_none(),
                codes::MESSAGE_RECALLED
            );
        }
        let unsupported = || anyhow::Error::from(codes::UNSUPPORTED_FAVORITE_MESSAGE_TYPE);
        // A message without a server ID was never accepted by WeChat.
        let server_id = msg
            .server_message_id
            .as_deref()
            .and_then(|id| id.parse::<u64>().ok())
            .filter(|id| *id != 0)
            .ok_or_else(unsupported)?;
        let outgoing = msg.outgoing.ok_or_else(unsupported)?;
        let group = wechat_protocol::favorites::is_group(&peer);
        let (from_user, to_user) = if outgoing {
            (own.to_owned(), peer.clone())
        } else {
            (peer.clone(), own.to_owned())
        };
        let raw = msg.content.text.as_deref().unwrap_or_default();
        let content = crate::message_summary::strip_group_sender_prefix(
            Some(&peer),
            msg.sender.as_deref(),
            raw,
        );
        let content = match msg.message_type {
            MSG_TYPE_TEXT if !content.is_empty() => {
                FavoriteMessageContent::Text(content.to_owned())
            }
            MSG_TYPE_LOCATION => {
                let pin = wechat_protocol::location::parse_static_location(content)
                    .ok_or_else(unsupported)?;
                FavoriteMessageContent::Location(FavoriteLocationContent {
                    latitude: pin.latitude,
                    longitude: pin.longitude,
                    scale: pin.scale.unwrap_or(0),
                    label: pin.address.unwrap_or_default(),
                    poi_name: pin.name.unwrap_or_default(),
                    poi_id: pin.poi_id.unwrap_or_default(),
                })
            }
            MSG_TYPE_APP => {
                FavoriteMessageContent::Link(media::shared_link(content).ok_or_else(unsupported)?)
            }
            // The files are named once they are on the Favorites CDN. A
            // picture's format is left out: when the official client writes
            // it has not been established.
            MSG_TYPE_IMAGE => FavoriteMessageContent::Image(FavoriteMediaContent {
                data_id: favorite_data_id(now_ms(), uuid::Uuid::new_v4().as_u128() as u32),
                ..FavoriteMediaContent::default()
            }),
            MSG_TYPE_VIDEO => FavoriteMessageContent::Video(FavoriteMediaContent {
                data_id: favorite_data_id(now_ms(), uuid::Uuid::new_v4().as_u128() as u32),
                duration: media::video_seconds(content),
                ..FavoriteMediaContent::default()
            }),
            _ => return Err(unsupported()),
        };
        let item = FavoriteChatItem {
            source: FavoriteMessageSource {
                from_user,
                to_user,
                real_sender: if group {
                    msg.sender.clone().unwrap_or_default()
                } else {
                    String::new()
                },
                server_id,
                own_username: own.to_owned(),
            },
            content,
            created_at: wechat_protocol::wire::unix_time()?,
        };
        Ok(AddDraft {
            source_id: item.source.source_id(),
            item: AddItem::Chat(Box::new(item)),
        })
    }
}

#[cfg(test)]
#[path = "favorites_add_tests.rs"]
mod tests;
