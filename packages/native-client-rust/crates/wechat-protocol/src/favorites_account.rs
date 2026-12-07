use super::*;
use crate::{favorites as fav, transport::MaybeSend};
use std::borrow::Cow;

impl NativeClient {
    /// Poll the signed-in account's general favorites, stopping at one server page.
    pub async fn favorites_delta_guarded<F>(
        &self,
        key: Vec<u8>,
        before_submit: F,
    ) -> Result<fav::Page>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
    {
        let request = fav::sync_request(&key)?;
        self.account_single_rpc_guarded(
            move |_| Ok((fav::SYNC_CGI, Cow::Borrowed(fav::SYNC_PATH), request)),
            move |_, reply| fav::sync_response(&reply, &key),
            before_submit,
        )
        .await
    }

    /// Read details for identifiers returned by the account's favorites sync.
    pub async fn favorites_details_guarded<F>(
        &self,
        ids: Vec<u32>,
        before_submit: F,
    ) -> Result<Vec<fav::Detail>>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
    {
        let request_ids = ids.clone();
        self.account_single_rpc_guarded(
            move |state| {
                let base = crate::wire::base_request(&state.device, state.uin, 0)?;
                Ok((
                    fav::GET_CGI,
                    Cow::Borrowed(fav::GET_PATH),
                    fav::batch_request(&base, &request_ids)?,
                ))
            },
            move |_, reply| fav::batch_response(&reply, &ids),
            before_submit,
        )
        .await
    }

    /// Called only with an ID from a positive AddFav reply. Never rerun AddFav:
    /// a timeout or an explicit empty detail page permits one read-only probe
    /// for the same ID, with the original lease and current scope rechecked.
    async fn favorite_confirm_registration<C>(
        &self,
        id: u32,
        current: C,
        matches_detail: impl FnOnce(&fav::Detail) -> bool,
    ) -> fav::NoteRegistration
    where
        C: Fn() -> Result<()> + Clone + MaybeSend + 'static,
    {
        use crate::transport::{find_transport_error, TransportError};
        use fav::NoteRegistration;
        let awaiting = NoteRegistration::AwaitingReadback { id };
        for attempt in 0..2 {
            if id == 0 || current().is_err() {
                break;
            }
            let result = self
                .account_single_rpc_guarded(
                    move |state| {
                        let base = crate::wire::base_request(&state.device, state.uin, 0)?;
                        Ok((
                            fav::GET_CGI,
                            Cow::Borrowed(fav::GET_PATH),
                            fav::batch_request(&base, &[id])?,
                        ))
                    },
                    move |_, reply| fav::registration_readback_response(&reply, id),
                    current.clone(),
                )
                .await;
            if current().is_err() {
                break;
            }
            match result {
                Ok(Some(detail)) => {
                    return if matches_detail(&detail) {
                        NoteRegistration::Confirmed { id }
                    } else {
                        awaiting
                    };
                }
                Ok(None) if attempt == 0 => continue,
                Err(error)
                    if attempt == 0
                        && find_transport_error(&error) == Some(TransportError::Timeout) =>
                {
                    continue;
                }
                _ => break,
            }
        }
        awaiting
    }

    /// Read a redacted report of the current account's favorite note upload
    /// rule candidates. This invokes the authenticated CDN bootstrap only;
    /// it does not send a note or any attachment.
    pub async fn favorite_upload_profile_guarded<F>(
        &self,
        before_submit: F,
    ) -> Result<fav::FavoriteUploadProfile>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
    {
        self.account_single_rpc_guarded(
            |state| {
                Ok((
                    379,
                    Cow::Borrowed("/cgi-bin/micromsg-bin/getcdndns"),
                    crate::protobuf::bytes(
                        1,
                        &crate::wire::base_request(&state.device, state.uin, 0)?,
                    ),
                ))
            },
            |state, raw| fav::upload_profile::decode(&raw, state),
            before_submit,
        )
        .await
    }

    /// Fetch the current account's authenticated TLS front configuration for
    /// the basic HTML note packet selector. This does not make a CDN request.
    /// A failed admission must not fall back to chat or ordinary upload.
    pub async fn favorite_safe_route_guarded<F>(
        &self,
        before_submit: F,
    ) -> Result<fav::FavoriteSafeRoute>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
    {
        self.favorite_safe_media_route_guarded(false, before_submit)
            .await
    }

