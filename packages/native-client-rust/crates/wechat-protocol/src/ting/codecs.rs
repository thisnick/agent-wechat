//! Request encoders and response decoders for Ting and BizListen CGIs.

use super::{
    boolean, first_non_empty_url, non_empty_http_url, opt_bytes, opt_str, opt_u32, repeated_bytes,
    BizListenArticleReply, TingCommentEntry, TingCommentsReply, TingLyricReply, TingPlayInfo,
    TingSyncItem, TingSyncReply, TingTrackItem, TingUserConfig,
};
use crate::errors::{Service, ServiceRejected};
use crate::protobuf as p;
use crate::wire::base_request;
use crate::{AccountState, MAX_MESSAGE_BYTES};
use anyhow::{ensure, Result};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;

pub(crate) fn check_ting_response(raw: &[u8]) -> Result<Vec<p::Field>> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "ting_response_too_large");
    let fields = p::decode(raw)?;
    ServiceRejected::check(Service::Ting, p::base_code(&fields)?)?;
    Ok(fields)
}

fn with_base(state: &AccountState, body: Vec<Vec<u8>>) -> Result<Vec<u8>> {
    let mut fields = vec![p::bytes(1, &base_request(&state.device, state.uin, 0)?)];
    fields.extend(body);
    p::message(&fields)
}

fn encode_music_base() -> Result<Vec<u8>> {
    p::message(&[p::uint(1, 0), p::uint(2, 1)])
}

/// Encode a `discover` (11780), `listenaudiodiscover` (4369), `listentagdiscover` (10197),
/// or `listenmpdiscover` (4577) request.
pub fn encode_ting_discover_request(
    state: &AccountState,
    is_audio: bool,
    session_buffer: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let mut body = vec![
        p::uint(3, 12),
        p::uint(4, 1),
        p::uint(8, 12),
        p::uint(10, 1),
    ];
    if let Some(sb) = session_buffer.filter(|b| !b.is_empty()) {
        body.push(p::bytes(2, sb));
    }
    if is_audio {
        body.push(p::bytes(24, &p::message(&[p::uint(1, 1)])?));
    } else {
        body.push(p::bytes(23, &encode_music_base()?));
    }
    with_base(state, body)
}

/// Encode a `listenuserpage` (11775) or `listenaudiouserpage` (8166) request.
pub fn encode_ting_user_page_request(state: &AccountState) -> Result<Vec<u8>> {
    with_base(
        state,
        vec![p::uint(2, 1), p::bytes(3, &encode_music_base()?)],
    )
}

/// Encode a `listencategories` (6264) request.
pub fn encode_ting_categories_request(
    state: &AccountState,
    category_id: &str,
    session_buffer: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let mut body = vec![
        p::uint(3, 0),
        p::bytes(4, category_id.as_bytes()),
        p::uint(5, 0),
        p::uint(6, 30),
    ];
    if let Some(sb) = session_buffer.filter(|b| !b.is_empty()) {
        body.push(p::bytes(7, sb));
    }
    with_base(state, body)
}

/// Encode a `listencategorylist` (22787) request.
pub fn encode_ting_category_list_request(
    state: &AccountState,
    category_id: &str,
    list_type: u32,
) -> Result<Vec<u8>> {
    with_base(
        state,
        vec![
            p::uint(5, u64::from(list_type)),
            p::bytes(6, category_id.as_bytes()),
            p::bytes(7, &encode_music_base()?),
        ],
    )
}

/// Encode a `listencategoryfeed` (10345) request.
pub fn encode_ting_category_feed_request(
    state: &AccountState,
    category_id: &str,
    count: u32,
    session_buffer: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let mut body = vec![
        p::bytes(2, category_id.as_bytes()),
        p::uint(4, u64::from(count.clamp(1, 50))),
        p::uint(5, 1),
    ];
    if let Some(sb) = session_buffer.filter(|b| !b.is_empty()) {
        body.push(p::bytes(3, sb));
    }
    with_base(state, body)
}

