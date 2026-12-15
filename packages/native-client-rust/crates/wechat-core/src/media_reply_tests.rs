//! Photo, voice, video and sticker replies that carry only `extcommoninfo/refermsg`. The sticker,
//! photo and video envelopes are shaped like replies a WeChat phone client sent to our lab
//! accounts: a group sticker carries a `signature`, the direct-chat sticker, photo and video don't,
//! photo and video start with an XML declaration, and the sticker's attributes have spaces around
//! `=`. The voice envelope follows the same `refermsg` without its optional `createtime`. IDs,
//! times, hashes and CDN fields are synthetic.
use super::{add, fixture};
use crate::downloads::{
    MSG_TYPE_IMAGE, MSG_TYPE_STICKER, MSG_TYPE_TEXT, MSG_TYPE_VIDEO, MSG_TYPE_VOICE,
};
use crate::{CatalogQuery, Core};
use serde_json::{json, Value};

const ROOM: &str = "room@chatroom";
const PEER: &str = "synthetic_peer";
const ME: &str = "synthetic_self";
const TIME: u32 = 1_700_000_000;

fn receive(core: &Core, kind: i64, from: &str, to: &str, body: &str, sid: u64, time: u32) {
    let command = add(
        kind.try_into().unwrap(),
        from,
        to,
        body.as_bytes(),
        sid,
        time,
    );
    core.apply_sync_command("one", &command, &format!("receive-{sid}"), "live")
        .unwrap();
}

fn refer(id: &str, time: u32, signature: bool) -> String {
    let signature = if signature {
        "\t\t<signature>V1_synthetic0|v1_synthetic0</signature>\n"
    } else {
        ""
    };
    format!(
        "<extcommoninfo>\n\t<refermsg>\n\t\t<svrid>{id}</svrid>\n{signature}\
         \t\t<createtime>{time}</createtime>\n\t</refermsg>\n\
         \t<media_expire_at>{}</media_expire_at>\n</extcommoninfo>",
        time + 432_000
    )
}

fn sticker(to: &str, id: &str, time: u32, signature: bool) -> String {
    format!(
        "<msg><emoji fromusername = \"{PEER}\" tousername = \"{to}\" type=\"2\" \
         idbuffer=\"media:0_0\" md5=\"00000000000000000000000000000000\" len = \"4854\" \
         cdnurl = \"https://example.invalid/sticker\" aeskey= \"0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a\" \
         width= \"240\" height= \"240\" ></emoji>  {}\n</msg>",
        refer(id, time, signature)
    )
}

fn photo(id: &str, time: u32) -> String {
    format!(
        "<?xml version=\"1.0\"?>\n<msg>\n\t<img aeskey=\"0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a\" \
         encryver=\"1\" cdnthumblength=\"7027\" cdnmidimgurl=\"mid\" length=\"29482\" \
         md5=\"00000000000000000000000000000000\"></img>\n\t<platform_signature />\n\
         \t<imgdatahash />\n\t{}\n</msg>\n",
        refer(id, time, false)
    )
}

fn voice(id: &str) -> String {
    format!(
        "<msg><voicemsg endflag=\"1\" cancelflag=\"0\" forwardflag=\"0\" voiceformat=\"4\" \
         voicelength=\"2000\" length=\"3000\" bufid=\"0\" fromusername=\"{PEER}\" />\
         <extcommoninfo><refermsg><svrid>{id}</svrid></refermsg></extcommoninfo></msg>"
    )
}

fn video(id: &str, time: u32) -> String {
    format!(
        "<?xml version=\"1.0\"?>\n<msg>\n\t<videomsg aeskey=\"0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a\" \
         cdnvideourl=\"video\" length=\"9399677\" playlength=\"121\" fromusername=\"{PEER}\" \
         md5=\"00000000000000000000000000000000\" isplaceholder=\"0\" />\n{}\n</msg>\n",
        refer(id, time, false)
    )
}

fn latest(core: &Core, chat: &str) -> Value {
    let page = core
        .catalog_page(
            "one",
            "messages",
            Some(chat),
            &CatalogQuery {
                limit: Some(1),
                ..Default::default()
            },
        )
        .unwrap();
    let row = &page["items"][0];
    let detail = core.message("one", row["id"].as_str().unwrap()).unwrap();
    assert_eq!(row.get("quote"), detail.get("quote"));
    detail
}

