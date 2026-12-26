//! Synthetic voice-to-text and message translation replies for the local simulator.
//!
//! No network is touched: the real `wechat-core` persistence, locking, recall checks
//! and HTTP routes run against deterministic synthetic answers.
use anyhow::Result;
use wechat_protocol::{
    msg_translate::{TextLangDetectReply, TranslateReply, TranslateTextInput, TranslatedText},
    voice_trans::{
        CheckVoiceReply, UploadVoiceTransReply, VoiceTransInput, VoiceTransResult, VoiceTransText,
    },
};

/// Synthetic text for a voice note in the simulator.
pub(crate) fn check_voice_trans(input: &VoiceTransInput) -> Result<CheckVoiceReply> {
    let text = if input.from_user == "sim_mei"
        || (input.scene == wechat_protocol::voice_trans::VoiceTransScene::Group
            && input.from_user.ends_with("@chatroom"))
    {
        "明天晚上一起吃饭吧，我已经订好车站旁边的餐厅了。"
    } else if input.from_user == "sim_daniel" {
        "I left a few notes on the launch checklist before tomorrow's meeting."
    } else {
        "Sounds great, I will meet you near the station at six thirty."
    };
    Ok(CheckVoiceReply {
        upload: None,
        result: VoiceTransText {
            text: text.into(),
            finished: true,
        },
        poll_interval_secs: 1,
    })
}

pub(crate) fn upload_voice_for_trans(
    input: &VoiceTransInput,
    start: u32,
    len: u32,
) -> Result<UploadVoiceTransReply> {
    let total = u32::try_from(input.audio.len()).unwrap_or(u32::MAX);
    let sent = start.saturating_add(len).min(total);
    if sent >= total {
        Ok(UploadVoiceTransReply {
            next_start_pos: Some(0),
            next_len: Some(0),
        })
    } else {
        Ok(UploadVoiceTransReply {
            next_start_pos: Some(sent),
            next_len: Some((total - sent).min(16 * 1024)),
        })
    }
}

pub(crate) fn get_voice_trans_result(_voice_id: &str) -> Result<VoiceTransResult> {
    Ok(VoiceTransResult {
        result: VoiceTransText {
            text: "Sounds great, I will meet you near the station at six thirty.".into(),
            finished: true,
        },
        poll_interval_secs: 1,
    })
}

fn detect_script_language(text: &str) -> &'static str {
    let mut has_cjk = false;
    for ch in text.chars() {
        match ch as u32 {
            0x3040..=0x30FF | 0x31F0..=0x31FF => return "ja",
            0xAC00..=0xD7AF | 0x1100..=0x11FF => return "ko",
            0x0600..=0x06FF => return "ar",
            0x0400..=0x04FF => return "ru",
            0x0E00..=0x0E7F => return "th",
            0x4E00..=0x9FFF | 0x3400..=0x4DBF => has_cjk = true,
            _ => {}
        }
    }
    if has_cjk {
        "zh_CN"
    } else {
        "en"
    }
}

fn known_translation(text: &str, target_lang: &str) -> Option<&'static str> {
    match (text.trim(), target_lang) {
        ("明天晚上一起吃饭吧，我已经订好车站旁边的餐厅了。", "en") => {
            Some("Let's have dinner tomorrow night — I already booked the restaurant near the station.")
        }
        ("明天晚上一起吃饭吧，我已经订好车站旁边的餐厅了。", "ja") => {
            Some("明日の夜一緒に食事しましょう。駅の近くのレストランを予約しておきました。")
        }
        ("新版联系人卡片和语音转文字的标注已经更新好了，麻烦大家下午两点前过一遍。", "en") => {
            Some("The updated contact card and voice-to-text notes are ready — please review them before 2 PM.")
        }
        ("新版联系人卡片和语音转文字的标注已经更新好了，麻烦大家下午两点前过一遍。", "zh_TW") => {
            Some("新版聯絡人卡片和語音轉文字的標註已經更新好了，麻煩大家下午兩點前過一遍。")
        }
        ("新版联系人卡片和语音转文字的标注已经更新好了，麻烦大家下午两点前过一遍。", "ja") => {
            Some("新しい連絡先カードと音声文字起こしの仕様を更新しました。14時までに確認をお願いします。")
        }
        ("新版联系人卡片和语音转文字的标注已经更新好了，麻烦大家下午两点前过一遍。", "es") => {
            Some("Las notas de la tarjeta de contacto y voz a texto están listas; revísalas antes de las 2 PM.")
        }
        ("確認しました！ダークモードのコントラストも一緒にチェックします。", "en") => {
            Some("Confirmed! I'll check the dark mode contrast as well.")
        }
        ("顺便说一下，翻译语言可以直接在气泡底部切换，不用打开设置页。", "en") => {
            Some("By the way, you can switch the translation language right at the bottom of the bubble.")
        }
        ("I booked the place near the station", "zh_CN") => Some("我订好了车站旁边那家店"),
        ("I booked the place near the station", "zh_TW") => Some("我訂好了車站旁邊那家店"),
        ("I booked the place near the station", "ja") => Some("駅の近くの店を予約しました"),
        ("I booked the place near the station", "es") => Some("Reservé el lugar cerca de la estación"),
        ("I booked the place near the station", "fr") => Some("J'ai réservé l'endroit près de la gare"),
        _ => None,
    }
}