/// Encode a `listenfeed` (6493) request.
pub fn encode_ting_feed_request(
    state: &AccountState,
    category_id: &str,
    count: u32,
    scene: u32,
    session_buffer: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let mut body = vec![
        boolean(5, true),
        p::uint(6, u64::from(count.clamp(1, 50))),
        p::uint(8, 10),
        p::uint(18, u64::from(scene)),
    ];
    if let Some(sb) = session_buffer.filter(|b| !b.is_empty()) {
        body.push(p::bytes(3, sb));
    }
    if !category_id.is_empty() {
        body.push(p::bytes(4, category_id.as_bytes()));
    }
    with_base(state, body)
}

/// Encode a `listenfeedidlist` (8657) request.
pub fn encode_ting_feed_id_list_request(
    state: &AccountState,
    category_id: &str,
    count: u32,
    session_buffer: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let mut body = vec![
        p::bytes(2, category_id.as_bytes()),
        p::uint(4, u64::from(count.clamp(1, 50))),
        boolean(7, true),
        boolean(10, true),
        p::bytes(18, &encode_music_base()?),
    ];
    if let Some(sb) = session_buffer.filter(|b| !b.is_empty()) {
        body.push(p::bytes(3, sb));
    }
    with_base(state, body)
}

/// Encode a `listenfeedmixedlist` (10812) request.
pub fn encode_ting_feed_mixed_list_request(
    state: &AccountState,
    category_id: &str,
    count: u32,
    session_buffer: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let audio_base = p::message(&[p::uint(1, 1)])?;
    let mut body = vec![
        p::bytes(2, category_id.as_bytes()),
        p::bytes(9, &audio_base),
        p::uint(10, u64::from(count.clamp(1, 50))),
    ];
    if let Some(sb) = session_buffer.filter(|b| !b.is_empty()) {
        body.push(p::bytes(3, sb));
    }
    with_base(state, body)
}

/// Encode a `listendiscoveritem` (8541) request.
pub fn encode_ting_discover_item_request(
    state: &AccountState,
    discover_line_id: &str,
    discover_id: &str,
    recommend_info: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let mut ctx_fields = vec![
        p::bytes(1, discover_line_id.as_bytes()),
        p::bytes(2, discover_id.as_bytes()),
    ];
    if let Some(rec) = recommend_info.filter(|b| !b.is_empty()) {
        ctx_fields.push(p::bytes(3, rec));
    }
    let ctx = p::message(&ctx_fields)?;
    with_base(
        state,
        vec![p::bytes(2, &ctx), p::bytes(5, &encode_music_base()?)],
    )
}

/// Encode a `listenitem` (8167) fetch request for a single `listenId`.
pub fn encode_ting_listen_item_request(state: &AccountState, listen_id: &str) -> Result<Vec<u8>> {
    with_base(
        state,
        vec![
            p::bytes(2, listen_id.as_bytes()),
            p::uint(3, 0),
            p::uint(5, 1),
        ],
    )
}

/// Encode a `listenplay` (9409) playback URL resolution request.
pub fn encode_ting_play_request(state: &AccountState, listen_id: &str) -> Result<Vec<u8>> {
    with_base(
        state,
        vec![
            p::bytes(2, listen_id.as_bytes()),
            boolean(4, false),
            p::uint(5, 1),
            boolean(7, false),
            boolean(8, false),
        ],
    )
}

fn encode_listen_ctx(
    listen_id: &str,
    item_type: u32,
    title: Option<&str>,
    author: Option<&str>,
    web_url: Option<&str>,
) -> Result<Vec<u8>> {
    let mut f = vec![
        p::bytes(1, listen_id.as_bytes()),
        p::uint(2, u64::from(item_type)),
    ];
    if let Some(t) = title.filter(|s| !s.is_empty()) {
        f.push(p::bytes(13, t.as_bytes()));
    }
    if let Some(a) = author.filter(|s| !s.is_empty()) {
        f.push(p::bytes(14, a.as_bytes()));
    }
    if let Some(u) = web_url.filter(|s| s.starts_with("http")) {
        f.push(p::bytes(24, u.as_bytes()));
    }
    p::message(&f)
}

