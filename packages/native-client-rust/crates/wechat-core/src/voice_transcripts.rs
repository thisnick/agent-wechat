//! Turn a voice note into text with WeChat's own transcription, as the
//! official client's voice-to-text menu does (CGIs 546, 547 and 548).
//!
//! The note's encoded audio is the copy in the official profile, downloaded
//! first if it isn't there. WeChat is asked for the text, given the audio in
//! pieces when it asks for it, and polled until the text is final. The text is
//! returned and not stored: nothing here writes to the profile or a sidecar.
use super::*;
use anyhow::ensure;
use wechat_protocol::voice_trans::{VoiceTransInput, VoiceTransScene};

/// Stored type of a voice note.
const VOICE_MESSAGE: i64 = 34;
/// How long to wait for the text after the audio was sent. WeChat answered
/// within one poll for notes of up to a minute.
const RESULT_WAIT: Duration = Duration::from_secs(60);

/// The text of a voice note.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct VoiceTranscript {
    /// ID of the voice message.
    pub message_id: String,
    /// The recognised text. Empty when WeChat heard no speech.
    pub text: String,
}

/// One network step of a transcription.
enum Call {
    Check,
    Upload { start: u32, len: u32 },
    Result,
}

/// What a step returned: the transcription protocol without its transport.
enum Reply {
    Check(wechat_protocol::voice_trans::CheckVoiceReply),
    Upload(wechat_protocol::voice_trans::UploadVoiceTransReply),
    Result(wechat_protocol::voice_trans::VoiceTransResult),
}

/// Run a transcription over `call`, pausing with `pause`.
///
/// The upload ends when every byte was sent: after the last piece WeChat names
/// 0 as the next byte, so that answer is not a place to continue from.
fn transcribe(
    total: u32,
    mut call: impl FnMut(Call) -> Result<Reply>,
    mut pause: impl FnMut(Duration) -> Result<()>,
) -> Result<String> {
    let Reply::Check(check) = call(Call::Check)? else {
        bail!(codes::VOICE_TRANSCRIPTION_FAILED);
    };
    if check.result.finished {
        return Ok(check.result.text);
    }
    if let Some(upload) = check.upload {
        let mut start = upload.start;
        while start < total {
            let len = upload.chunk_len.min(total - start);
            let Reply::Upload(reply) = call(Call::Upload { start, len })? else {
                bail!(codes::VOICE_TRANSCRIPTION_FAILED);
            };
            let sent = start + len;
            if sent == total {
                break;
            }
            // WeChat may have kept less than was sent, but never nothing.
            let next = reply.next_start_pos.unwrap_or(sent);
            ensure!(
                next > start && next <= sent,
                codes::VOICE_TRANSCRIPTION_FAILED
            );
            start = next;
        }
    }
    let (mut wait, mut waited) = (check.poll_interval_secs, Duration::ZERO);
    while waited < RESULT_WAIT {
        let step = Duration::from_secs(wait.max(1).into());
        pause(step)?;
        waited += step;
        let Reply::Result(polled) = call(Call::Result)? else {
            bail!(codes::VOICE_TRANSCRIPTION_FAILED);
        };
        if polled.result.finished {
            return Ok(polled.result.text);
        }
        wait = polled.poll_interval_secs;
    }
    bail!(codes::VOICE_TRANSCRIPTION_TIMEOUT)
}

/// The two ends of a saved message as WeChat addressed it: a group message
/// goes from the room to this account, or from this account to the room.
fn voice_note(
    message: &wechat_profile::Message,
    own: &str,
    audio: Vec<u8>,
) -> Result<VoiceTransInput> {
    ensure!(
        message.message_type == VOICE_MESSAGE,
        codes::VOICE_MESSAGE_REQUIRED
    );
    let peer = message
        .peer
        .clone()
        .filter(|peer| !peer.is_empty())
        .context(codes::VOICE_MESSAGE_REQUIRED)?;
    let server_id = message
        .server_message_id
        .as_deref()
        .and_then(|id| id.parse::<u64>().ok())
        .filter(|id| *id != 0)
        .context(codes::VOICE_MESSAGE_REQUIRED)?;
    let scene = if crate::pats::is_group(&peer) {
        VoiceTransScene::Group
    } else {
        VoiceTransScene::Direct
    };
    let (from_user, to_user) = if message.outgoing == Some(true) {
        (own.to_owned(), peer)
    } else {
        (peer, own.to_owned())
    };
    Ok(VoiceTransInput {
        voice_id: format!("wx_{server_id}"),
        msg_id: message.id.local_id.parse().unwrap_or(0),
        new_msg_id: server_id,
        from_user,
        to_user,
        scene,
        audio,
    })
}

