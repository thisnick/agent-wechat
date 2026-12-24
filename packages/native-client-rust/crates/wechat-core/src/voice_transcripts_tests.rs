//! Voice-to-text over a scripted network, with synthetic audio.
use super::*;
use std::sync::Mutex;
use wechat_protocol::voice_trans::{
    CheckVoiceReply, UploadVoiceTransReply, VoiceTransResult, VoiceTransText, VoiceTransUpload,
};

fn check(upload: Option<(u32, u32)>, text: &str, finished: bool) -> CheckVoiceReply {
    CheckVoiceReply {
        upload: upload.map(|(start, chunk_len)| VoiceTransUpload { start, chunk_len }),
        result: VoiceTransText {
            text: text.into(),
            finished,
        },
        poll_interval_secs: 2,
    }
}

fn result(text: &str, finished: bool) -> VoiceTransResult {
    VoiceTransResult {
        result: VoiceTransText {
            text: text.into(),
            finished,
        },
        poll_interval_secs: 2,
    }
}

/// Scripted replies and a clock that each request and pause moves on.
struct Script {
    replies: std::vec::IntoIter<Reply>,
    round_trip: Duration,
    clock: Duration,
    pieces: Vec<(u32, u32)>,
    pauses: usize,
}

impl Steps for Script {
    async fn call(&mut self, call: Call) -> Result<Reply> {
        self.clock += self.round_trip;
        if let Call::Upload { start, len } = call {
            self.pieces.push((start, len));
        }
        self.replies.next().context("unexpected request")
    }
    async fn pause(&mut self, length: Duration) -> Result<()> {
        self.clock += length;
        self.pauses += 1;
        Ok(())
    }
    fn clock(&self) -> Duration {
        self.clock
    }
}

/// Run a transcription over scripted replies that each take `round_trip`.
async fn run_slowly(
    total: u32,
    round_trip: Duration,
    replies: Vec<Reply>,
) -> (Result<String>, Script) {
    let mut script = Script {
        replies: replies.into_iter(),
        round_trip,
        clock: Duration::ZERO,
        pieces: vec![],
        pauses: 0,
    };
    let text = transcribe(total, &mut script).await;
    (text, script)
}

async fn run(total: u32, replies: Vec<Reply>) -> (Result<String>, Vec<(u32, u32)>, usize) {
    let (text, script) = run_slowly(total, Duration::ZERO, replies).await;
    (text, script.pieces, script.pauses)
}

fn sent(next: u32, len: u32) -> Reply {
    Reply::Upload(UploadVoiceTransReply {
        next_start_pos: Some(next),
        next_len: Some(len),
    })
}

#[tokio::test]
async fn an_upload_ends_when_every_byte_was_sent_not_at_the_returned_position() {
    let (text, pieces, pauses) = run(
        20_000,
        vec![
            Reply::Check(check(Some((0, 16_384)), "", false)),
            sent(16_384, 3_616),
            // After the last piece WeChat names 0 as the next byte.
            sent(0, 0),
            Reply::Result(result("hel", false)),
            Reply::Result(result("hello", true)),
        ],
    )
    .await;
    assert_eq!(text.unwrap(), "hello");
    assert_eq!(pieces, [(0, 16_384), (16_384, 3_616)]);
    assert_eq!(pauses, 2);
}