/// Encode a `listenaudiogetttsinfo` (20406) request.
pub fn encode_ting_tts_info_request(state: &AccountState, listen_id: &str) -> Result<Vec<u8>> {
    with_base(
        state,
        vec![p::bytes(2, listen_id.as_bytes()), p::uint(9, 1)],
    )
}

/// Encode a `listenaudiottsplay` (10120) request with item context.
pub fn encode_ting_tts_play_request(
    state: &AccountState,
    listen_id: &str,
    item_type: u32,
    title: Option<&str>,
    author: Option<&str>,
    web_url: Option<&str>,
) -> Result<Vec<u8>> {
    let ctx = encode_listen_ctx(listen_id, item_type, title, author, web_url)?;
    with_base(
        state,
        vec![
            p::bytes(2, listen_id.as_bytes()),
            p::uint(3, 0),
            p::bytes(5, &ctx),
            boolean(6, false),
            p::uint(12, 10),
        ],
    )
}

/// Decode a `listenaudiogetttsinfo` (20406) response payload.
pub fn decode_ting_tts_info_response(raw: &[u8], listen_id: &str) -> Result<TingPlayInfo> {
    let f = check_ting_response(raw)?;
    let mut play_url = non_empty_http_url(opt_str(&f, 6)?);
    let mut duration_ms = 0u32;
    let mut texts = Vec::new();
    for sb in repeated_bytes(&f, 3) {
        if let Ok(sf) = p::decode(sb) {
            if play_url.is_none() {
                if let Some(u) = non_empty_http_url(opt_str(&sf, 3).ok().flatten()) {
                    play_url = Some(u);
                    duration_ms = opt_u32(&sf, 2).ok().flatten().unwrap_or(0);
                }
            }
            if let Some(t) = opt_str(&sf, 4)
                .ok()
                .flatten()
                .filter(|s| !s.trim().is_empty())
            {
                texts.push(t);
            }
        }
    }
    Ok(TingPlayInfo {
        listen_id: listen_id.to_owned(),
        play_url,
        duration_ms,
        tts_text: (!texts.is_empty()).then(|| texts.join("\n")),
        ..Default::default()
    })
}

/// Decode a `listenaudiottsplay` (10120) response payload.
pub fn decode_ting_tts_play_response(raw: &[u8], listen_id: &str) -> Result<TingPlayInfo> {
    let f = check_ting_response(raw)?;
    let mut play_url = None;
    let mut duration_ms = 0u32;
    let mut texts = Vec::new();
    for sb in repeated_bytes(&f, 2) {
        if let Ok(sf) = p::decode(sb) {
            if play_url.is_none() {
                if let Some(u) = non_empty_http_url(opt_str(&sf, 3).ok().flatten()) {
                    play_url = Some(u);
                    duration_ms = opt_u32(&sf, 2).ok().flatten().unwrap_or(0);
                }
            }
            if let Some(t) = opt_str(&sf, 4)
                .ok()
                .flatten()
                .filter(|s| !s.trim().is_empty())
            {
                texts.push(t);
            }
        }
    }
    Ok(TingPlayInfo {
        listen_id: listen_id.to_owned(),
        play_url,
        duration_ms,
        tts_text: (!texts.is_empty()).then(|| texts.join("\n")),
        ..Default::default()
    })
}

/// Encode a `listengetlyric` (5950) request.
pub fn encode_ting_lyric_request(state: &AccountState, listen_id: &str) -> Result<Vec<u8>> {
    let item = p::message(&[
        p::bytes(1, listen_id.as_bytes()),
        boolean(11, true),
        boolean(12, true),
    ])?;
    with_base(state, vec![p::bytes(3, &item), p::uint(4, 1)])
}

