//! Hand-built envelopes based on the field shapes of sticker, photo and video replies.
use super::{add, fixture};
use crate::downloads::{MSG_TYPE_IMAGE, MSG_TYPE_STICKER, MSG_TYPE_TEXT, MSG_TYPE_VIDEO};
use crate::{CatalogQuery, Core};
use serde_json::Value;

const ROOM: &str = "room@chatroom";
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

fn envelope(payload: &str, id: &str) -> String {
    format!(
        "member:\n<msg><{payload}/><extcommoninfo><refermsg><svrid>{id}</svrid>\
        <signature>synthetic</signature><createtime>{TIME}</createtime>\
        </refermsg></extcommoninfo></msg>"
    )
}

fn latest(core: &Core) -> Value {
    let page = core
        .catalog_page(
            "one",
            "messages",
            Some(ROOM),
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
fn sticker_resolves_outgoing_target_outside_page_until_recalled() {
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
    receive(
        &core,
        MSG_TYPE_STICKER,
        ROOM,
        ME,
        &envelope("emoji", "501"),
        502,
        TIME + 1,
    );
    let row = latest(&core);
    assert_eq!(
        row["quote"],
        serde_json::json!({
            "senderId": ME, "direction": "outgoing", "serverId": "501",
            "type": MSG_TYPE_TEXT, "state": "missing"
        })
    );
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
        latest(&core)["quote"],
        serde_json::json!({"serverId":"501","type":MSG_TYPE_TEXT,"state":"recalled"})
    );
}

#[test]
fn photo_and_video_resolve_incoming_author_with_three_seconds_of_skew() {
    let (_tmp, core) = fixture();
    receive(
        &core,
        MSG_TYPE_IMAGE,
        ROOM,
        ME,
        "author:\n<msg><img/></msg>",
        501,
        TIME,
    );
    for (kind, tag, sid) in [
        (MSG_TYPE_IMAGE, "img", 502),
        (MSG_TYPE_VIDEO, "videomsg", 503),
    ] {
        receive(
            &core,
            kind,
            ROOM,
            ME,
            &format!(
                "member:\n<msg><{tag}/><extcommoninfo><refermsg>\
                <createtime>{}</createtime><svrid>501</svrid></refermsg>\
                <media_expire_at>1800000000</media_expire_at></extcommoninfo></msg>",
                TIME + 3
            ),
            sid,
            TIME + sid as u32,
        );
        let row = latest(&core);
        assert_eq!(row["quote"]["type"], MSG_TYPE_IMAGE);
        assert_eq!(row["quote"]["senderId"], "author");
        assert_eq!(row["quote"]["direction"], "incoming");
    }
}

#[test]
fn rejects_other_chats_wrong_times_and_ambiguous_xml() {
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
    receive(&core, MSG_TYPE_TEXT, ME, ROOM, "original", 502, TIME - 4);
    receive(&core, MSG_TYPE_TEXT, ME, ROOM, "original", 503, TIME);
    receive(
        &core,
        MSG_TYPE_STICKER,
        ROOM,
        ME,
        &envelope("emoji", "503"),
        509,
        TIME + 9,
    );
    assert_eq!(latest(&core)["quote"]["serverId"], "503");
    for (i, xml) in [
        envelope("emoji", "501"),
        envelope("emoji", "502"),
        envelope("emoji", "503</svrid><svrid>503"),
        envelope("emoji", "503").replace("extcommoninfo", "nested"),
        envelope("img", "503"),
        envelope("emoji", "0"),
    ]
    .iter()
    .enumerate()
    {
        receive(
            &core,
            MSG_TYPE_STICKER,
            ROOM,
            ME,
            xml,
            510 + i as u64,
            TIME + 10 + i as u32,
        );
        assert!(latest(&core)["quote"].is_null());
    }
}
