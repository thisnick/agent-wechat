//! Turn a voice note into text with WeChat's own transcription, as the
//! official client's voice-to-text menu does (CGIs 546, 547 and 548).
//!
//! The note's encoded audio is the copy in the official profile, downloaded
//! first if it isn't there. WeChat is asked for the text, given the audio in
//! pieces when it asks for it, and polled until the text is final. The
//! outcome is saved with the message in the official profile, and a saved text
//! is returned without asking WeChat again.
use super::*;
use crate::downloads::MSG_TYPE_VOICE;
use anyhow::ensure;
use std::future::Future;
use wechat_error::ErrorCode;
use wechat_profile::{MessageResult, SavedTranscript};
use wechat_protocol::voice_trans::{VoiceTransInput, VoiceTransScene, MAX_VOICE_TRANS_CHUNK_BYTES};

/// How long sending the audio may take, counting WeChat's replies.
const UPLOAD_WAIT: Duration = Duration::from_secs(60);
/// The most pieces to send. WeChat asks for 16 KiB each, so a note of a minute
/// takes a few.
const MAX_PIECES: u32 = 512;
/// How long to wait for the text after the audio was sent, counting WeChat's
/// replies. It answered within one poll for notes of up to a minute.
const RESULT_WAIT: Duration = Duration::from_secs(60);
/// The message IDs of notes without speech, by account.
pub(super) type SilentNotes = BTreeMap<String, std::collections::HashSet<String>>;
/// The most notes without speech to remember for an account.
const MAX_SILENT_NOTES: usize = 4096;
/// How soon a pause notices that the daemon is stopping.
const STOP_CHECK: Duration = Duration::from_millis(250);

/// One network step of a transcription.
enum Call {
    Check,
    Upload { start: u32, len: u32 },
    Result,
}

/// What a step returned.
enum Reply {
    Check(wechat_protocol::voice_trans::CheckVoiceReply),
    Upload(wechat_protocol::voice_trans::UploadVoiceTransReply),
    Result(wechat_protocol::voice_trans::VoiceTransResult),
}

/// What a transcription needs besides the protocol: its requests and a clock.
trait Steps {
    fn call(&mut self, call: Call) -> impl Future<Output = Result<Reply>> + Send;
    fn pause(&mut self, length: Duration) -> impl Future<Output = Result<()>> + Send;
    /// Time since any fixed moment.
    fn clock(&self) -> Duration;
}

/// Where the upload continues after the piece from `start` to `sent`, or
/// `None` when WeChat has every byte. It may have kept less than was sent, but
/// never nothing.
fn next_piece(
    reply: &wechat_protocol::voice_trans::UploadVoiceTransReply,
    start: u32,
    sent: u32,
    total: u32,
) -> Result<Option<u32>> {
    let next = match reply.next_start_pos {
        // After the last piece WeChat names 0 as the next byte, and no length.
        Some(0) if sent == total && reply.next_len.unwrap_or(0) == 0 => total,
        Some(next) => next,
        None => sent,
    };
    ensure!(
        next > start && next <= sent,
        codes::VOICE_TRANSCRIPTION_FAILED
    );
    Ok((next < total).then_some(next))
}

/// Send WeChat the pieces of the audio it asks for.
async fn upload(
    total: u32,
    wanted: wechat_protocol::voice_trans::VoiceTransUpload,
    steps: &mut impl Steps,
) -> Result<()> {
    ensure!(wanted.start <= total, codes::VOICE_TRANSCRIPTION_FAILED);
    let (began, mut pieces, mut chunk) = (steps.clock(), 0, wanted.chunk_len);
    let mut position = (wanted.start < total).then_some(wanted.start);
    while let Some(start) = position {
        ensure!(pieces < MAX_PIECES, codes::VOICE_TRANSCRIPTION_FAILED);
        ensure!(
            steps.clock() - began < UPLOAD_WAIT,
            codes::VOICE_TRANSCRIPTION_TIMEOUT
        );
        pieces += 1;
        let len = chunk.min(total - start);
        let Reply::Upload(reply) = steps.call(Call::Upload { start, len }).await? else {
            bail!(codes::VOICE_TRANSCRIPTION_FAILED);
        };
        position = next_piece(&reply, start, start + len, total)?;
        chunk = reply
            .next_len
            .filter(|len| (1..=MAX_VOICE_TRANS_CHUNK_BYTES as u32).contains(len))
            .unwrap_or(chunk);
    }
    Ok(())
}