/// Encode a `listensearch` (7253) request.
pub fn encode_ting_search_request(
    state: &AccountState,
    query: &str,
    search_type: u32,
    session_buffer: Option<&[u8]>,
    request_id: &str,
) -> Result<Vec<u8>> {
    let valid_type = if (1..=13).contains(&search_type) {
        search_type
    } else {
        1
    };
    let music_base = p::message(&[p::bytes(3, &p::message(&[boolean(14, true)])?)])?;
    let mut body = vec![
        p::uint(2, u64::from(valid_type)),
        p::bytes(3, query.as_bytes()),
        p::uint(4, 0),
        p::uint(5, 15),
        p::uint(6, 1),
        boolean(7, false),
        p::bytes(9, request_id.as_bytes()),
        p::bytes(100, request_id.as_bytes()),
        p::bytes(1001, &music_base),
    ];
    if let Some(sb) = session_buffer.filter(|b| !b.is_empty()) {
        body.push(p::bytes(8, sb));
    }
    with_base(state, body)
}

/// Encode a `listensearchsug` (8355) request.
pub fn encode_ting_search_sug_request(
    state: &AccountState,
    query: &str,
    search_type: u32,
    request_id: &str,
) -> Result<Vec<u8>> {
    with_base(
        state,
        vec![
            p::uint(2, u64::from(search_type.max(1))),
            p::bytes(3, query.as_bytes()),
            p::uint(4, 1),
            p::bytes(6, request_id.as_bytes()),
            p::bytes(100, request_id.as_bytes()),
        ],
    )
}

/// Encode a `like` (7310) request.
pub fn encode_ting_like_request(
    state: &AccountState,
    listen_id: Option<&str>,
    category_id: Option<&str>,
    cancel: bool,
) -> Result<Vec<u8>> {
    let lid = listen_id.unwrap_or("").trim();
    let cid = category_id.unwrap_or("").trim();
    let mut body = vec![
        boolean(3, cancel),
        p::uint(6, if lid.is_empty() { 2 } else { 1 }),
        p::uint(11, 1),
        p::uint(12, 1),
    ];
    if !lid.is_empty() {
        body.push(p::bytes(2, lid.as_bytes()));
    }
    if !cid.is_empty() {
        body.push(p::bytes(4, cid.as_bytes()));
    }
    with_base(state, body)
}

/// Encode a `listenstar` (11910) request.
pub fn encode_ting_star_request(
    state: &AccountState,
    listen_id: Option<&str>,
    category_id: Option<&str>,
    cancel: bool,
) -> Result<Vec<u8>> {
    let mut body = vec![boolean(3, cancel)];
    if let Some(lid) = listen_id.map(str::trim).filter(|s| !s.is_empty()) {
        body.push(p::bytes(2, lid.as_bytes()));
    }
    if let Some(cid) = category_id.map(str::trim).filter(|s| !s.is_empty()) {
        body.push(p::bytes(4, cid.as_bytes()));
    }
    with_base(state, body)
}

/// Encode a `listensubscribe` (9876) request.
pub fn encode_ting_subscribe_request(
    state: &AccountState,
    category_id: &str,
    cancel: bool,
) -> Result<Vec<u8>> {
    with_base(
        state,
        vec![p::bytes(2, category_id.as_bytes()), boolean(3, cancel)],
    )
}

/// Encode a `listenaddtoplaylist` (10585) request.
pub fn encode_ting_add_to_playlist_request(
    state: &AccountState,
    listen_id: &str,
    category_id: Option<&str>,
    cancel: bool,
) -> Result<Vec<u8>> {
    let mut body = vec![
        p::bytes(3, listen_id.as_bytes()),
        boolean(4, cancel),
        p::uint(7, 1),
        p::uint(8, 1),
    ];
    if let Some(cid) = category_id.map(str::trim).filter(|s| !s.is_empty()) {
        body.push(p::bytes(6, cid.as_bytes()));
    }
    with_base(state, body)
}

/// Encode a `listenaudiomodifyfeedlist` (26473) request.
pub fn encode_ting_modify_feed_list_request(
    state: &AccountState,
    category_id: &str,
    listen_id: &str,
    cancel: bool,
) -> Result<Vec<u8>> {
    with_base(
        state,
        vec![
            p::uint(3, if cancel { 2 } else { 1 }),
            p::bytes(4, category_id.as_bytes()),
            p::bytes(5, listen_id.as_bytes()),
            p::uint(7, 1),
        ],
    )
}