#[tokio::test]
async fn an_upload_resumes_where_wechat_says_and_never_goes_back() {
    let (text, pieces, _) = run(
        30,
        vec![
            Reply::Check(check(Some((10, 10)), "", false)),
            sent(15, 10),
            // Now it wants smaller pieces.
            sent(25, 3),
            sent(28, 3),
            // It kept one byte less than the last piece had.
            sent(29, 1),
            sent(0, 0),
            Reply::Result(result("", true)),
        ],
    )
    .await;
    assert_eq!(text.unwrap(), "");
    assert_eq!(pieces, [(10, 10), (15, 10), (25, 3), (28, 2), (29, 1)]);

    // Back to the start, no progress, further than was sent, or done too soon.
    for bad in [sent(0, 10), sent(10, 10), sent(21, 9), sent(0, 0)] {
        let (text, pieces, _) = run(
            30,
            vec![Reply::Check(check(Some((10, 10)), "", false)), bad],
        )
        .await;
        assert!(codes::VOICE_TRANSCRIPTION_FAILED.is(&text.unwrap_err()));
        assert_eq!(pieces.len(), 1);
    }
    // The same after the last piece: it kept nothing of it.
    for bad in [sent(0, 30), sent(31, 1)] {
        let (text, ..) = run(30, vec![Reply::Check(check(Some((0, 30)), "", false)), bad]).await;
        assert!(codes::VOICE_TRANSCRIPTION_FAILED.is(&text.unwrap_err()));
    }
    // An upload that starts past the end.
    let (text, pieces, _) = run(30, vec![Reply::Check(check(Some((31, 10)), "", false))]).await;
    assert!(codes::VOICE_TRANSCRIPTION_FAILED.is(&text.unwrap_err()));
    assert!(pieces.is_empty());
}

#[tokio::test]
async fn an_upload_has_a_limited_number_of_pieces_and_a_time_limit() {
    let mut replies = vec![Reply::Check(check(Some((0, 1)), "", false))];
    replies.extend((1..2_000).map(|next| sent(next, 1)));
    let (text, pieces, _) = run(2_000, replies).await;
    assert!(codes::VOICE_TRANSCRIPTION_FAILED.is(&text.unwrap_err()));
    assert_eq!(pieces.len(), MAX_PIECES as usize);

    let mut replies = vec![Reply::Check(check(Some((0, 10)), "", false))];
    replies.extend((1..100).map(|piece| sent(piece * 10, 10)));
    let (text, script) = run_slowly(1_000, Duration::from_secs(20), replies).await;
    assert!(codes::VOICE_TRANSCRIPTION_TIMEOUT.is(&text.unwrap_err()));
    assert_eq!(script.pieces.len(), 3);
}

#[tokio::test]
async fn text_wechat_already_has_needs_no_upload() {
    let (text, pieces, pauses) = run(9, vec![Reply::Check(check(None, "known", true))]).await;
    assert_eq!(text.unwrap(), "known");
    assert!(pieces.is_empty() && pauses == 0);
    // Without a request for the audio, the text is polled for.
    let (text, pieces, pauses) = run(
        9,
        vec![
            Reply::Check(check(None, "", false)),
            Reply::Result(result("later", true)),
        ],
    )
    .await;
    assert_eq!(text.unwrap(), "later");
    assert!(pieces.is_empty() && pauses == 1);
}

#[tokio::test]
async fn polling_stops_after_a_minute_that_includes_slow_replies() {
    for (round_trip, pauses) in [(0, 30), (10, 5)] {
        let mut replies = vec![Reply::Check(check(None, "", false))];
        replies.extend((0..40).map(|_| Reply::Result(result("part", false))));
        let (text, script) = run_slowly(9, Duration::from_secs(round_trip), replies).await;
        assert!(codes::VOICE_TRANSCRIPTION_TIMEOUT.is(&text.unwrap_err()));
        assert_eq!(script.pauses, pauses);
    }
}

type During = Box<dyn FnOnce() -> Result<()> + Send>;

/// Serves one voice note over CGI and scripts its transcription.
struct VoiceUpstream {
    note: Vec<u8>,
    refuse: bool,
    text: Mutex<&'static str>,
    seen: Mutex<Vec<VoiceTransInput>>,
    uploaded: Mutex<Vec<u8>>,
    downloads: std::sync::atomic::AtomicUsize,
    /// Runs while the text is asked for, and may end that with an error.
    during: Mutex<Option<During>>,
}

impl VoiceUpstream {
    fn during(&self, step: impl FnOnce() -> Result<()> + Send + 'static) {
        *self.during.lock().unwrap() = Some(Box::new(step));
    }
}

