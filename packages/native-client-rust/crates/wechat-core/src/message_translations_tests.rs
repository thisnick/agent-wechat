//! Message translation over a scripted network.
use super::super::sync_projection::encrypted_roundtrip::{add, state};
use super::*;
use std::sync::Mutex;
use wechat_protocol::msg_translate::TranslatedText;

/// Scripted replies: the translation's result, text and source language, and
/// the detected language.
#[derive(Clone, Default)]
struct Script {
    ret: i32,
    text: &'static str,
    source: Option<&'static str>,
    detected: Option<&'static str>,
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
            target_lang: Some(target.into()),
        })
    }
    fn detect(&mut self, _: &str) -> Result<TextLangDetectReply> {
        self.detections += 1;
        Ok(TextLangDetectReply {
            detected_lang: Some(self.detected.context("detection failed")?.into()),
        })
    }
}

fn run(script: &mut Script) -> Result<MessageTranslation> {
    let input = TranslateTextInput {
        client_msg_id: 1,
        text: "Hello".into(),
        chat_room_id: None,
    };
    translate("m", &input, "zh_CN", script)
}

#[test]
fn a_translation_names_its_languages_and_its_credit() {
    let mut script = Script {
        text: "你好",
        source: Some("en"),
        ..Default::default()
    };
    let translation = run(&mut script).unwrap();
    assert_eq!(
        translation,
        MessageTranslation {
            message_id: "m".into(),
            text: "你好".into(),
            source_language: Some("en".into()),
            target_language: "zh_CN".into(),
            credit: Some("Translated by Weixin".into()),
        }
    );
    // WeChat named the source language, so detection isn't asked.
    assert_eq!(script.detections, 0);
}

#[test]
fn detection_fills_in_a_missing_source_language() {
    for detected in [Some("fr"), None] {
        let mut script = Script {
            text: "你好",
            detected,
            ..Default::default()
        };
        let translation = run(&mut script).unwrap();
        assert_eq!(translation.source_language.as_deref(), detected);
        assert_eq!(translation.text, "你好");
        assert_eq!(script.detections, 1);
    }
}

#[test]
fn an_untranslated_text_is_returned_only_when_it_is_in_the_wanted_language() {
    let mut same = Script {
        ret: -1,
        detected: Some("zh_CN"),
        ..Default::default()
    };
    let translation = run(&mut same).unwrap();
    assert_eq!(translation.text, "Hello");
    assert_eq!(translation.credit, None);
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
fn languages_are_written_as_wechat_names_them() {
    for (given, sent) in [
        ("en", "en"),
        ("EN", "en"),
        ("zh-cn", "zh_CN"),
        ("zh_TW", "zh_TW"),
        (" ja ", "ja"),
        ("zh-Hans", "zh_Hans"),
    ] {
        assert_eq!(language(given).unwrap(), sent);
    }
    for bad in ["", "e", "english", "zh_CN_x", "zh_", "日本", "e1"] {
        let error = language(bad).unwrap_err();
        assert!(codes::INVALID_TRANSLATION_LANGUAGE.is(&error), "{bad}");
    }
}

/// Records what it was asked to translate.
#[derive(Default)]
struct TranslateUpstream {
    refuse: bool,
    asked: Mutex<Vec<TranslateTextInput>>,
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
        if self.refuse {
            // Base response code -2.
            return wechat_protocol::msg_translate::decode_get_trans_text(
                b"\x0a\x0b\x08\xfe\xff\xff\xff\xff\xff\xff\xff\xff\x01",
            );
        }
        let mut script = Script {
            text: "translated",
            source: Some("en"),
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
    assert_eq!(translation.target_language, "zh_CN");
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