/// Encode a `createalbum` (10670) request.
pub fn encode_ting_create_album_request(state: &AccountState, name: &str) -> Result<Vec<u8>> {
    with_base(
        state,
        vec![
            p::bytes(2, name.as_bytes()),
            p::uint(3, 1),
            boolean(7, true),
        ],
    )
}

/// Encode an `updatealbum` (11035) request.
pub fn encode_ting_update_album_request(
    state: &AccountState,
    category_id: &str,
    listen_id: &str,
    remove: bool,
) -> Result<Vec<u8>> {
    let task = p::message(&[
        p::bytes(1, category_id.as_bytes()),
        p::bytes(2, listen_id.as_bytes()),
        p::uint(3, if remove { 2 } else { 1 }),
    ])?;
    with_base(state, vec![p::bytes(2, &task)])
}

/// Encode a `listencomment` (11268) post/delete request.
pub fn encode_ting_comment_request(
    state: &AccountState,
    listen_id: &str,
    op_type: u32,
    content: Option<&str>,
    comment_id: Option<&str>,
) -> Result<Vec<u8>> {
    let mut body = vec![
        p::bytes(2, listen_id.as_bytes()),
        p::uint(3, u64::from(op_type)),
    ];
    if let Some(text) = content.filter(|s| !s.is_empty()) {
        body.push(p::bytes(4, text.as_bytes()));
    }
    if let Some(cid) = comment_id.filter(|s| !s.is_empty()) {
        body.push(p::bytes(6, cid.as_bytes()));
    }
    with_base(state, body)
}

/// Encode a `listencommentinfo` (8141) request.
pub fn encode_ting_comment_info_request(state: &AccountState, listen_id: &str) -> Result<Vec<u8>> {
    with_base(
        state,
        vec![p::bytes(2, listen_id.as_bytes()), p::uint(4, 1)],
    )
}

/// Encode a `listensync` (10541) or `listennewsync` (23111) request.
pub fn encode_ting_sync_request(
    state: &AccountState,
    sync_buffer: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let mut body = vec![p::uint(4, 1)];
    if let Some(sb) = sync_buffer.filter(|b| !b.is_empty()) {
        body.push(p::bytes(3, sb));
    }
    with_base(state, body)
}

/// Encode a `listengetuserconfig` (7324) request.
pub fn encode_ting_get_user_config_request(state: &AccountState) -> Result<Vec<u8>> {
    with_base(state, Vec::new())
}

/// Encode a `listenreplaceuserconfig` (7183) request.
pub fn encode_ting_replace_user_config_request(
    state: &AccountState,
    cfg: &TingUserConfig,
) -> Result<Vec<u8>> {
    let msg = p::message(&[
        boolean(1, cfg.is_personalized_recommend),
        boolean(2, cfg.is_auto_play_relate_video),
        boolean(3, cfg.is_show_in_dropdown),
        boolean(4, cfg.use_sq_url_in_mobile_network),
        boolean(13, cfg.is_shared_listen_radio_visible_to_friend),
    ])?;
    with_base(state, vec![p::bytes(2, &msg)])
}

/// Encode a `bizlistenaudioinit` (23050) request for an article URL.
pub fn encode_biz_listen_audio_init_request(state: &AccountState, url: &str) -> Result<Vec<u8>> {
    with_base(state, vec![p::bytes(2, url.as_bytes())])
}

/// Encode a `bizlistengetasrparagraph` (27343) request for a `listenId`.
pub fn encode_biz_listen_asr_request(state: &AccountState, listen_id: &str) -> Result<Vec<u8>> {
    with_base(state, vec![p::bytes(2, listen_id.as_bytes())])
}