    /// Fetch authenticated safe TLS storage routes for legacy Favorite media.
    /// Select video independently using its actual storage file type. An
    /// authenticated rule may cover all file types; no chat route is used.
    pub async fn favorite_safe_media_route_guarded<F>(
        &self,
        video: bool,
        before_submit: F,
    ) -> Result<fav::FavoriteSafeRoute>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
    {
        self.account_single_rpc_guarded(
            |state| {
                Ok((
                    379,
                    Cow::Borrowed("/cgi-bin/micromsg-bin/getcdndns"),
                    crate::protobuf::bytes(
                        1,
                        &crate::wire::base_request(&state.device, state.uin, 0)?,
                    ),
                ))
            },
            move |state, raw| fav::safe_route::decode_upload(&raw, state, video),
            before_submit,
        )
        .await
    }

    /// Read the account's authenticated safe TLS front for legacy HTML notes.
    /// It is not a fallback from the separate upload profile.
    pub async fn favorite_read_route_guarded<F>(
        &self,
        before_submit: F,
    ) -> Result<fav::FavoriteReadRoute>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
    {
        self.favorite_original_read_route_guarded(false, before_submit)
            .await
    }

    /// Read the authenticated safe HTTP Pipeline route for an original image or
    /// video in a legacy Favorite note. Never switches to a playback copy.
    pub async fn favorite_original_read_route_guarded<F>(
        &self,
        video: bool,
        before_submit: F,
    ) -> Result<fav::FavoriteReadRoute>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
    {
        self.favorite_read_bootstrap_guarded(
            move |state, raw| fav::safe_route::decode_read(&raw, state, video),
            before_submit,
        )
        .await
    }

    /// Read only the exact authenticated Safe HTTP Pipeline profile for an
    /// original Favorite short video (SIGHT). No generic download, separate
    /// upload, or ordinary CDN rule is a fallback.
    pub async fn favorite_sight_read_route_guarded<F>(
        &self,
        before_submit: F,
    ) -> Result<fav::FavoriteReadRoute>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
    {
        self.favorite_read_bootstrap_guarded(
            |state, raw| fav::safe_route::decode_sight_read(&raw, state),
            before_submit,
        )
        .await
    }

    async fn favorite_read_bootstrap_guarded<F, D>(
        &self,
        decode: D,
        before_submit: F,
    ) -> Result<fav::FavoriteReadRoute>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
        D: FnOnce(&AccountState, Vec<u8>) -> Result<fav::FavoriteReadRoute> + MaybeSend + 'static,
    {
        self.account_single_rpc_guarded(
            |state| {
                Ok((
                    379,
                    Cow::Borrowed("/cgi-bin/micromsg-bin/getcdndns"),
                    crate::protobuf::bytes(
                        1,
                        &crate::wire::base_request(&state.device, state.uin, 0)?,
                    ),
                ))
            },
            decode,
            before_submit,
        )
        .await
    }

    /// Submit one reviewed favorite change. No retry is performed by this operation.
    pub async fn favorite_write_guarded<F>(
        &self,
        operation: fav::Write,
        before_submit: F,
    ) -> Result<u32>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
    {
        self.favorite_write_shared_guarded(std::sync::Arc::new(operation), before_submit)
            .await
    }

    async fn favorite_write_shared_guarded<F>(
        &self,
        operation: std::sync::Arc<fav::Write>,
        before_submit: F,
    ) -> Result<u32>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
    {
        let encoding = operation.clone();
        let (cgi, path) = operation.route();
        self.account_single_rpc_guarded(
            move |state| {
                let base = crate::wire::base_request(&state.device, state.uin, 0)?;
                Ok((
                    cgi,
                    Cow::Borrowed(path),
                    encoding.encode(&base, &state.own_username)?,
                ))
            },
            move |_, reply| operation.decode(&reply),
            before_submit,
        )
        .await
    }