/// Ask for the text of a note of `total` bytes, send the audio if WeChat wants
/// it, and poll until the text is final.
async fn transcribe(total: u32, steps: &mut impl Steps) -> Result<String> {
    let Reply::Check(check) = steps.call(Call::Check).await? else {
        bail!(codes::VOICE_TRANSCRIPTION_FAILED);
    };
    if check.result.finished {
        return Ok(check.result.text);
    }
    if let Some(wanted) = check.upload {
        upload(total, wanted, steps).await?;
    }
    let (began, mut wait) = (steps.clock(), check.poll_interval_secs);
    while steps.clock() - began < RESULT_WAIT {
        steps.pause(Duration::from_secs(wait.max(1).into())).await?;
        let Reply::Result(polled) = steps.call(Call::Result).await? else {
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
    audio: Arc<[u8]>,
) -> Result<VoiceTransInput> {
    ensure!(
        message.message_type == MSG_TYPE_VOICE,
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
    /// The text of the voice note `message_id`: the one saved with the message,
    /// or else WeChat's transcription, which is then saved there. An attempt
    /// that fails is saved too, and can be repeated. A note without speech is
    /// an answer with the status `failed`, and WeChat isn't asked about it again.
    pub async fn transcribe_voice(
        self: &Arc<Self>,
        account: &str,
        message_id: &str,
    ) -> Result<MessageTranscript> {
        self.ensure_running()?;
        // One spelling of the ID, for the lock and the notes without speech.
        let message_id = &crate::message_id(&crate::source_message_id(message_id)?)?;
        let (saved, _) = self.voice_message(account, message_id).await?;
        if let Some(saved @ SavedTranscript::Done(_)) = saved {
            return Ok(saved.into());
        }
        ensure!(self.signed_in(account).await?, codes::AUTH_REQUIRED);
        let _gate = self.lock_message_result(account, message_id).await?;
        let (saved, format) = self.voice_message(account, message_id).await?;
        if let Some(saved @ SavedTranscript::Done(_)) = saved {
            return Ok(saved.into());
        }
        let silent = |notes: &SilentNotes| {
            notes
                .get(account)
                .is_some_and(|notes| notes.contains(message_id))
        };
        if silent(&*self.silent_notes()?) {
            return Ok(SavedTranscript::Failed.into());
        }
        let answer = self.new_transcript(account, message_id, format).await;
        self.save_transcript(account, message_id, &answer).await;
        let text = answer?;
        // It may have been recalled meanwhile.
        let (saved, _) = self.voice_message(account, message_id).await?;
        Ok(if text.is_empty() {
            // Without the saved mark, the next request has to save it.
            if saved == Some(SavedTranscript::Failed) {
                let mut silent = self.silent_notes()?;
                let notes = silent.entry(account.to_owned()).or_default();
                if notes.len() >= MAX_SILENT_NOTES {
                    notes.clear();
                }
                notes.insert(message_id.clone());
            }
            SavedTranscript::Failed.into()
        } else {
            SavedTranscript::Done(text).into()
        })
    }

    /// The notes WeChat heard no speech in since the daemon started. The
    /// profile keeps the same mark for them as for a failed attempt, so without
    /// this every request would ask WeChat again.
    fn silent_notes(&self) -> Result<std::sync::MutexGuard<'_, SilentNotes>> {
        self.silent_notes
            .lock()
            .map_err(|_| anyhow::anyhow!("transcripts unavailable"))
    }

    pub(crate) fn forget_silent_notes(&self, account: &str) {
        if let Ok(mut notes) = self.silent_notes.lock() {
            notes.remove(account);
        }
    }

    /// The transcript saved with a voice note, and the format its audio has.
    /// Refuses another kind of message.
    async fn voice_message(
        self: &Arc<Self>,
        account: &str,
        message_id: &str,
    ) -> Result<(Option<SavedTranscript>, Option<u32>)> {
        let (owned, id) = (account.to_owned(), message_id.to_owned());
        self.read_for_result(account, move |core| {
            let own = core.profile_username(&owned)?.unwrap_or_default();
            let message = core.unrecalled_message(&owned, &id, &own)?;
            voice_note(&message, &own, Arc::default())?;
            let xml = message.content.text.as_deref().unwrap_or_default();
            let format = crate::media::voice::parse_voice_xml(xml, message.peer.as_deref())
                .and_then(|meta| meta.voice_format);
            Ok((message.saved_transcript(), format))
        })
        .await
    }

    /// Get the note's audio and ask WeChat for its text.
    async fn new_transcript(
        self: &Arc<Self>,
        account: &str,
        message_id: &str,
        format: Option<u32>,
    ) -> Result<String> {
        let audio = self.voice_audio(account, message_id, format).await?;
        self.session_request(account, "voice_transcription", |fence| async move {
            self.request_transcript(account, message_id, audio, fence)
                .await
        })
        .await
    }

    /// Save the outcome of a transcription with the message, as the official
    /// client does: the text, or that there was none. An attempt that this
    /// daemon or the account's session ended has no outcome. The caller gets
    /// its answer even if it can't be saved.
    async fn save_transcript(
        self: &Arc<Self>,
        account: &str,
        message_id: &str,
        answer: &Result<String>,
    ) {
        let text = match answer {
            Ok(text) => text.clone(),
            Err(error) if attempt_failed(error) => String::new(),
            Err(_) => return,
        };
        let saved = async {
            let guard = self.lock_account(account).await?;
            let (core, account, id) = (self.clone(), account.to_owned(), message_id.to_owned());
            blocking(move || {
                let _guard = guard;
                core.ensure_running()?;
                if core.account_status(&account)?["authenticated"] != true {
                    return Ok(false);
                }
                // The recall may not have reached the profile yet.
                let own = core.profile_username(&account)?.unwrap_or_default();
                core.unrecalled_message(&account, &id, &own)?;
                let result = if text.is_empty() {
                    MessageResult::TranscriptFailed
                } else {
                    MessageResult::Transcript(&text)
                };
                core.save_message_result(&account, &id, result)
            })
            .await
        };
        if let Err(error) = saved.await {
            eprintln!("[wechat-voice] transcription outcome not saved: {error:#}");
        }
    }

    /// The note's encoded audio in a form WeChat transcribes. `format` is the
    /// one the message names.
    async fn voice_audio(
        self: &Arc<Self>,
        account: &str,
        message_id: &str,
        format: Option<u32>,
    ) -> Result<Arc<[u8]>> {
        let (_, assets) = self
            .media(account)
            .assets(vec![message_id.to_owned()])
            .await?
            .pop()
            .context(codes::VOICE_AUDIO_UNAVAILABLE)?;
        let asset = assets
            .map_err(unusable_audio)?
            .into_iter()
            .find(|asset| asset.variant == crate::MediaVariant::Encoded)
            .context(codes::VOICE_AUDIO_UNAVAILABLE)?;
        let asset_id = if asset.state == "available" {
            asset.id
        } else {
            self.download_audio(account, message_id, &asset).await?
        };
        let owned = account.to_owned();
        let bytes = self
            .read(account, move |core| core.media_content(&owned, &asset_id))
            .await
            .map_err(unusable_audio)?
            .bytes;
        let core = self.clone();
        blocking(move || {
            crate::media::voice::transcription_audio(bytes, format, || core.ensure_running())
                .map_err(not_converted)
        })
        .await
        .map(Into::into)
    }

    /// Download the note's audio and return the ID of its copy.
    async fn download_audio(
        self: &Arc<Self>,
        account: &str,
        message_id: &str,
        asset: &crate::MediaAsset,
    ) -> Result<String> {
        let started = self.start_source_download(account, message_id, asset).await;
        let job = started.map_err(|error| match ErrorCode::of(&error) {
            Some(code) => not_downloaded(Some(code.as_str())),
            None => error,
        })?;
        let kept = AtomicBool::new(false);
        // A download waits while the account is disconnected.
        let job = tokio::select! {
            job = self.finish_source_download(account, job, &kept) => job?,
            ended = self.downloads_stopped(account) => return Err(ended),
        };
        if job.state != "available" {
            self.can_download(account).await?;
        }
        job.asset_id
            .filter(|_| job.state == "available")
            .ok_or_else(|| not_downloaded(job.reason.as_deref()))
    }

    /// Errors when the account is signed out or disconnected, or the daemon stops.
    async fn can_download(self: &Arc<Self>, account: &str) -> Result<()> {
        let (core, name) = (self.clone(), account.to_owned());
        blocking(move || {
            core.ensure_running()?;
            let signed_in = core.account_status(&name)?["authenticated"] == true;
            ensure!(signed_in, codes::AUTH_REQUIRED);
            ensure!(
                !core.media_network_suspended(&name)?,
                codes::SESSION_SUPERSEDED
            );
            Ok(())
        })
        .await
    }

    /// Wait until the account can't download any more, and say why.
    async fn downloads_stopped(self: &Arc<Self>, account: &str) -> anyhow::Error {
        loop {
            tokio::time::sleep(STOP_CHECK).await;
            if let Err(error) = self.can_download(account).await {
                return error;
            }
        }
    }

    fn ensure_running(&self) -> Result<()> {
        ensure!(
            !self.stopping.load(Ordering::Acquire),
            codes::SERVICE_STOPPING
        );
        Ok(())
    }

    /// Ask WeChat for the text. Each request holds a blocking thread only
    /// while it is out, so a caller that goes away ends the transcription.
    async fn request_transcript(
        self: &Arc<Self>,
        account: &str,
        message_id: &str,
        audio: Arc<[u8]>,
        fence: SessionFence,
    ) -> Result<String> {
        let (total, owned, id) = (
            u32::try_from(audio.len())?,
            account.to_owned(),
            message_id.to_owned(),
        );
        let note = self
            .read(account, move |core| {
                let own = core.account_state(&owned)?.own_username.clone();
                voice_note(&core.unrecalled_message(&owned, &id, &own)?, &own, audio)
            })
            .await?;
        let mut steps = Live {
            core: self,
            account,
            fence,
            note: Arc::new(note),
            began: Instant::now(),
        };
        transcribe(total, &mut steps).await
    }

    /// One request of a transcription, with the account lock released while it
    /// is out. A reply on a session that ended meanwhile is not returned.
    fn transcription_step(
        &self,
        account: &str,
        fence: &SessionFence,
        note: &VoiceTransInput,
        call: Call,
        guard: tokio::sync::OwnedMutexGuard<()>,
    ) -> Result<Reply> {
        self.ensure_running()?;
        let mut state = self.session_state(account, fence)?;
        let expected = self
            .store
            .runtime(account, "account-state")?
            .context(codes::AUTH_REQUIRED)?;
        let desired = self.store.runtime(account, "desired")?;
        let mut permit = crate::account_network::AccountNetworkPermit {
            guard: Some(guard),
            runtime: tokio::runtime::Handle::current(),
        };
        let reply = permit
            .transfer(self, account, || {
                let upstream = self.account_upstream(account)?;
                Ok(match call {
                    Call::Check => Reply::Check(upstream.check_voice_trans(&mut state, note)?),
                    Call::Upload { start, len } => Reply::Upload(
                        upstream.upload_voice_for_trans(&mut state, note, start, len)?,
                    ),
                    Call::Result => {
                        Reply::Result(upstream.get_voice_trans_result(&mut state, &note.voice_id)?)
                    }
                })
            })
            .map_err(|error| {
                failed(self.interrupted_request_error(
                    account,
                    fence,
                    desired.as_deref(),
                    true,
                    error,
                ))
            })?;
        self.ensure_running()?;
        self.save_network_state(account, &state, &expected, fence, desired.as_deref())?;
        Ok(reply)
    }
}

/// The account's own requests.
struct Live<'a> {
    core: &'a Arc<Core>,
    account: &'a str,
    fence: SessionFence,
    note: Arc<VoiceTransInput>,
    began: Instant,
}

impl Steps for Live<'_> {
    async fn call(&mut self, call: Call) -> Result<Reply> {
        let guard = self.core.lock_account(self.account).await?;
        let (core, account) = (self.core.clone(), self.account.to_owned());
        let (fence, note) = (self.fence.clone(), self.note.clone());
        blocking(move || core.transcription_step(&account, &fence, &note, call, guard)).await
    }
    async fn pause(&mut self, length: Duration) -> Result<()> {
        let end = Instant::now() + length;
        loop {
            self.core.ensure_running()?;
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            tokio::time::sleep(left.min(STOP_CHECK)).await;
        }
    }
    fn clock(&self) -> Duration {
        self.began.elapsed()
    }
}