/// Decode one nested `MMListenItem` message.
pub fn decode_ting_track_item(raw: &[u8]) -> Option<TingTrackItem> {
    let it = p::decode(raw).ok()?;
    let listen_id = opt_str(&it, 1).ok().flatten().unwrap_or_default();
    let music = opt_bytes(&it, 106)
        .ok()
        .flatten()
        .and_then(|b| p::decode(b).ok());
    let article = opt_bytes(&it, 102)
        .ok()
        .flatten()
        .and_then(|b| p::decode(b).ok());
    let title = opt_str(&it, 13)
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| music.as_ref().and_then(|f| opt_str(f, 1).ok().flatten()))
        .or_else(|| article.as_ref().and_then(|f| opt_str(f, 3).ok().flatten()))
        .unwrap_or_default();
    if listen_id.is_empty() && title.is_empty() {
        return None;
    }
    let author = opt_str(&it, 14)
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| music.as_ref().and_then(|f| opt_str(f, 2).ok().flatten()))
        .or_else(|| article.as_ref().and_then(|f| opt_str(f, 4).ok().flatten()))
        .unwrap_or_default();
    let cover_url = first_non_empty_url([
        opt_str(&it, 15).ok().flatten(),
        music.as_ref().and_then(|f| opt_str(f, 9).ok().flatten()),
        article.as_ref().and_then(|f| opt_str(f, 5).ok().flatten()),
    ]);
    let audio_url = first_non_empty_url([
        music.as_ref().and_then(|f| opt_str(f, 3).ok().flatten()),
        article.as_ref().and_then(|f| opt_str(f, 2).ok().flatten()),
    ]);
    let web_url = first_non_empty_url([
        music.as_ref().and_then(|f| opt_str(f, 5).ok().flatten()),
        article.as_ref().and_then(|f| opt_str(f, 1).ok().flatten()),
        opt_str(&it, 24).ok().flatten(),
    ]);
    Some(TingTrackItem {
        listen_id,
        title,
        author,
        cover_url,
        audio_url,
        web_url,
        duration_ms: opt_u32(&it, 16)
            .ok()
            .flatten()
            .or_else(|| music.as_ref().and_then(|f| opt_u32(f, 15).ok().flatten()))
            .unwrap_or(0),
        category_id: opt_str(&it, 7).ok().flatten().filter(|s| !s.is_empty()),
        item_type: opt_u32(&it, 2).ok().flatten().unwrap_or(0),
        is_liked: opt_u32(&it, 10).ok().flatten().unwrap_or(0) != 0,
        is_playable: opt_u32(&it, 12).ok().flatten() != Some(0),
        source_desc: None,
    })
}

/// Decode a `listenplay` (9409) response payload.
pub fn decode_ting_play_response(raw: &[u8], listen_id: &str) -> Result<TingPlayInfo> {
    let f = check_ting_response(raw)?;
    let direct_url = non_empty_http_url(opt_str(&f, 2)?);
    let mut list_url = None;
    for pb in repeated_bytes(&f, 6) {
        if let Ok(pf) = p::decode(pb) {
            if opt_str(&pf, 3)
                .ok()
                .flatten()
                .unwrap_or_default()
                .is_empty()
            {
                if let Some(u) = non_empty_http_url(opt_str(&pf, 1).ok().flatten()) {
                    list_url = Some(u);
                    break;
                }
            }
        }
    }
    let mut tts_url = None;
    let mut tts_dur = 0;
    for tb in repeated_bytes(&f, 12) {
        if let Ok(tf) = p::decode(tb) {
            if let Some(u) = non_empty_http_url(opt_str(&tf, 1).ok().flatten()) {
                tts_url = Some(u);
                tts_dur = opt_u32(&tf, 3).ok().flatten().unwrap_or(0);
                break;
            }
        }
    }
    Ok(TingPlayInfo {
        listen_id: listen_id.to_owned(),
        play_url: direct_url.or(list_url).or(tts_url),
        expire_time: opt_u32(&f, 3)?.unwrap_or(0),
        is_try: opt_u32(&f, 4)?.unwrap_or(0) != 0,
        is_limit_free: opt_u32(&f, 9)?.unwrap_or(0) != 0,
        is_no_copyright: opt_u32(&f, 17)?.unwrap_or(0) != 0,
        unplayable_msg: opt_str(&f, 11)?.filter(|s| !s.trim().is_empty()),
        try_wording: opt_str(&f, 13)?.filter(|s| !s.trim().is_empty()),
        duration_ms: tts_dur,
        tts_text: None,
    })
}