    /// Submit one reviewed text, link, or tags update and independently
    /// confirm its effect on the same account and Favorite ID. The caller
    /// must have reviewed the current sequence before calling. Neither the
    /// write nor the single post-acknowledgement detail request is repeated.
    pub async fn favorite_confirm_update_guarded<F, C>(
        &self,
        operation: fav::Write,
        sequence: u32,
        before_submit: F,
        current: C,
    ) -> Result<fav::NoteRegistration>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
        C: Fn() -> Result<()> + Clone + MaybeSend + 'static,
    {
        use fav::NoteRegistration;
        anyhow::ensure!(
            sequence > 0 && sequence < u32::MAX,
            "Invalid favorite update sequence"
        );
        let id = operation
            .existing_update_id()
            .ok_or_else(|| anyhow::anyhow!("Expected one favorite text, link, or tags update"))?;
        let lease = self.account_lease()?;
        let check = move || {
            anyhow::ensure!(lease.current(), "Favorite update account changed");
            current()
        };
        check()?;
        let operation = std::sync::Arc::new(operation);
        let write_check = check.clone();
        let ack_id = self
            .favorite_write_shared_guarded(operation.clone(), move || {
                write_check()?;
                before_submit()
            })
            .await?;
        let awaiting = NoteRegistration::AwaitingReadback { id };
        if ack_id != id || check().is_err() {
            return Ok(awaiting);
        }
        let proof = self
            .favorites_details_guarded(vec![id], check.clone())
            .await;
        if check().is_ok()
            && matches!(proof.as_deref(), Ok([detail])
                if operation.matches_existing_update(detail, sequence))
        {
            return Ok(NoteRegistration::Confirmed { id });
        }
        Ok(awaiting)
    }

    /// Delete one exact, reviewed batch from the signed-in account. Fresh
    /// detail must confirm every selected version; None means no write.
    /// Results follow the requested ID order; true means that item's receipt
    /// returned zero. This is not a tombstone/readback or a server-side CAS.
    /// The caller must distinguish a failure after handoff and never retry it
    /// automatically, because the common reply may not describe what applied.
    pub async fn favorite_delete_batch_guarded<F, C>(
        &self,
        targets: Vec<(u32, u32)>,
        before_submit: F,
        current: C,
    ) -> Result<Option<Vec<(u32, bool)>>>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
        C: Fn() -> Result<()> + Clone + MaybeSend + 'static,
    {
        anyhow::ensure!(
            (2..=fav::BATCH_DELETE_LIMIT).contains(&targets.len())
                && targets.iter().all(|&(id, sequence)| id > 0 && sequence > 0)
                && targets.windows(2).all(|pair| pair[0].0 < pair[1].0),
            "Invalid favorite delete selection"
        );
        let lease = self.account_lease()?;
        let check = move || {
            anyhow::ensure!(lease.current(), "Favorite batch delete account changed");
            current()
        };
        check()?;
        let ids: Vec<u32> = targets.iter().map(|&(id, _)| id).collect();
        let prior = self
            .favorites_details_guarded(ids.clone(), check.clone())
            .await?;
        if prior.len() != targets.len()
            || !prior.iter().all(|detail| {
                !detail.deleted
                    && targets
                        .binary_search_by_key(&detail.id, |&(id, _)| id)
                        .is_ok_and(|index| targets[index].1 == detail.sequence)
            })
        {
            return Ok(None);
        }
        check()?;
        let wire_ids = ids.clone();
        let write_check = check.clone();
        let result = self
            .account_single_rpc_guarded(
                move |state| {
                    let base = crate::wire::base_request(&state.device, state.uin, 0)?;
                    Ok((
                        fav::Write::DELETE_CGI,
                        Cow::Borrowed(fav::Write::DELETE_PATH),
                        fav::batch_request(&base, &wire_ids)?,
                    ))
                },
                move |_, raw| fav::Write::decode_batch_delete(&raw, &ids),
                move || {
                    write_check()?;
                    before_submit()
                },
            )
            .await?;
        check()?;
        Ok(Some(result))
    }