/// Give a reason why audio can't be had or read its own code. What isn't about
/// the audio stays as it is. That includes an error without a code, which is a
/// failure of our own store.
fn unusable_audio(error: anyhow::Error) -> anyhow::Error {
    const KEPT: [ErrorCode; 6] = [
        codes::AUTH_REQUIRED,
        codes::MEDIA_ENCODER_UNAVAILABLE,
        codes::MESSAGE_NOT_FOUND,
        codes::MESSAGE_RECALLED,
        codes::PROFILE_BUSY,
        codes::SERVICE_STOPPING,
    ];
    match ErrorCode::of(&error) {
        Some(code) if !KEPT.contains(&code) => error.context(codes::VOICE_AUDIO_UNAVAILABLE),
        _ => error,
    }
}

/// An error without a code is about the audio, unless a temporary file of the
/// conversion failed.
fn not_converted(error: anyhow::Error) -> anyhow::Error {
    if crate::media::voice::local_file_failed(&error) {
        return error;
    }
    if ErrorCode::of(&error).is_none() {
        return error.context(codes::VOICE_AUDIO_UNAVAILABLE);
    }
    unusable_audio(error)
}

/// Why a download gave no audio. A reason that isn't about the audio keeps its
/// code, or gets the one a request on a session that ended has.
fn not_downloaded(reason: Option<&str>) -> anyhow::Error {
    const OTHER: [(ErrorCode, ErrorCode); 6] = [
        (codes::AUTH_REQUIRED, codes::AUTH_REQUIRED),
        (
            codes::MEDIA_AUTHORIZATION_CHANGED,
            codes::SESSION_SUPERSEDED,
        ),
        (codes::MEDIA_DISCONNECTED, codes::SESSION_SUPERSEDED),
        (codes::MEDIA_QUEUE_FULL, codes::MEDIA_QUEUE_FULL),
        (codes::MESSAGE_RECALLED, codes::MESSAGE_RECALLED),
        (codes::SERVICE_STOPPING, codes::SERVICE_STOPPING),
    ];
    let other = OTHER.iter().find(|(code, _)| reason == Some(code.as_str()));
    let code = other.map_or(codes::VOICE_AUDIO_UNAVAILABLE, |(_, code)| *code);
    anyhow::Error::from(code)
}

/// Give a refusal, a reply that can't be read or a failed connection its own
/// code. A sign-in problem and an error that has a code keep the one they have.
fn failed(error: anyhow::Error) -> anyhow::Error {
    if ErrorCode::of(&error).is_some() || wechat_protocol::is_session_rejected(&error) {
        return error;
    }
    error.context(codes::VOICE_TRANSCRIPTION_FAILED)
}

/// Whether an error is the outcome of a transcription: the audio, the
/// connection or WeChat's answer was no good. Any other says nothing about the
/// note.
fn attempt_failed(error: &anyhow::Error) -> bool {
    const FAILURES: [ErrorCode; 3] = [
        codes::VOICE_AUDIO_UNAVAILABLE,
        codes::VOICE_TRANSCRIPTION_FAILED,
        codes::VOICE_TRANSCRIPTION_TIMEOUT,
    ];
    ErrorCode::of(error).is_some_and(|code| FAILURES.contains(&code))
}

#[cfg(test)]
#[path = "voice_transcripts_tests.rs"]
mod tests;