/// Decode a `listengetlyric` (5950) response payload.
pub fn decode_ting_lyric_response(raw: &[u8]) -> Result<TingLyricReply> {
    let f = check_ting_response(raw)?;
    let mut lyric = None;
    let mut translate_lyric = None;
    for ib in repeated_bytes(&f, 2) {
        if let Ok(lf) = p::decode(ib) {
            let orig = opt_str(&lf, 3)?.filter(|s| !s.trim().is_empty());
            let trans = opt_str(&lf, 5)?.filter(|s| !s.trim().is_empty());
            if lyric.is_none() {
                lyric = orig.or_else(|| trans.clone());
            }
            if translate_lyric.is_none() {
                translate_lyric = trans;
            }
        }
    }
    Ok(TingLyricReply {
        lyric,
        translate_lyric,
    })
}

/// Decode a `listencommentinfo` (8141) response payload.
pub fn decode_ting_comment_info_response(raw: &[u8]) -> Result<TingCommentsReply> {
    let f = check_ting_response(raw)?;
    let mut comments = Vec::new();
    let mut comment_num = 0;
    for rb in repeated_bytes(&f, 2) {
        if let Ok(rf) = p::decode(rb) {
            comment_num = opt_u32(&rf, 7)?.unwrap_or(comment_num);
            for cb in repeated_bytes(&rf, 11) {
                if let Ok(cf) = p::decode(cb) {
                    let (nick, head) = opt_bytes(&cf, 2)?
                        .and_then(|ub| p::decode(ub).ok())
                        .map(|uf| {
                            (
                                opt_str(&uf, 3).ok().flatten().unwrap_or_default(),
                                non_empty_http_url(opt_str(&uf, 4).ok().flatten()),
                            )
                        })
                        .unwrap_or_default();
                    let content = opt_str(&cf, 7)?.unwrap_or_default();
                    comments.push(TingCommentEntry {
                        comment_id: opt_str(&cf, 1)?.unwrap_or_default(),
                        nickname: if nick.is_empty() {
                            "听友".into()
                        } else {
                            nick
                        },
                        head_img: head,
                        content,
                        like_num: opt_u32(&cf, 5)?.unwrap_or(0),
                        create_time: opt_u32(&cf, 10)?.unwrap_or(0),
                        is_liked: opt_u32(&cf, 3)?.unwrap_or(0) != 0,
                        reply_to: None,
                    });
                }
            }
        }
    }
    Ok(TingCommentsReply {
        comments,
        comment_num,
    })
}

/// Decode a `listengetuserconfig` (7324) response payload.
pub fn decode_ting_user_config_response(raw: &[u8]) -> Result<TingUserConfig> {
    let f = check_ting_response(raw)?;
    let Some(bytes) = opt_bytes(&f, 2)? else {
        return Ok(TingUserConfig::default());
    };
    let cf = p::decode(bytes)?;
    Ok(TingUserConfig {
        is_personalized_recommend: opt_u32(&cf, 1)?.unwrap_or(0) != 0,
        is_auto_play_relate_video: opt_u32(&cf, 2)?.unwrap_or(0) != 0,
        is_show_in_dropdown: opt_u32(&cf, 3)?.unwrap_or(0) != 0,
        use_sq_url_in_mobile_network: opt_u32(&cf, 4)?.unwrap_or(0) != 0,
        is_shared_listen_radio_visible_to_friend: opt_u32(&cf, 13)?.unwrap_or(0) != 0,
    })
}