    /// Add reviewed tags to each selected favorite without replacing any
    /// existing label. This is a sequence of guarded native single-item
    /// writes, not a server-side transaction or compare-and-set.
    /// A stale/unsupported initial selection returns None. After this proof
    /// every item has one outcome; an ambiguous write stops the suffix.
    pub async fn favorite_add_tags_batch_guarded<F, C>(
        &self,
        targets: Vec<(u32, u32)>,
        additions: Vec<String>,
        before_submit: F,
        current: C,
    ) -> Result<Option<Vec<(u32, fav::FavoriteTagBatchStatus)>>>
    where
        F: Fn() -> Result<()> + Clone + MaybeSend + 'static,
        C: Fn() -> Result<()> + Clone + MaybeSend + 'static,
    {
        use fav::FavoriteTagBatchStatus::*;
        use std::{
            collections::BTreeMap,
            sync::{
                atomic::{AtomicBool, Ordering},
                Arc,
            },
        };
        anyhow::ensure!(
            (2..=fav::BATCH_TAG_LIMIT).contains(&targets.len())
                && targets.iter().all(|&(id, seq)| id > 0 && seq > 0)
                && targets.windows(2).all(|pair| pair[0].0 < pair[1].0)
                && fav::valid_batch_tag_additions(&additions),
            "Invalid favorite batch tag selection"
        );
        let lease = self.account_lease()?;
        let check = move || {
            anyhow::ensure!(lease.current(), "Favorite batch tag account changed");
            current()
        };
        check()?;
        let prior = self
            .favorites_details_guarded(targets.iter().map(|&(id, _)| id).collect(), check.clone())
            .await?;
        check()?;
        let mut prior = prior
            .into_iter()
            .map(|detail| (detail.id, detail))
            .collect::<BTreeMap<_, _>>();
        let mut plans = Vec::with_capacity(targets.len());
        for (id, seq) in targets {
            let Some(detail) = prior.remove(&id) else {
                return Ok(None);
            };
            if detail.deleted || detail.sequence != seq {
                return Ok(None);
            }
            let Some(existing) = fav::exact_batch_tags(&detail.content) else {
                return Ok(None);
            };
            let Some(updated) = fav::additive_tags(existing.clone(), &additions) else {
                return Ok(None);
            };
            if updated != existing && seq == u32::MAX {
                return Ok(None);
            }
            plans.push((detail, (existing != updated).then_some(updated)));
        }
        let mut results = Vec::with_capacity(plans.len());
        let mut needs_fresh_read = false;
        let mut stopped = false;
        for (detail, updated) in plans {
            let id = detail.id;
            if stopped || check().is_err() {
                stopped = true;
                results.push((id, NotSubmitted));
                continue;
            }
            let Some(updated) = updated else {
                results.push((id, Unchanged));
                continue;
            };
            // Nothing has intervened since the all-item preflight for the
            // first changed target. Each later target is checked again
            // because another account device may have edited it meanwhile.
            if needs_fresh_read {
                let fresh = self
                    .favorites_details_guarded(vec![id], check.clone())
                    .await;
                if check().is_err()
                    || !matches!(fresh.as_deref(), Ok([item])
                        if item.id == id && !item.deleted && item.sequence == detail.sequence
                            && item.content == detail.content)
                {
                    stopped = true;
                    results.push((id, NotSubmitted));
                    continue;
                }
            }
            needs_fresh_read = true;
            let mark = Arc::new(AtomicBool::new(false));
            let handoff = mark.clone();
            let write_check = check.clone();
            let notify = before_submit.clone();
            let outcome = self
                .favorite_write_guarded(
                    fav::Write::Tags {
                        id,
                        tags: updated.clone(),
                    },
                    move || {
                        write_check()?;
                        notify()?;
                        handoff.store(true, Ordering::Release);
                        Ok(())
                    },
                )
                .await;
            let status = match outcome {
                Err(error)
                    if !mark.load(Ordering::Acquire) || error.is::<NativeRequestNotSubmitted>() =>
                {
                    NotSubmitted
                }
                Err(error)
                    if crate::ServiceRejected::find(&error)
                        .is_some_and(|rejected| rejected.service == crate::Service::Favorites) =>
                {
                    Rejected
                }
                Ok(ack_id) if ack_id == id && check().is_ok() => {
                    let proof = self
                        .favorites_details_guarded(vec![id], check.clone())
                        .await;
                    if check().is_ok()
                        && matches!(proof.as_deref(), Ok([item])
                            if item.id == id && !item.deleted && item.sequence > detail.sequence
                                && fav::exact_batch_tags(&item.content).as_ref() == Some(&updated))
                    {
                        Confirmed
                    } else {
                        NeedsReview
                    }
                }
                _ => NeedsReview,
            };
            stopped = matches!(status, NeedsReview | NotSubmitted);
            results.push((id, status));
        }
        Ok(Some(results))
    }