impl Core {
    /// The text of the voice note `message_id`, from WeChat's transcription.
    /// Asking again transcribes the note again.
    pub async fn transcribe_voice(
        self: &Arc<Self>,
        account: &str,
        message_id: &str,
    ) -> Result<VoiceTranscript> {
        if self.stopping.load(Ordering::Acquire) {
            bail!(codes::SERVICE_STOPPING);
        }
        crate::source_message_id(message_id)?;
        if self.account_status(account)?["authenticated"] != true {
            bail!(codes::AUTH_REQUIRED);
        }
        // Refuse another kind of message before looking for its audio.
        let (owned, id) = (account.to_owned(), message_id.to_owned());
        self.read(account, move |core| {
            let own = core.account_state(&owned)?.own_username.clone();
            voice_note(&core.saved_message(&owned, &id, &own)?, &own, Vec::new())
        })
        .await?;
        let audio = self.voice_audio(account, message_id).await?;
        self.session_request(account, "voice_transcription", |fence| async move {
            let guard = self.lock_account(account).await?;
            let (core, account) = (self.clone(), account.to_owned());
            let message_id = message_id.to_owned();
            blocking(move || {
                let permit = crate::account_network::AccountNetworkPermit {
                    guard: Some(guard),
                    runtime: tokio::runtime::Handle::current(),
                };
                let text = core.request_transcript(&account, &message_id, audio, &fence, permit)?;
                Ok(VoiceTranscript { message_id, text })
            })
            .await
        })
        .await
    }

    fn saved_message(
        &self,
        account: &str,
        message_id: &str,
        own: &str,
    ) -> Result<wechat_profile::Message> {
        Ok(self
            .profile_reader_owned(account)?
            .message(&crate::source_message_id(message_id)?, Some(own))?)
    }

    /// The note's encoded audio in a format WeChat transcribes.
    async fn voice_audio(self: &Arc<Self>, account: &str, message_id: &str) -> Result<Vec<u8>> {
        let (core, owned, id) = (self.clone(), account.to_owned(), message_id.to_owned());
        let asset = blocking(move || core.media_assets(&owned, &id))
            .await?
            .into_iter()
            .find(|asset| asset.variant == crate::MediaVariant::Encoded)
            .context(codes::VOICE_AUDIO_UNAVAILABLE)?;
        let asset = if asset.state == "available" {
            asset
        } else {
            self.download_source_asset(account, message_id, &asset, &AtomicBool::new(false))
                .await?
                .context(codes::VOICE_AUDIO_UNAVAILABLE)?
        };
        let (core, owned) = (self.clone(), account.to_owned());
        blocking(move || {
            let bytes = core
                .media_content(&owned, &asset.id)
                .context(codes::VOICE_AUDIO_UNAVAILABLE)?
                .bytes;
            crate::media::voice::transcription_audio(bytes, || {
                ensure!(
                    !core.stopping.load(Ordering::Acquire),
                    codes::SERVICE_STOPPING
                );
                Ok(())
            })
        })
        .await
    }

    /// Ask WeChat for the text. The account lock is released during every
    /// request and pause, and a sign-out in between ends the transcription.
    fn request_transcript(
        &self,
        account: &str,
        message_id: &str,
        audio: Vec<u8>,
        fence: &SessionFence,
        permit: crate::account_network::AccountNetworkPermit,
    ) -> Result<String> {
        let mut state = self.session_state(account, fence)?;
        let own = state.own_username.clone();
        let note = voice_note(&self.saved_message(account, message_id, &own)?, &own, audio)?;
        let expected = self
            .store
            .runtime(account, "account-state")?
            .context(codes::AUTH_REQUIRED)?;
        let desired = self.store.runtime(account, "desired")?;
        let permit = std::cell::RefCell::new(permit);
        let text = transcribe(
            u32::try_from(note.audio.len())?,
            |call| {
                self.session_state(account, fence)?;
                permit
                    .borrow_mut()
                    .transfer(self, account, || {
                        let upstream = self.account_upstream(account)?;
                        Ok(match call {
                            Call::Check => {
                                Reply::Check(upstream.check_voice_trans(&mut state, &note)?)
                            }
                            Call::Upload { start, len } => Reply::Upload(
                                upstream.upload_voice_for_trans(&mut state, &note, start, len)?,
                            ),
                            Call::Result => Reply::Result(
                                upstream.get_voice_trans_result(&mut state, &note.voice_id)?,
                            ),
                        })
                    })
                    .map_err(refused)
            },
            |step| {
                if self.stopping.load(Ordering::Acquire) {
                    bail!(codes::SERVICE_STOPPING);
                }
                permit.borrow_mut().transfer(self, account, || {
                    std::thread::sleep(step);
                    Ok(())
                })
            },
        );
        let _ = self.save_network_state(account, &state, &expected, fence, desired.as_deref());
        text
    }
}

/// Give a refusal by the transcription service its own code. A sign-in problem
/// keeps the one it has.
fn refused(error: anyhow::Error) -> anyhow::Error {
    match wechat_protocol::ServiceRejected::find(&error) {
        Some(rejected)
            if rejected.service == wechat_protocol::Service::VoiceTranscription
                && !wechat_protocol::is_session_rejected(&error) =>
        {
            error.context(codes::VOICE_TRANSCRIPTION_FAILED)
        }
        _ => error,
    }
}

#[cfg(test)]
#[path = "voice_transcripts_tests.rs"]
mod tests;