impl crate::upstream::Upstream for Arc<VoiceUpstream> {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn download_voice(
        &self,
        _: &mut AccountState,
        _: u64,
        _: u32,
        offset: u32,
    ) -> Result<wechat_protocol::wire::VoiceChunk> {
        self.downloads.fetch_add(1, Ordering::SeqCst);
        assert_eq!(offset, 0);
        let length = self.note.len() as u32;
        Ok(wechat_protocol::wire::VoiceChunk {
            offset,
            next_offset: length,
            total_length: length,
            complete: true,
            bytes: self.note.clone(),
            echoed_server_id: None,
            offset_matches: true,
        })
    }
    fn check_voice_trans(
        &self,
        _: &mut AccountState,
        input: &VoiceTransInput,
    ) -> Result<CheckVoiceReply> {
        self.seen.lock().unwrap().push(input.clone());
        Ok(check(Some((0, 16_384)), "", false))
    }
    fn upload_voice_for_trans(
        &self,
        _: &mut AccountState,
        input: &VoiceTransInput,
        start: u32,
        len: u32,
    ) -> Result<UploadVoiceTransReply> {
        if self.refuse {
            // Base response code -2.
            return wechat_protocol::voice_trans::decode_upload_voice_for_trans(
                b"\x0a\x0b\x08\xfe\xff\xff\xff\xff\xff\xff\xff\xff\x01",
            );
        }
        let piece = &input.audio[start as usize..(start + len) as usize];
        self.uploaded.lock().unwrap().extend(piece);
        Ok(UploadVoiceTransReply {
            next_start_pos: Some(0),
            next_len: Some(0),
        })
    }
    fn get_voice_trans_result(
        &self,
        _: &mut AccountState,
        voice_id: &str,
    ) -> Result<VoiceTransResult> {
        assert_eq!(voice_id, self.seen.lock().unwrap()[0].voice_id);
        let step = self.during.lock().unwrap().take();
        step.map_or(Ok(()), |step| step())?;
        Ok(result(*self.text.lock().unwrap(), true))
    }
}

fn silk_note() -> Vec<u8> {
    let tone: Vec<i16> = (0..8_000)
        .map(|i| ((f64::from(i) * 0.17).sin() * 8_000.0) as i16)
        .collect();
    wechat_protocol::silk::encode(&tone).unwrap()
}

/// A signed-in account, and WeChat with one voice note to download.
fn account(note: Vec<u8>, refuse: bool) -> (tempfile::TempDir, Arc<Core>, Arc<VoiceUpstream>) {
    let upstream = Arc::new(VoiceUpstream {
        note,
        refuse,
        text: Mutex::new("hello there"),
        seen: Mutex::default(),
        uploaded: Mutex::default(),
        downloads: Default::default(),
        during: Mutex::default(),
    });
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::with_upstream(store, None, Arc::new(upstream.clone())).unwrap();
    let state = super::super::sync_projection::encrypted_roundtrip::state();
    core.test_managed_profile("one", &state).unwrap();
    (temporary, core, upstream)
}