    /// Save a self-authored text/link copy and confirm only the exact new
    /// favorite returned by AddFav. The write is never retried. An unverified
    /// positive ID is reported separately so callers can keep a durable fence.
    pub async fn favorite_register_inline_guarded<F, C>(
        &self,
        operation: impl Into<std::sync::Arc<fav::Write>>,
        before_submit: F,
        current: C,
    ) -> Result<fav::NoteRegistration>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
        C: Fn() -> Result<()> + Clone + MaybeSend + 'static,
    {
        let operation = operation.into();
        anyhow::ensure!(
            operation.is_inline_save(),
            "Expected an inline favorite registration"
        );
        let lease = self.account_lease()?;
        let encoding = operation.clone();
        let decoding = operation.clone();
        let (cgi, path) = operation.route();
        let write_lease = lease.clone();
        let write_current = current.clone();
        let (id, owner) = self
            .account_single_rpc_guarded(
                move |state| {
                    let base = crate::wire::base_request(&state.device, state.uin, 0)?;
                    Ok((
                        cgi,
                        Cow::Borrowed(path),
                        encoding.encode(&base, &state.own_username)?,
                    ))
                },
                move |state, raw| Ok((decoding.decode(&raw)?, state.own_username.clone())),
                move || {
                    anyhow::ensure!(write_lease.current(), "Favorite account changed");
                    write_current()?;
                    before_submit()
                },
            )
            .await?;
        let check = move || {
            anyhow::ensure!(lease.current(), "Favorite account changed");
            current()
        };
        Ok(self
            .favorite_confirm_registration(id, check, |detail| {
                operation.matches_inline_readback(detail, id, &owner)
            })
            .await)
    }

    /// Register one reviewed direct-chat image/video after its two distinct
    /// storage roles have completed, then verify only the returned Favorite
    /// ID on the same lease. Do not repeat an unconfirmed registration.
    pub async fn favorite_register_uploaded_chat_media_guarded<F, C>(
        &self,
        asset: impl Into<std::sync::Arc<fav::UploadedFavoriteChatMedia>>,
        before_submit: F,
        current: C,
    ) -> Result<fav::NoteRegistration>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
        C: Fn() -> Result<()> + Clone + MaybeSend + 'static,
    {
        let lease = self.account_lease()?;
        let check = move || {
            anyhow::ensure!(lease.current(), "Favorite chat media account changed");
            current()
        };
        check()?;
        let asset = asset.into();
        let encoding = asset.clone();
        let before = check.clone();
        let (id, owner) = self
            .account_single_rpc_guarded(
                move |state| {
                    let base = crate::wire::base_request(&state.device, state.uin, 0)?;
                    Ok((
                        401,
                        Cow::Borrowed("/cgi-bin/micromsg-bin/addfavitem"),
                        encoding.encode_registration(&base, &state.own_username)?,
                    ))
                },
                |state, raw| Ok((fav::add_reply(&raw)?, state.own_username.clone())),
                move || {
                    before()?;
                    before_submit()
                },
            )
            .await?;
        Ok(self
            .favorite_confirm_registration(id, check, |detail| {
                asset.matches_readback(detail, id, &owner)
            })
            .await)
    }

    /// Commit an already-uploaded text-note document to the signed-in account,
    /// then read precisely the acknowledged ID back. This does not transfer the
    /// HTML attachment. The caller must persist the intent before invoking it
    /// and must not retry automatically if the write outcome is unknown.
    pub async fn favorite_register_uploaded_text_note_guarded<F>(
        &self,
        note: impl Into<std::sync::Arc<fav::UploadedTextNote>>,
        current: F,
    ) -> Result<fav::NoteRegistration>
    where
        F: Fn() -> Result<()> + Clone + MaybeSend + 'static,
    {
        let lease = self.account_lease()?;
        let note = note.into();
        let operation = std::sync::Arc::new(fav::Write::SaveNote(note.clone()));
        let encoding = operation.clone();
        let (cgi, path) = operation.route();
        let check = {
            let lease = lease.clone();
            let current = current.clone();
            move || {
                anyhow::ensure!(lease.current(), "Favorite note account changed");
                current()
            }
        };
        let (id, owner) = self
            .account_single_rpc_guarded(
                move |state| {
                    let base = crate::wire::base_request(&state.device, state.uin, 0)?;
                    Ok((
                        cgi,
                        Cow::Borrowed(path),
                        encoding.encode(&base, &state.own_username)?,
                    ))
                },
                move |state, raw| Ok((operation.decode(&raw)?, state.own_username.clone())),
                check.clone(),
            )
            .await?;

        Ok(self
            .favorite_confirm_registration(id, check, |detail| {
                note.matches_readback(detail, id, &owner)
            })
            .await)
    }