#[test]
fn group_sticker_resolves_own_original_until_recalled() {
    let (_tmp, core) = fixture();
    receive(
        &core,
        MSG_TYPE_TEXT,
        ME,
        ROOM,
        "private original",
        501,
        TIME,
    );
    // The reference carries the server's time, a second after our own stored send time.
    let reply = format!("member:\n{}", sticker(ROOM, "501", TIME + 1, true));
    receive(&core, MSG_TYPE_STICKER, ROOM, ME, &reply, 502, TIME + 60);
    let row = latest(&core, ROOM);
    assert_eq!(
        row["quote"],
        json!({
            "senderId": ME, "direction": "outgoing", "serverId": "501",
            "type": MSG_TYPE_TEXT, "state": "missing"
        })
    );
    assert!(!row.to_string().contains("private original"));
    core.store
        .record_recall(
            "one",
            ROOM,
            "501",
            None,
            Some(TIME.into()),
            None,
            "profile_import",
        )
        .unwrap();
    assert_eq!(
        latest(&core, ROOM)["quote"],
        json!({"serverId":"501","type":MSG_TYPE_TEXT,"state":"recalled"})
    );
}

#[test]
fn direct_chat_photo_voice_video_and_sticker_resolve_the_incoming_original() {
    let (_tmp, core) = fixture();
    receive(&core, MSG_TYPE_TEXT, PEER, ME, "original", 501, TIME);
    // Like the official client, the reference's time and signature are not compared.
    for (kind, body, sid) in [
        (MSG_TYPE_STICKER, sticker(ME, "501", TIME, false), 502),
        (MSG_TYPE_IMAGE, photo("501", TIME), 503),
        (MSG_TYPE_VIDEO, video("501", TIME - 3_600), 504),
        (MSG_TYPE_VOICE, voice("501"), 505),
    ] {
        receive(&core, kind, PEER, ME, &body, sid, TIME + sid as u32);
        assert_eq!(
            latest(&core, PEER)["quote"],
            json!({
                "senderId": PEER, "direction": "incoming", "serverId": "501",
                "type": MSG_TYPE_TEXT, "state": "missing"
            })
        );
    }
}

#[test]
fn rejects_other_chats_wrong_payloads_and_ambiguous_xml() {
    let (_tmp, core) = fixture();
    receive(
        &core,
        MSG_TYPE_TEXT,
        ME,
        "other@chatroom",
        "original",
        501,
        TIME,
    );
    receive(&core, MSG_TYPE_TEXT, ME, ROOM, "original", 503, TIME);
    let group = |body: String| format!("member:\n{body}");
    receive(
        &core,
        MSG_TYPE_STICKER,
        ROOM,
        ME,
        &group(sticker(ROOM, "503", TIME, true)),
        509,
        TIME + 9,
    );
    assert_eq!(latest(&core, ROOM)["quote"]["serverId"], "503");
    for (i, (kind, xml)) in [
        (MSG_TYPE_STICKER, sticker(ROOM, "501", TIME, true)),
        (
            MSG_TYPE_STICKER,
            sticker(ROOM, "503</svrid><svrid>503", TIME, true),
        ),
        (
            MSG_TYPE_STICKER,
            sticker(ROOM, "503", TIME, true).replace("extcommoninfo", "nested"),
        ),
        (MSG_TYPE_STICKER, photo("503", TIME)),
        (MSG_TYPE_IMAGE, sticker(ROOM, "503", TIME, true)),
        (MSG_TYPE_VOICE, video("503", TIME)),
        (MSG_TYPE_STICKER, sticker(ROOM, "0", TIME, true)),
    ]
    .into_iter()
    .enumerate()
    {
        receive(
            &core,
            kind,
            ROOM,
            ME,
            &group(xml),
            510 + i as u64,
            TIME + 10 + i as u32,
        );
        assert!(latest(&core, ROOM)["quote"].is_null(), "case {i}");
    }
}
