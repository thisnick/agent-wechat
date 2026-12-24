//! Message translation over a scripted network.
use super::super::sync_projection::encrypted_roundtrip::{add, state};
use super::*;
use std::sync::Mutex;
use wechat_error::ErrorCode;
use wechat_protocol::msg_translate::TranslatedText;

/// Scripted replies: the translation's result, text and source language, and
/// the detected language.
#[derive(Clone, Default)]
struct Script {
    ret: i32,
    text: &'static str,
    source: Option<&'static str>,
    detected: Option<&'static str>,
    /// The code detection fails with instead.
    failed: Option<ErrorCode>,
    /// The language the reply names instead of the wanted one.
    answered: Option<&'static str>,
    detections: usize,
}

impl Translator for Script {
    fn translate(&mut self, input: &TranslateTextInput, target: &str) -> Result<TranslateReply> {
        Ok(TranslateReply {
            items: vec![TranslatedText {
                client_msg_id: input.client_msg_id,
                text: self.text.into(),
                ret: self.ret,
                credit: Some("Translated by Weixin".into()),
                source_lang: self.source.map(Into::into),
            }],
            target_lang: Some(self.answered.unwrap_or(target).into()),
        })
    }
    fn detect(&mut self, _: &str) -> Result<TextLangDetectReply> {
        self.detections += 1;
        if let Some(code) = self.failed {
            bail!(code);
        }
        Ok(TextLangDetectReply {
            detected_lang: Some(self.detected.context("detection failed")?.into()),
        })
    }
}

fn run(script: &mut Script) -> Result<String> {
    let input = TranslateTextInput {
        client_msg_id: 1,
        text: "Hello".into(),
        chat_room_id: None,
    };
    translate(&input, "zh_CN", script)
}

#[test]
fn a_translated_text_needs_no_detection() {
    for source in [Some("en"), None] {
        let mut script = Script {
            text: "你好",
            source,
            ..Default::default()
        };
        assert_eq!(run(&mut script).unwrap(), "你好");
        assert_eq!(script.detections, 0);
    }
}

#[test]
fn a_text_in_the_wanted_language_is_told_from_a_failure() {
    // However WeChat writes the language, and whichever request names it.
    for language in ["zh_CN", "zh-CN", "ZH_cn"] {
        for (source, detected, text) in [
            (Some(language), None, ""),
            (Some(language), None, "Hello"),
            (None, Some(language), ""),
        ] {
            let mut same = Script {
                text,
                source,
                detected,
                ..Default::default()
            };
            let error = run(&mut same).unwrap_err();
            assert!(codes::TRANSLATION_NOT_NEEDED.is(&error), "{error:#}");
        }
    }
    for detected in [Some("en"), None] {
        let mut other = Script {
            ret: -1,
            detected,
            ..Default::default()
        };
        assert!(codes::TRANSLATION_FAILED.is(&run(&mut other).unwrap_err()));
    }
}

#[test]
fn a_language_wechat_does_not_know_is_refused() {
    // Asked for `zh` or `xx`, WeChat named `en` and returned an English text or the original.
    for text in ["Good morning", "Hello"] {
        let mut unknown = Script {
            text,
            source: Some("en"),
            answered: Some("en"),
            ..Default::default()
        };
        let error = run(&mut unknown).unwrap_err();
        assert!(codes::INVALID_TRANSLATION_LANGUAGE.is(&error), "{error:#}");
        assert_eq!(unknown.detections, 0);
    }
    let mut spelled = Script {
        text: "你好",
        source: Some("en"),
        answered: Some("zh-cn"),
        ..Default::default()
    };
    assert_eq!(run(&mut spelled).unwrap(), "你好");
}

#[test]
fn close_variants_of_a_language_are_the_same_answer() {
    for (one, other) in [
        ("zh_TW", "zh_HK"),
        ("zh_Hant", "zh_HK"),
        ("zh_CN", "zh_Hans"),
        ("zh_CN", "zh_SG"),
        ("pt_BR", "pt"),
        ("en", "en"),
    ] {
        assert!(written_alike(one, other) && written_alike(other, one));
    }
    for (one, other) in [
        ("zh_CN", "zh_TW"),
        ("zh_Hans", "zh_TW"),
        ("zh", "zh_TW"),
        ("zh", "zh_CN"),
        ("en", "zh_CN"),
        ("en", "es"),
    ] {
        assert!(!written_alike(one, other), "{one} {other}");
    }
}