/// Decode a `listensync` (10541) or `listennewsync` (23111) response payload.
pub fn decode_ting_sync_response(raw: &[u8]) -> Result<TingSyncReply> {
    let f = check_ting_response(raw)?;
    let mut items = Vec::new();
    for tag in [2u32, 5, 6, 9, 10] {
        if let Ok(Some(ib)) = opt_bytes(&f, tag) {
            if let Ok(df) = p::decode(ib) {
                let item = TingSyncItem {
                    sync_id: opt_str(&df, 1).ok().flatten().unwrap_or_default(),
                    item_type: opt_u32(&df, 2).ok().flatten().unwrap_or(0),
                    title: opt_str(&df, 3).ok().flatten().unwrap_or_default(),
                    desc: opt_str(&df, 4).ok().flatten().unwrap_or_default(),
                    sub_title: opt_str(&df, 7).ok().flatten().unwrap_or_default(),
                    listen_id: None,
                    category_id: None,
                };
                if !item.title.is_empty() || !item.desc.is_empty() {
                    items.push(item);
                }
            }
        }
    }
    let sync_buffer_base64 = opt_bytes(&f, 4)?
        .filter(|b| !b.is_empty())
        .or_else(|| opt_bytes(&f, 7).ok().flatten().filter(|b| !b.is_empty()))
        .map(|b| STANDARD.encode(b));
    Ok(TingSyncReply {
        items,
        sync_buffer_base64,
    })
}

/// Decode a `listensearchsug` (8355) response payload.
pub fn decode_ting_search_sug_response(raw: &[u8]) -> Result<Vec<String>> {
    let f = check_ting_response(raw)?;
    let mut out = Vec::new();
    for wb in repeated_bytes(&f, 2) {
        if let Ok(s) = std::str::from_utf8(wb) {
            let t = s.trim();
            if !t.is_empty() && !out.iter().any(|x| x == t) {
                out.push(t.to_owned());
            }
        }
    }
    Ok(out)
}

/// Decode a `createalbum` (10670) response payload, returning the new `categoryId`.
pub fn decode_ting_create_album_response(raw: &[u8]) -> Result<Option<String>> {
    let f = check_ting_response(raw)?;
    Ok(opt_str(&f, 2)?.filter(|s| !s.is_empty()))
}

/// Validate `BaseResponse` for simple Ting mutation RPCs.
pub fn decode_ting_ok_response(raw: &[u8]) -> Result<()> {
    let _ = check_ting_response(raw)?;
    Ok(())
}

fn find_first_audio_or_listen_id(
    fields: &[p::Field],
    skip_base_response: bool,
) -> (Option<String>, Option<String>) {
    let mut audio_url = None;
    let mut listen_id = None;
    for f in fields {
        if skip_base_response && f.number == 1 {
            continue;
        }
        if let p::Value::Bytes(b) = &f.value {
            if let Ok(s) = std::str::from_utf8(b) {
                let t = s.trim();
                if audio_url.is_none()
                    && (t.starts_with("http://") || t.starts_with("https://"))
                    && !t.contains("mp.weixin.qq.com/s")
                {
                    audio_url = Some(t.to_owned());
                } else if listen_id.is_none()
                    && (f.number == 1 || f.number == 2)
                    && !t.is_empty()
                    && t.len() <= 128
                    && t.bytes().all(|byte| byte.is_ascii_graphic())
                {
                    listen_id = Some(t.to_owned());
                }
            }
            if audio_url.is_none() || listen_id.is_none() {
                if let Ok(sub) = p::decode(b) {
                    let (a, l) = find_first_audio_or_listen_id(&sub, false);
                    if audio_url.is_none() {
                        audio_url = a;
                    }
                    if listen_id.is_none() {
                        listen_id = l;
                    }
                }
            }
        }
    }
    (audio_url, listen_id)
}

/// Decode a `bizlistenaudioinit` (23050) response payload, traversing nested sub-messages.
pub fn decode_biz_listen_audio_init_response(raw: &[u8]) -> Result<BizListenArticleReply> {
    let fields = check_ting_response(raw)?;
    let (audio_url, listen_id) = find_first_audio_or_listen_id(&fields, true);
    Ok(BizListenArticleReply {
        listen_id,
        audio_url,
        summary: None,
    })
}

/// Decode a `bizlistengetasrparagraph` (27343) response payload.
pub fn decode_biz_listen_asr_response(raw: &[u8]) -> Result<Option<String>> {
    let f = check_ting_response(raw)?;
    Ok(opt_str(&f, 6)?.or(opt_str(&f, 5)?))
}