fn synthetic_translation(text: &str, target_lang: &str) -> String {
    if let Some(known) = known_translation(text, target_lang) {
        return known.to_owned();
    }
    let tag = match target_lang {
        "zh_CN" => "简体中文",
        "zh_TW" => "繁體中文",
        "zh_HK" => "繁體中文（香港）",
        "en" => "English",
        "ja" => "日本語",
        "ko" => "한국어",
        "es" => "Español",
        "fr" => "Français",
        "de" => "Deutsch",
        "pt" => "Português",
        "it" => "Italiano",
        "ru" => "Русский",
        "id" => "Bahasa Indonesia",
        "ms" => "Bahasa Melayu",
        "th" => "ไทย",
        "vi" => "Tiếng Việt",
        "ar" => "العربية",
        "tr" => "Türkçe",
        other => other,
    };
    format!("[{tag}] {}", text.trim())
}

pub(crate) fn translate_texts(
    items: &[TranslateTextInput],
    target_lang: &str,
) -> Result<TranslateReply> {
    let translated = items
        .iter()
        .map(|item| {
            let source = detect_script_language(&item.text);
            if source == target_lang {
                TranslatedText {
                    client_msg_id: item.client_msg_id,
                    text: String::new(),
                    ret: -1,
                    credit: None,
                    source_lang: Some(source.into()),
                }
            } else {
                TranslatedText {
                    client_msg_id: item.client_msg_id,
                    text: synthetic_translation(&item.text, target_lang),
                    ret: 0,
                    credit: Some("Translated by Weixin".into()),
                    source_lang: Some(source.into()),
                }
            }
        })
        .collect();
    Ok(TranslateReply {
        items: translated,
        target_lang: Some(target_lang.into()),
    })
}

pub(crate) fn detect_text_language(text: &str) -> Result<TextLangDetectReply> {
    Ok(TextLangDetectReply {
        detected_lang: Some(detect_script_language(text).into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use wechat_protocol::voice_trans::VoiceTransScene;

    #[test]
    fn voice_fixture_returns_final_transcript() {
        let reply = check_voice_trans(&VoiceTransInput {
            voice_id: "wx_1".into(),
            msg_id: 1,
            new_msg_id: 1,
            from_user: "sim_mei".into(),
            to_user: "sim_alex".into(),
            scene: VoiceTransScene::Direct,
            audio: Arc::from(b"#!SILK_V3".as_slice()),
        })
        .unwrap();
        assert!(reply.upload.is_none());
        assert!(reply.result.finished);
        assert!(!reply.result.text.is_empty());
    }

    #[test]
    fn translate_fixture_handles_same_and_different_languages() {
        let same = translate_texts(
            &[TranslateTextInput {
                client_msg_id: 1,
                text: "Hello world".into(),
                chat_room_id: None,
            }],
            "en",
        )
        .unwrap();
        assert_eq!(same.items[0].ret, -1);
        assert_eq!(same.items[0].source_lang.as_deref(), Some("en"));

        let diff = translate_texts(
            &[TranslateTextInput {
                client_msg_id: 2,
                text: "I booked the place near the station".into(),
                chat_room_id: None,
            }],
            "zh_CN",
        )
        .unwrap();
        assert_eq!(diff.items[0].ret, 0);
        assert_eq!(diff.items[0].text, "我订好了车站旁边那家店");
    }
}