    /// Commit one already reconciled mixed note to the current account.
    /// The caller must have persisted consent and independently acknowledged
    /// the body, originals and thumbnails. No mixed content is sent here
    /// unless that complete receipt-bound declaration exists.
    /// A caller may share the declaration in memory to verify a later
    /// read-only lookup after an acknowledged save.
    pub async fn favorite_register_uploaded_mixed_note_guarded<F>(
        &self,
        note: impl Into<std::sync::Arc<fav::UploadedMixedNote>>,
        current: F,
    ) -> Result<fav::NoteRegistration>
    where
        F: Fn() -> Result<()> + Clone + MaybeSend + 'static,
    {
        let lease = self.account_lease()?;
        let note = note.into();
        let encoding = note.clone();
        let guard = {
            let lease = lease.clone();
            let current = current.clone();
            move || {
                anyhow::ensure!(lease.current(), "Favorite note account changed");
                current()
            }
        };
        let (id, owner) = self
            .account_single_rpc_guarded(
                move |state| {
                    let base = crate::wire::base_request(&state.device, state.uin, 0)?;
                    let request = encoding.encode_registration(
                        crate::protobuf::bytes(1, &base),
                        &state.own_username,
                    )?;
                    Ok((
                        401,
                        Cow::Borrowed("/cgi-bin/micromsg-bin/addfavitem"),
                        request,
                    ))
                },
                move |state, raw| Ok((fav::add_reply(&raw)?, state.own_username.clone())),
                guard.clone(),
            )
            .await?;
        Ok(self
            .favorite_confirm_registration(id, guard, |detail| {
                note.matches_readback(detail, id, &owner)
            })
            .await)
    }

    /// Replace an owned legacy note in place, only after rereading precisely
    /// the approved revision. A concurrent server update may still cause a
    /// conflict. No automatic retry, add-item fallback or second write occurs.
    /// Persist and serialize edit intents for this account and ID before use.
    pub async fn favorite_replace_note_guarded<F>(
        &self,
        replacement: fav::FavoriteNoteReplacement,
        current: F,
    ) -> Result<fav::NoteRegistration>
    where
        F: Fn() -> Result<()> + Clone + MaybeSend + 'static,
    {
        use fav::NoteRegistration;
        let lease = self.account_lease()?;
        let guard = move || {
            anyhow::ensure!(lease.current(), "Favorite note account changed");
            current()
        };
        let id = replacement.id();
        let prior = self
            .favorites_details_guarded(vec![id], guard.clone())
            .await?;
        anyhow::ensure!(
            matches!(prior.as_slice(), [detail] if replacement.matches_prior(detail)),
            "Favorite note changed before edit submission"
        );
        let replacement = std::sync::Arc::new(replacement);
        let encoding = replacement.clone();
        let (owner, device) = self
            .account_single_rpc_guarded(
                move |state| {
                    let base = crate::wire::base_request(&state.device, state.uin, 0)?;
                    let request =
                        encoding.encode(&base, &state.own_username, &state.device.device_id)?;
                    Ok((
                        fav::note_revision::CGI,
                        Cow::Borrowed(fav::note_revision::PATH),
                        request,
                    ))
                },
                |state, reply| {
                    fav::note_revision::decode_ack(&reply)?;
                    Ok((state.own_username.clone(), state.device.device_id.clone()))
                },
                guard.clone(),
            )
            .await?;
        let awaiting = NoteRegistration::AwaitingReadback { id };
        if guard().is_err() {
            return Ok(awaiting);
        }
        let result = self
            .favorites_details_guarded(vec![id], guard.clone())
            .await;
        if guard().is_err() {
            return Ok(awaiting);
        }
        if let Ok(items) = result {
            if matches!(items.as_slice(), [detail] if replacement.matches_readback(detail, &owner, &device))
            {
                return Ok(NoteRegistration::Confirmed { id });
            }
        }
        Ok(awaiting)
    }
}