/// An account whose chat with `peer` holds the voice note `VoiceUpstream`
/// serves, sent by the account and not downloaded yet.
fn fixture(peer: &str, refuse: bool) -> (tempfile::TempDir, Arc<Core>, Arc<VoiceUpstream>, String) {
    let (temporary, core, upstream) = account(silk_note(), refuse);
    let xml = format!(
        "<msg><voicemsg voiceformat='4' length='{}' voicelength='500' endflag='1'/></msg>",
        upstream.note.len()
    );
    let source = core
        .project_accepted_media("one", peer, 34, &xml, "[Voice]", 1_700_000_001, "9001", "v")
        .unwrap();
    let id = crate::message_id(&source).unwrap();
    (temporary, core, upstream, id)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_note_is_downloaded_once_and_its_audio_sent_unchanged() {
    let (_dir, core, upstream, id) = fixture("synthetic@chatroom", false);
    let transcript = core.transcribe_voice("one", &id).await.unwrap();
    assert_eq!(
        transcript,
        MessageTranscript {
            provider: MessageResultProvider::Wechat,
            status: TranscriptStatus::Done,
            text: "hello there".into()
        }
    );
    assert_eq!(*upstream.uploaded.lock().unwrap(), upstream.note);
    let own = core.account_state("one").unwrap().own_username.clone();
    {
        let seen = upstream.seen.lock().unwrap();
        assert_eq!(seen[0].new_msg_id, 9001);
        assert_eq!(seen[0].scene, VoiceTransScene::Group);
        assert_eq!(
            (seen[0].from_user.as_str(), seen[0].to_user.as_str()),
            (own.as_str(), "synthetic@chatroom")
        );
    }
    // It is saved with the message, so the second answer needs no request.
    assert_eq!(
        saved(&core, &id),
        Some(SavedTranscript::Done("hello there".into()))
    );
    assert_eq!(
        core.message("one", &id).unwrap()["transcript"],
        json!({"provider": "wechat", "status": "done", "text": "hello there"})
    );
    core.logout_local("one").unwrap();
    let again = core.transcribe_voice("one", &id).await.unwrap();
    assert_eq!(again, transcript);
    assert_eq!(upstream.downloads.load(Ordering::SeqCst), 1);
    assert_eq!(upstream.seen.lock().unwrap().len(), 1);
}

/// What the message's official row says about a transcript.
fn saved(core: &Core, id: &str) -> Option<SavedTranscript> {
    let own = core.profile_username("one").unwrap().unwrap();
    let message = core.unrecalled_message("one", id, &own).unwrap();
    message.saved_transcript()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_attempt_is_saved_and_can_be_repeated() {
    let (_dir, core, upstream, id) = fixture("peer", false);
    assert_eq!(saved(&core, &id), None);
    upstream.during(|| Err(anyhow::anyhow!("synthetic connection reset")));
    let error = core.transcribe_voice("one", &id).await.unwrap_err();
    assert!(codes::VOICE_TRANSCRIPTION_FAILED.is_in(&error), "{error:#}");
    assert_eq!(saved(&core, &id), Some(SavedTranscript::Failed));
    assert_eq!(
        core.message("one", &id).unwrap()["transcript"],
        json!({"provider": "wechat", "status": "failed", "text": ""})
    );
    let transcript = core.transcribe_voice("one", &id).await.unwrap();
    assert_eq!(transcript.text, "hello there");
    assert_eq!(
        saved(&core, &id),
        Some(SavedTranscript::Done("hello there".into()))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_note_without_speech_is_an_answer() {
    let (_dir, core, upstream, id) = fixture("peer", false);
    *upstream.text.lock().unwrap() = "";
    for _ in 0..2 {
        let transcript = core.transcribe_voice("one", &id).await.unwrap();
        assert_eq!(transcript.status, TranscriptStatus::Failed);
        assert_eq!(transcript.text, "");
        assert_eq!(saved(&core, &id), Some(SavedTranscript::Failed));
        // The second answer is remembered.
        assert_eq!(upstream.seen.lock().unwrap().len(), 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_note_without_speech_is_asked_about_once_per_account() {
    let (_dir, core, upstream, id) = fixture("peer", false);
    *upstream.text.lock().unwrap() = "";
    let (first, second) = tokio::join!(
        core.transcribe_voice("one", &id),
        core.transcribe_voice("one", &id)
    );
    assert_eq!(first.unwrap().status, TranscriptStatus::Failed);
    assert_eq!(second.unwrap().status, TranscriptStatus::Failed);
    assert_eq!(upstream.seen.lock().unwrap().len(), 1);
    // The same ID with its fields in another order.
    let source = crate::source_message_id(&id).unwrap();
    let respelled = json!({"localId": source.local_id, "table": source.table,
        "database": source.database});
    let respelled = format!(
        "msg_{}",
        base64::Engine::encode(
            &base64::engine::general_purpose::URL_SAFE_NO_PAD,
            serde_json::to_vec_pretty(&respelled).unwrap()
        )
    );
    assert_ne!(respelled, id);
    core.transcribe_voice("one", &respelled).await.unwrap();
    assert_eq!(upstream.seen.lock().unwrap().len(), 1);
    core.clear_ephemeral_account_caches("one");
    assert!(core.silent_notes.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_attempt_the_daemon_or_the_session_ended_is_not_saved() {
    type End = fn(&Arc<Core>) -> Result<()>;
    let ends: [End; 3] = [
        |core| core.logout_local("one"),
        |core| core.disconnect("one"),
        |core| {
            core.stopping.store(true, Ordering::Release);
            Ok(())
        },
    ];
    for (index, end) in ends.into_iter().enumerate() {
        for cut_off in [true, false] {
            let (_dir, core, upstream, id) = fixture("peer", false);
            let ending = core.clone();
            upstream.during(move || {
                end(&ending)?;
                if cut_off {
                    bail!("synthetic connection reset");
                }
                Ok(())
            });
            core.transcribe_voice("one", &id).await.unwrap_err();
            assert_eq!(saved(&core, &id), None, "{index} {cut_off}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_requests_for_a_note_ask_wechat_once() {
    let (_dir, core, upstream, id) = fixture("peer", false);
    let (first, second) = tokio::join!(
        core.transcribe_voice("one", &id),
        core.transcribe_voice("one", &id)
    );
    assert_eq!(first.unwrap().text, "hello there");
    assert_eq!(second.unwrap().text, "hello there");
    assert_eq!(upstream.seen.lock().unwrap().len(), 1);
    // The next message drops the gate this one used.
    drop(core.lock_message_result("one", "another").await.unwrap());
    assert_eq!(core.operation_gates.lock().unwrap().len(), 1);
}

/// The recall is known, but the profile doesn't show it yet.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_note_recalled_meanwhile_gets_no_transcript() {
    let (_dir, core, upstream, id) = fixture("peer", false);
    let recalling = core.clone();
    upstream.during(move || {
        let store = &recalling.store;
        store.record_recall("one", "peer", "9001", None, None, None, "live")?;
        Ok(())
    });
    let error = core.transcribe_voice("one", &id).await.unwrap_err();
    assert!(codes::MESSAGE_RECALLED.is_in(&error), "{error:#}");
    let source = crate::source_message_id(&id).unwrap();
    let message = core.profile_reader("one").unwrap().message(&source, None);
    assert_eq!(message.unwrap().saved_transcript(), None);
}

/// The download is queued when the account goes offline, so it never runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_download_that_waits_ends_with_the_connection() {
    type End = fn(&Core) -> Result<()>;
    let ends: [(End, ErrorCode); 2] = [
        (
            |core| core.store.put_runtime("one", "desired", b"disconnected"),
            codes::SESSION_SUPERSEDED,
        ),
        (|core| core.logout_local("one"), codes::AUTH_REQUIRED),
    ];
    for (end, code) in ends {
        let (_dir, core, upstream, id) = fixture("peer", false);
        // Other downloads take every place.
        let mut others = vec![];
        let wait = Duration::from_millis(50);
        while let Ok(place) = tokio::time::timeout(wait, core.download_permit("one")).await {
            others.push(place.unwrap());
        }
        let asking = core.clone();
        let note = id.clone();
        let asked = tokio::spawn(async move { asking.transcribe_voice("one", &note).await });
        while core.store.queued_media_jobs("one").unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        end(&core).unwrap();
        drop(others);
        let error = asked.await.unwrap().unwrap_err();
        assert!(code.is_in(&error), "{error:#}");
        assert_eq!(saved(&core, &id), None);
        assert!(upstream.seen.lock().unwrap().is_empty());
    }
}

#[test]
fn a_failed_download_keeps_a_reason_that_is_not_about_the_audio() {
    for (reason, code) in [
        ("auth_required", codes::AUTH_REQUIRED),
        ("media_authorization_changed", codes::SESSION_SUPERSEDED),
        ("media_queue_full", codes::MEDIA_QUEUE_FULL),
        ("message_recalled", codes::MESSAGE_RECALLED),
    ] {
        let error = not_downloaded(Some(reason));
        assert!(code.is(&error), "{reason}");
        assert!(!attempt_failed(&error), "{reason}");
    }
    for reason in [Some("media_expired"), None] {
        let error = not_downloaded(reason);
        assert!(codes::VOICE_AUDIO_UNAVAILABLE.is(&error));
        assert!(attempt_failed(&error));
    }
}

/// It says nothing about the note, so no failure is saved in the profile.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failure_of_our_own_store_is_not_blamed_on_the_audio() {
    let (dir, core, upstream, id) = fixture("peer", false);
    // Refuse every new download.
    let store = dir.path().join("data/accounts/one/agent/control.sqlite");
    rusqlite::Connection::open(store)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER refuse_job BEFORE INSERT ON media_jobs \
             BEGIN SELECT RAISE(ABORT, 'synthetic store failure'); END;",
        )
        .unwrap();
    let error = core.transcribe_voice("one", &id).await.unwrap_err();
    assert!(format!("{error:#}").contains("synthetic store failure"));
    assert_eq!(ErrorCode::of(&error), None);
    assert!(!attempt_failed(&error));
    assert_eq!(saved(&core, &id), None);
    assert!(upstream.seen.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_and_another_kind_of_message_have_their_own_codes() {
    let (_dir, core, upstream, id) = fixture("peer", true);
    let error = core.transcribe_voice("one", &id).await.unwrap_err();
    assert!(codes::VOICE_TRANSCRIPTION_FAILED.is_in(&error));

    let picture = "<msg><img length='1' aeskey='00' cdnmidimgurl='x'/></msg>";
    let source = core
        .project_accepted_media(
            "one",
            "peer",
            3,
            picture,
            "[Photo]",
            1_700_000_002,
            "9002",
            "p",
        )
        .unwrap();
    let picture = crate::message_id(&source).unwrap();
    let error = core.transcribe_voice("one", &picture).await.unwrap_err();
    assert!(codes::VOICE_MESSAGE_REQUIRED.is(&error));
    assert_eq!(upstream.seen.lock().unwrap().len(), 1);
}

#[test]
fn a_note_wechat_does_not_take_is_converted_to_silk() {
    let tone = vec![1_000i16; 16_000];
    let wav = wechat_protocol::silk::wav(&tone).unwrap();
    let audio = crate::media::voice::transcription_audio(wav, None, || Ok(())).unwrap();
    assert!(wechat_protocol::silk::is_silk(&audio));
    // One second of audio in, one second out.
    assert_eq!(
        wechat_protocol::silk::validate_framing(&audio).unwrap(),
        1_000
    );
    let amr = b"#!AMR\n\x04".to_vec();
    assert_eq!(
        crate::media::voice::transcription_audio(amr.clone(), None, || Ok(())).unwrap(),
        amr
    );
}

/// A note from someone else, which arrives without its audio.
fn receive(core: &Core, chat: &str, sender: Option<&str>, format: u32, length: usize) -> String {
    let xml = format!(
        "<msg><voicemsg voiceformat='{format}' length='{length}' voicelength='500' endflag='1'/></msg>"
    );
    let content = sender.map_or(xml.clone(), |sender| format!("{sender}:\n{xml}"));
    let command = super::super::sync_projection::encrypted_roundtrip::add(
        34,
        chat,
        "synthetic_self",
        content.as_bytes(),
        9101,
        100,
    );
    core.apply_sync_command("one", &command, "batch-voice", "live")
        .unwrap();
    let messages = core.messages("one", chat, Some(50), None).unwrap();
    messages["items"][0]["id"].as_str().unwrap().to_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_received_note_goes_from_the_chat_to_this_account() {
    for (chat, sender, scene) in [
        ("peer", None, VoiceTransScene::Direct),
        (
            "synthetic@chatroom",
            Some("peer_member"),
            VoiceTransScene::Group,
        ),
    ] {
        let (_dir, core, upstream) = account(silk_note(), false);
        let id = receive(&core, chat, sender, 4, upstream.note.len());
        let transcript = core.transcribe_voice("one", &id).await.unwrap();
        assert_eq!(transcript.text, "hello there");
        let seen = upstream.seen.lock().unwrap();
        assert_eq!(
            (seen[0].from_user.as_str(), seen[0].to_user.as_str()),
            (chat, "synthetic_self")
        );
        assert_eq!((seen[0].scene, seen[0].new_msg_id), (scene, 9101));
    }
}

/// The official client keeps AMR frames without the `#!AMR` file header.
#[test]
fn an_amr_note_without_its_header_is_sent_with_it() {
    let mut frame = vec![0x3c];
    frame.extend([0x55; 31]);
    let audio = crate::media::voice::transcription_audio(frame.clone(), Some(0), || Ok(()));
    assert_eq!(audio.unwrap(), [b"#!AMR\n".to_vec(), frame].concat());
}

#[test]
fn audio_that_cannot_be_used_has_its_own_code() {
    for code in [
        codes::UNSUPPORTED_VOICE_CODEC,
        codes::UNSUPPORTED_VOICE_SIZE,
        codes::VOICE_DECODE_FAILED,
        codes::VOICE_DURATION_LIMIT,
    ] {
        assert!(codes::VOICE_AUDIO_UNAVAILABLE.is(&unusable_audio(code.into())));
    }
    for code in [codes::SERVICE_STOPPING, codes::MEDIA_ENCODER_UNAVAILABLE] {
        assert!(code.is(&unusable_audio(code.into())));
        assert!(code.is(&not_converted(code.into())));
    }
    let broken = not_converted(anyhow::anyhow!("Invalid PCM"));
    assert!(codes::VOICE_AUDIO_UNAVAILABLE.is(&broken));
    let cut = std::io::Error::from(std::io::ErrorKind::UnexpectedEof);
    assert!(codes::VOICE_AUDIO_UNAVAILABLE.is(&not_converted(cut.into())));
    // A full disk says nothing about the note, so no failure is saved.
    let full = anyhow::Error::from(std::io::Error::from(std::io::ErrorKind::StorageFull));
    let full = not_converted(full.context("temporary file"));
    assert!(ErrorCode::of(&full).is_none() && !attempt_failed(&full));
    // A reply that can't be read is WeChat's failure, not a bad request.
    let unread = failed(anyhow::anyhow!("Invalid field tag"));
    assert!(codes::VOICE_TRANSCRIPTION_FAILED.is(&unread));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_that_ends_meanwhile_has_its_own_code() {
    let interrupted = || anyhow::Error::new(wechat_protocol::AccountInterrupted::Stopped);
    // WeChat no longer accepts the session: base code -13.
    let (_dir, core, upstream, id) = fixture("peer", false);
    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    upstream.during(|| {
        wechat_protocol::voice_trans::decode_get_voice_trans_res(
            b"\x0a\x0b\x08\xf3\xff\xff\xff\xff\xff\xff\xff\xff\x01",
        )
        .map(drop)
    });
    let error = core.transcribe_voice("one", &id).await.unwrap_err();
    assert!(codes::AUTH_REQUIRED.is_in(&error), "{error:#}");
    assert!(!codes::VOICE_TRANSCRIPTION_FAILED.is_in(&error));

    // The account was signed out: the request was cut off, or WeChat answered.
    for cut_off in [true, false] {
        let (_dir, core, upstream, id) = fixture("peer", false);
        let signed_out = core.clone();
        upstream.during(move || {
            signed_out.logout_local("one")?;
            if cut_off {
                return Err(interrupted());
            }
            Ok(())
        });
        let error = core.transcribe_voice("one", &id).await.unwrap_err();
        assert!(codes::AUTH_REQUIRED.is_in(&error), "{cut_off}: {error:#}");
    }

    // Its connection was replaced, and the account is back in the session.
    let (_dir, core, upstream, id) = fixture("peer", false);
    upstream.during(move || Err(interrupted()));
    let error = core.transcribe_voice("one", &id).await.unwrap_err();
    assert!(codes::SESSION_SUPERSEDED.is_in(&error), "{error:#}");
    assert_eq!(saved(&core, &id), None);

    // The daemon is stopping.
    let (_dir, core, upstream, id) = fixture("peer", false);
    let stopping = core.clone();
    upstream.during(move || {
        stopping.stopping.store(true, Ordering::Release);
        Ok(())
    });
    let error = core.transcribe_voice("one", &id).await.unwrap_err();
    assert!(codes::SERVICE_STOPPING.is_in(&error), "{error:#}");
}