#[test]
fn only_the_languages_of_the_official_client_can_be_asked_for() {
    assert_eq!(wanted_language("zh-tw").unwrap(), "zh_TW");
    assert!(LANGUAGES
        .iter()
        .all(|name| wanted_language(name).is_ok_and(|asked| asked == *name)));
    for unknown in ["zh", "zh_Hans", "xx", "en_US", "nl"] {
        let error = wanted_language(unknown).unwrap_err();
        assert!(codes::INVALID_TRANSLATION_LANGUAGE.is(&error), "{unknown}");
    }
}

#[test]
fn a_session_that_ends_during_detection_ends_the_translation() {
    for code in [
        codes::AUTH_REQUIRED,
        codes::SESSION_SUPERSEDED,
        codes::SERVICE_STOPPING,
    ] {
        let mut ended = Script {
            ret: -1,
            failed: Some(code),
            ..Default::default()
        };
        assert!(code.is_in(&run(&mut ended).unwrap_err()), "{code:?}");
    }
}

#[test]
fn languages_are_written_as_wechat_names_them() {
    for (given, sent) in [
        ("en", "en"),
        ("EN", "en"),
        ("zh-cn", "zh_CN"),
        ("zh_TW", "zh_TW"),
        (" ja ", "ja"),
        ("zh-Hans", "zh_Hans"),
        ("ZH_HANT", "zh_Hant"),
    ] {
        assert_eq!(language(given).unwrap(), sent);
    }
    for bad in ["", "e", "english", "zh_CN_x", "zh_", "zh_abc", "日本", "e1"] {
        let error = language(bad).unwrap_err();
        assert!(codes::INVALID_TRANSLATION_LANGUAGE.is(&error), "{bad}");
    }
}

type During = Box<dyn FnOnce() -> Result<()> + Send>;

/// Records what it was asked to translate.
#[derive(Default)]
struct TranslateUpstream {
    refuse: bool,
    /// Runs while a request is out, and may end it with an error.
    during: Mutex<Option<During>>,
    asked: Mutex<Vec<TranslateTextInput>>,
}

impl TranslateUpstream {
    fn during(&self, step: impl FnOnce() -> Result<()> + Send + 'static) {
        *self.during.lock().unwrap() = Some(Box::new(step));
    }
}

impl crate::upstream::Upstream for Arc<TranslateUpstream> {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn translate_texts(
        &self,
        _: &mut AccountState,
        items: &[TranslateTextInput],
        target: &str,
    ) -> Result<TranslateReply> {
        self.asked.lock().unwrap().extend(items.to_vec());
        let step = self.during.lock().unwrap().take();
        step.map_or(Ok(()), |step| step())?;
        if self.refuse {
            // Base response code -2.
            return wechat_protocol::msg_translate::decode_get_trans_text(
                b"\x0a\x0b\x08\xfe\xff\xff\xff\xff\xff\xff\xff\xff\x01",
            );
        }
        let mut script = Script {
            text: "translated",
            source: Some("fr"),
            ..Default::default()
        };
        script.translate(&items[0], target)
    }
}

fn fixture(refuse: bool) -> (tempfile::TempDir, Arc<Core>, Arc<TranslateUpstream>) {
    let upstream = Arc::new(TranslateUpstream {
        refuse,
        ..Default::default()
    });
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::with_upstream(store, None, Arc::new(upstream.clone())).unwrap();
    core.test_managed_profile("one", &state()).unwrap();
    (temporary, core, upstream)
}

