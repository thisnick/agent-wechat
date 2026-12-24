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

/// Run a transcription over scripted replies; returns it with the pieces sent
/// and the number of pauses.
fn run(total: u32, replies: Vec<Reply>) -> (Result<String>, Vec<(u32, u32)>, usize) {
    let (mut replies, mut pieces, mut pauses) = (replies.into_iter(), vec![], 0);
    let text = transcribe(
        total,
        |call| {
            if let Call::Upload { start, len } = call {
                pieces.push((start, len));
            }
            replies.next().context("unexpected request")
        },
        |_| {
            pauses += 1;
            Ok(())
        },
    );
    (text, pieces, pauses)
}

fn sent(next: u32) -> Reply {
    Reply::Upload(UploadVoiceTransReply {
        next_start_pos: Some(next),
    })
}

#[test]
fn an_upload_ends_when_every_byte_was_sent_not_at_the_returned_position() {
    let (text, pieces, pauses) = run(
        20_000,
        vec![
            Reply::Check(check(Some((0, 16_384)), "", false)),
            sent(16_384),
            // After the last piece WeChat names 0 as the next byte.
            sent(0),
            Reply::Result(result("hel", false)),
            Reply::Result(result("hello", true)),
        ],
    );
    assert_eq!(text.unwrap(), "hello");
    assert_eq!(pieces, [(0, 16_384), (16_384, 3_616)]);
    assert_eq!(pauses, 2);
}

#[test]
fn an_upload_resumes_where_wechat_says_and_never_goes_back() {
    let (text, pieces, _) = run(
        30,
        vec![
            Reply::Check(check(Some((10, 10)), "", false)),
            sent(15),
            sent(25),
            sent(0),
            Reply::Result(result("", true)),
        ],
    );
    assert_eq!(text.unwrap(), "");
    assert_eq!(pieces, [(10, 10), (15, 10), (25, 5)]);

    for bad in [0, 10, 21] {
        let (text, pieces, _) = run(
            30,
            vec![Reply::Check(check(Some((10, 10)), "", false)), sent(bad)],
        );
        assert!(codes::VOICE_TRANSCRIPTION_FAILED.is(&text.unwrap_err()));
        assert_eq!(pieces.len(), 1);
    }
}

#[test]
fn text_wechat_already_has_needs_no_upload() {
    let (text, pieces, pauses) = run(9, vec![Reply::Check(check(None, "known", true))]);
    assert_eq!(text.unwrap(), "known");
    assert!(pieces.is_empty() && pauses == 0);
    // Without a request for the audio, the text is polled for.
    let (text, pieces, pauses) = run(
        9,
        vec![
            Reply::Check(check(None, "", false)),
            Reply::Result(result("later", true)),
        ],
    );
    assert_eq!(text.unwrap(), "later");
    assert!(pieces.is_empty() && pauses == 1);
}

#[test]
fn polling_stops_after_a_minute() {
    let mut replies = vec![Reply::Check(check(None, "", false))];
    replies.extend((0..40).map(|_| Reply::Result(result("part", false))));
    let (text, _, pauses) = run(9, replies);
    assert!(codes::VOICE_TRANSCRIPTION_TIMEOUT.is(&text.unwrap_err()));
    assert_eq!(pauses, 30);
}

/// Serves one voice note over CGI and scripts its transcription.
struct VoiceUpstream {
    note: Vec<u8>,
    refuse: bool,
    seen: Mutex<Vec<VoiceTransInput>>,
    uploaded: Mutex<Vec<u8>>,
    downloads: std::sync::atomic::AtomicUsize,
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
        })
    }
    fn get_voice_trans_result(
        &self,
        _: &mut AccountState,
        voice_id: &str,
    ) -> Result<VoiceTransResult> {
        assert_eq!(voice_id, self.seen.lock().unwrap()[0].voice_id);
        Ok(result("hello there", true))
    }
}

/// An account whose chat with `peer` holds the voice note `VoiceUpstream`
/// serves, not downloaded yet.
fn fixture(peer: &str, refuse: bool) -> (tempfile::TempDir, Arc<Core>, Arc<VoiceUpstream>, String) {
    let tone: Vec<i16> = (0..8_000)
        .map(|i| ((f64::from(i) * 0.17).sin() * 8_000.0) as i16)
        .collect();
    let upstream = Arc::new(VoiceUpstream {
        note: wechat_protocol::silk::encode(&tone).unwrap(),
        refuse,
        seen: Mutex::default(),
        uploaded: Mutex::default(),
        downloads: Default::default(),
    });
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::with_upstream(store, None, Arc::new(upstream.clone())).unwrap();
    let state = super::super::sync_projection::encrypted_roundtrip::state();
    core.test_managed_profile("one", &state).unwrap();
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
        VoiceTranscript {
            message_id: id.clone(),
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
    core.transcribe_voice("one", &id).await.unwrap();
    assert_eq!(upstream.downloads.load(Ordering::SeqCst), 1);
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
    let audio = crate::media::voice::transcription_audio(wav, || Ok(())).unwrap();
    assert!(wechat_protocol::silk::is_silk(&audio));
    // One second of audio in, one second out.
    assert_eq!(
        wechat_protocol::silk::validate_framing(&audio).unwrap(),
        1_000
    );
    let amr = b"#!AMR\n\x04".to_vec();
    assert_eq!(
        crate::media::voice::transcription_audio(amr.clone(), || Ok(())).unwrap(),
        amr
    );
}