fn receive(core: &Core, kind: u32, from: &str, content: &str, server: u64) -> String {
    let command = add(
        kind,
        from,
        "synthetic_self",
        content.as_bytes(),
        server,
        100,
    );
    core.apply_sync_command("one", &command, &format!("batch-{server}"), "live")
        .unwrap();
    core.messages("one", from, Some(50), None).unwrap()["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["serverId"].as_str() == Some(&server.to_string()))
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn to(language: &str) -> MessageTranslationRequest {
    MessageTranslationRequest {
        to: language.into(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_is_sent_for_translation_without_its_group_sender() {
    let (_dir, core, upstream) = fixture(false);
    let id = receive(&core, 1, "room@chatroom", "peer_member:\nHello all", 701);
    let translation = core
        .translate_message("one", &id, &to("zh-cn"))
        .await
        .unwrap();
    assert_eq!(translation.text, "translated");
    assert_eq!(translation.to, "zh_CN");
    let quote = "<msg><appmsg><title>My reply</title><type>57</type><refermsg><type>1</type><svrid>1</svrid><content>Original</content></refermsg></appmsg></msg>";
    let id = receive(&core, 49, "peer", quote, 702);
    core.translate_message("one", &id, &to("en")).await.unwrap();
    let asked = upstream.asked.lock().unwrap();
    assert_eq!(asked[0].text, "Hello all");
    assert_eq!(asked[0].chat_room_id.as_deref(), Some("room@chatroom"));
    assert_eq!(asked[1].text, "My reply");
    assert_eq!(asked[1].chat_room_id, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_cannot_be_translated_has_its_own_code() {
    let (_dir, core, upstream) = fixture(true);
    let refused = receive(&core, 1, "peer", "Hello", 711);
    let long = receive(&core, 1, "peer", &"x".repeat(16 * 1024 + 1), 712);
    let link = "<msg><appmsg><title>A link</title><type>5</type><url>https://example.invalid/</url></appmsg></msg>";
    let link = receive(&core, 49, "peer", link, 713);
    for (id, code) in [
        (&refused, codes::TRANSLATION_FAILED),
        (&long, codes::TRANSLATION_TEXT_TOO_LONG),
        (&link, codes::TRANSLATION_TEXT_REQUIRED),
    ] {
        let error = core.translate_message("one", id, &to("en")).await;
        assert!(code.is_in(&error.unwrap_err()), "{code:?}");
    }
    // Only the first was sent to WeChat, once.
    assert_eq!(upstream.asked.lock().unwrap().len(), 1);
}

/// What the message's official row says about a translation, as (text, language).
fn saved(core: &Core, id: &str) -> Option<(String, String)> {
    let own = core.profile_username("one").unwrap().unwrap();
    let message = core.unrecalled_message("one", id, &own).unwrap();
    let saved = message.saved_translation()?;
    Some((saved.text, saved.language))
}

fn pair(text: &str, language: &str) -> Option<(String, String)> {
    Some((text.into(), language.into()))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_translation_is_saved_once_per_message_and_can_be_cleared() {
    let (_dir, core, upstream) = fixture(false);
    let id = receive(&core, 1, "peer", "Hello", 741);
    let asked = |count| assert_eq!(upstream.asked.lock().unwrap().len(), count);
    let first = core.translate_message("one", &id, &to("zh-cn")).await;
    let first = first.unwrap();
    assert_eq!(saved(&core, &id), pair("translated", "zh_CN"));
    let shown = json!({"provider": "wechat", "text": "translated", "to": "zh_CN"});
    assert_eq!(core.message("one", &id).unwrap()["translation"], shown);
    assert_eq!(serde_json::to_value(&first).unwrap(), shown);
    // The same language again needs no request, another one replaces it.
    let again = core.translate_message("one", &id, &to("zh_CN")).await;
    assert_eq!(again.unwrap(), first);
    asked(1);
    core.translate_message("one", &id, &to("ja")).await.unwrap();
    assert_eq!(saved(&core, &id), pair("translated", "ja"));
    asked(2);
    // A failed attempt keeps the one there is.
    upstream.during(|| Err(anyhow::anyhow!("synthetic connection reset")));
    let failed = core.translate_message("one", &id, &to("en")).await;
    assert!(codes::TRANSLATION_FAILED.is_in(&failed.unwrap_err()));
    assert_eq!(saved(&core, &id), pair("translated", "ja"));
    asked(3);
    // A signed-out account still has what was saved, and its profile isn't changed.
    core.logout_local("one").unwrap();
    let offline = core.translate_message("one", &id, &to("ja")).await;
    assert_eq!(offline.unwrap().to, "ja");
    let error = core.clear_message_translation("one", &id).await;
    assert!(codes::AUTH_REQUIRED.is(&error.unwrap_err()));
    assert_eq!(saved(&core, &id), pair("translated", "ja"));
    // Signed in again, it can be removed.
    core.store.clear_runtime("one", "logged-out").unwrap();
    for _ in 0..2 {
        core.clear_message_translation("one", &id).await.unwrap();
        assert_eq!(saved(&core, &id), None);
        let message = core.message("one", &id).unwrap();
        assert!(message.get("translation").is_none());
    }
    core.logout_local("one").unwrap();
    let error = core.translate_message("one", &id, &to("ja")).await;
    assert!(codes::AUTH_REQUIRED.is_in(&error.unwrap_err()));
    asked(3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_voice_note_is_translated_from_its_saved_transcript() {
    let (_dir, core, upstream) = fixture(false);
    let xml = "<msg><voicemsg voiceformat='4' length='9' voicelength='500' endflag='1'/></msg>";
    let id = receive(&core, 34, "peer", xml, 751);
    for untranscribed in [None, Some(MessageResult::TranscriptFailed)] {
        if let Some(result) = untranscribed {
            assert!(core.save_message_result("one", &id, result).unwrap());
        }
        let error = core.translate_message("one", &id, &to("en")).await;
        let error = error.unwrap_err();
        assert!(codes::VOICE_TRANSCRIPT_REQUIRED.is(&error), "{error:#}");
    }
    let spoken = MessageResult::Transcript("spoken words");
    assert!(core.save_message_result("one", &id, spoken).unwrap());
    core.translate_message("one", &id, &to("en")).await.unwrap();
    assert_eq!(upstream.asked.lock().unwrap()[0].text, "spoken words");
    // Both are on the same row.
    assert_eq!(saved(&core, &id), pair("translated", "en"));
    let message = core.unrecalled_message("one", &id, "synthetic_self");
    assert_eq!(
        message.unwrap().saved_transcript(),
        Some(SavedTranscript::Done("spoken words".into()))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn requests_for_one_message_take_turns() {
    let (_dir, core, upstream) = fixture(false);
    let id = receive(&core, 1, "peer", "Hello", 761);
    let (english, japanese) = (to("en"), to("ja"));
    let (first, second) = tokio::join!(
        core.translate_message("one", &id, &english),
        core.translate_message("one", &id, &english),
    );
    assert_eq!(first.unwrap().to, "en");
    assert_eq!(second.unwrap().to, "en");
    // The second one found what the first one saved.
    assert_eq!(upstream.asked.lock().unwrap().len(), 1);
    // Another language is asked for, and replaces it.
    let other = core.translate_message("one", &id, &japanese).await;
    assert_eq!(other.unwrap().to, "ja");
    assert_eq!(upstream.asked.lock().unwrap().len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_saved_translation_in_the_wanted_language_is_used() {
    let (_dir, core, upstream) = fixture(false);
    let id = receive(&core, 1, "peer", "Hello", 762);
    let mut asked = 0;
    for (language, used) in [("", false), ("zh_TW", false), ("zh-cn", true)] {
        let text = "from the official app";
        let result = MessageResult::Translation { text, language };
        assert!(core.save_message_result("one", &id, result).unwrap());
        let answer = core.translate_message("one", &id, &to("zh_CN")).await;
        assert_eq!(answer.unwrap().text == text, used, "{language}");
        asked += usize::from(!used);
        assert_eq!(upstream.asked.lock().unwrap().len(), asked);
    }
}

fn row(core: &Core, id: &str) -> wechat_profile::RawFields {
    let own = core.profile_username("one").unwrap().unwrap();
    let message = core.unrecalled_message("one", id, &own).unwrap();
    message.raw_fields
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_without_an_outcome_leaves_the_message_as_it_was() {
    let (_dir, core, upstream) = fixture(false);
    let id = receive(&core, 1, "peer", "Bonjour", 763);
    let before = row(&core, &id);
    // The upstream says the text is French.
    let error = core.translate_message("one", &id, &to("fr")).await;
    assert!(codes::TRANSLATION_NOT_NEEDED.is_in(&error.unwrap_err()));
    assert_eq!(row(&core, &id), before);
    // Its connection was replaced.
    upstream.during(|| Err(wechat_protocol::AccountInterrupted::Stopped.into()));
    let error = core.translate_message("one", &id, &to("en")).await;
    assert!(codes::SESSION_SUPERSEDED.is_in(&error.unwrap_err()));
    assert_eq!(row(&core, &id), before);
    // Nothing to clear.
    core.clear_message_translation("one", &id).await.unwrap();
    assert_eq!(row(&core, &id), before);

    // The recall is known, but the profile doesn't show it yet.
    let recalling = core.clone();
    upstream.during(move || {
        let store = &recalling.store;
        store.record_recall("one", "peer", "763", None, None, None, "live")?;
        Ok(())
    });
    let error = core.translate_message("one", &id, &to("en")).await;
    assert!(codes::MESSAGE_RECALLED.is_in(&error.unwrap_err()));
    let source = crate::source_message_id(&id).unwrap();
    let reader = core.profile_reader("one").unwrap();
    assert_eq!(reader.message(&source, None).unwrap().raw_fields, before);

    core.stopping.store(true, Ordering::Release);
    let error = core.clear_message_translation("one", &id).await;
    assert!(codes::SERVICE_STOPPING.is(&error.unwrap_err()));
}

fn recall(core: &Core, server: u64) -> Result<()> {
    let notice = format!(
        "<sysmsg type='revokemsg'><revokemsg><session>peer</session><msgid>1</msgid>\
        <newmsgid>{server}</newmsgid><replacemsg><![CDATA[Recalled]]></replacemsg>\
        <revoketime>0</revoketime></revokemsg></sysmsg>"
    );
    let notice = add(
        10002,
        "peer",
        "synthetic_self",
        notice.as_bytes(),
        server + 1000,
        110,
    );
    core.apply_sync_command("one", &notice, &format!("recall-{server}"), "live")?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_or_recalled_message_is_not_translated() {
    let (_dir, core, upstream) = fixture(false);
    let recalled = receive(&core, 1, "peer", "Taken back", 721);
    let quote = "<msg><appmsg><title>My reply</title><type>57</type><refermsg><type>1</type><svrid>721</svrid><content>Taken back</content></refermsg></appmsg></msg>";
    let quote = receive(&core, 49, "peer", quote, 722);
    recall(&core, 721).unwrap();
    let missing = crate::message_id(&wechat_profile::SourceMessageId {
        local_id: "999".into(),
        ..crate::source_message_id(&quote).unwrap()
    })
    .unwrap();
    for (id, code) in [
        (&recalled, codes::MESSAGE_RECALLED),
        (&missing, codes::MESSAGE_NOT_FOUND),
    ] {
        let error = core.translate_message("one", id, &to("en")).await;
        let error = error.unwrap_err();
        assert!(code.is_in(&error), "{code:?}: {error:#}");
        let error = core.clear_message_translation("one", id).await;
        let error = error.unwrap_err();
        assert!(code.is_in(&error), "clear {code:?}: {error:#}");
    }
    assert!(upstream.asked.lock().unwrap().is_empty());
    // A reply is its own text, whatever happened to what it quotes.
    core.translate_message("one", &quote, &to("en"))
        .await
        .unwrap();

    // Recalled while WeChat translates it.
    let late = receive(&core, 1, "peer", "Taken back later", 723);
    let recalling = core.clone();
    upstream.during(move || recall(&recalling, 723));
    let error = core.translate_message("one", &late, &to("en")).await;
    assert!(codes::MESSAGE_RECALLED.is_in(&error.unwrap_err()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_that_ends_meanwhile_has_its_own_code() {
    let interrupted = || anyhow::Error::new(wechat_protocol::AccountInterrupted::Stopped);
    // WeChat no longer accepts the session: base code -13.
    let (_dir, core, upstream) = fixture(false);
    let id = receive(&core, 1, "peer", "Hello", 731);
    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    upstream.during(|| {
        wechat_protocol::msg_translate::decode_get_trans_text(
            b"\x0a\x0b\x08\xf3\xff\xff\xff\xff\xff\xff\xff\xff\x01",
        )
        .map(drop)
    });
    let error = core.translate_message("one", &id, &to("en")).await;
    let error = error.unwrap_err();
    assert!(codes::AUTH_REQUIRED.is_in(&error), "{error:#}");
    assert!(!codes::TRANSLATION_FAILED.is_in(&error));

    // The account was signed out: the request was cut off, or WeChat answered.
    for cut_off in [true, false] {
        let (_dir, core, upstream) = fixture(false);
        let id = receive(&core, 1, "peer", "Hello", 732);
        let signed_out = core.clone();
        upstream.during(move || {
            signed_out.logout_local("one")?;
            if cut_off {
                return Err(interrupted());
            }
            Ok(())
        });
        let error = core.translate_message("one", &id, &to("en")).await;
        let error = error.unwrap_err();
        assert!(codes::AUTH_REQUIRED.is_in(&error), "{cut_off}: {error:#}");
    }

    // The daemon is stopping.
    let (_dir, core, upstream) = fixture(false);
    let id = receive(&core, 1, "peer", "Hello", 733);
    let stopping = core.clone();
    upstream.during(move || {
        stopping.stopping.store(true, Ordering::Release);
        Ok(())
    });
    let error = core.translate_message("one", &id, &to("en")).await;
    assert!(codes::SERVICE_STOPPING.is_in(&error.unwrap_err()));
}
