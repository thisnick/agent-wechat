//! Response decoders for Ting discovery, user-page, category, feed, item, and search RPCs.

use super::{
    check_ting_response, decode_ting_track_item, non_empty_http_url, opt_bytes, opt_str, opt_u32,
    repeated_bytes, TingCardItem, TingCategoryItem, TingFeedReply, TingSectionItem, TingTrackItem,
};
use crate::protobuf as p;
use anyhow::Result;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;

fn push_unique_track(tracks: &mut Vec<TingTrackItem>, track: TingTrackItem) {
    if !tracks.iter().any(|t| t.listen_id == track.listen_id) {
        tracks.push(track);
    }
}

fn push_unique_category(categories: &mut Vec<TingCategoryItem>, cat: TingCategoryItem) {
    if !cat.category_id.is_empty() && !categories.iter().any(|c| c.category_id == cat.category_id) {
        categories.push(cat);
    }
}

fn card_from_category(
    cat: &TingCategoryItem,
    card_id: String,
    preview_tracks: Vec<TingTrackItem>,
) -> TingCardItem {
    TingCardItem {
        card_id,
        category_id: Some(cat.category_id.clone()),
        listen_id: None,
        title: cat.name.clone(),
        sub_title: cat.sub_title.clone(),
        cover_url: cat.cover_url.clone(),
        card_type: cat.category_type,
        item_count: cat.item_count,
        is_liked: cat.is_liked,
        preview_tracks,
    }
}

fn b64_bytes(fields: &[p::Field], tag: u32) -> Option<String> {
    opt_bytes(fields, tag)
        .ok()
        .flatten()
        .filter(|b| !b.is_empty())
        .map(|b| STANDARD.encode(b))
}

/// Decode one nested `MMListenCategoryItem` message.
pub fn decode_ting_category_item(raw: &[u8]) -> Option<TingCategoryItem> {
    let cf = p::decode(raw).ok()?;
    let category_id = opt_str(&cf, 1)
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty())?;
    let name = opt_str(&cf, 2).ok().flatten().unwrap_or_default();
    if name.is_empty() && category_id.is_empty() {
        return None;
    }
    Some(TingCategoryItem {
        category_id,
        name,
        sub_title: opt_str(&cf, 4).ok().flatten().unwrap_or_default(),
        cover_url: non_empty_http_url(opt_str(&cf, 3).ok().flatten()),
        item_count: opt_u32(&cf, 6).ok().flatten().unwrap_or(0),
        category_type: opt_u32(&cf, 9).ok().flatten().unwrap_or(0),
        is_liked: opt_u32(&cf, 10).ok().flatten().unwrap_or(0) != 0,
    })
}

fn decode_discover_item_fields(
    it: &[p::Field],
    fallback_id: String,
    all_tracks: &mut Vec<TingTrackItem>,
    all_categories: &mut Vec<TingCategoryItem>,
    line_tracks: &mut Vec<TingTrackItem>,
    cards: &mut Vec<TingCardItem>,
) {
    let did = opt_str(it, 1)
        .ok()
        .flatten()
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback_id);
    let item_type = opt_u32(it, 2).ok().flatten().unwrap_or(0);
    let dtitle = opt_str(it, 3).ok().flatten().unwrap_or_default();
    let dcover = non_empty_http_url(opt_str(it, 4).ok().flatten());
    let dsub = opt_str(it, 9).ok().flatten().unwrap_or_default();

    let mut preview_tracks = Vec::new();
    for top in repeated_bytes(it, 104) {
        if let Some(track) = decode_ting_track_item(top) {
            preview_tracks.push(track);
        }
    }

    if let Ok(Some(single)) = opt_bytes(it, 101) {
        if let Some(mut track) = decode_ting_track_item(single) {
            if track.cover_url.is_none() {
                track.cover_url = dcover;
            }
            push_unique_track(all_tracks, track.clone());
            line_tracks.push(track);
            return;
        }
    }

    let cat_opt = opt_bytes(it, 103)
        .ok()
        .flatten()
        .or_else(|| opt_bytes(it, 102).ok().flatten())
        .and_then(decode_ting_category_item);
    if let Some(mut cat) = cat_opt {
        if cat.name.is_empty() {
            cat.name = dtitle;
        }
        if cat.sub_title.is_empty() {
            cat.sub_title = dsub;
        }
        if cat.cover_url.is_none() {
            cat.cover_url = dcover;
        }
        push_unique_category(all_categories, cat.clone());
        cards.push(card_from_category(&cat, did, preview_tracks));
        return;
    }

    if !dtitle.is_empty() || !preview_tracks.is_empty() {
        cards.push(TingCardItem {
            card_id: did,
            category_id: None,
            listen_id: None,
            title: dtitle,
            sub_title: dsub,
            cover_url: dcover,
            card_type: item_type,
            item_count: preview_tracks.len() as u32,
            is_liked: false,
            preview_tracks,
        });
    }
}

/// Decode a `discover` (11780), `listenaudiodiscover` (4369), `listentagdiscover` (10197),
/// or `listenmpdiscover` (4577) response payload.
pub fn decode_ting_discover_response(raw: &[u8]) -> Result<TingFeedReply> {
    let f = check_ting_response(raw)?;
    let mut sections = Vec::new();
    let mut tracks = Vec::new();
    let mut categories = Vec::new();

    for (line_idx, lb) in repeated_bytes(&f, 25)
        .into_iter()
        .chain(repeated_bytes(&f, 3))
        .enumerate()
    {
        let Ok(lf) = p::decode(lb) else { continue };
        let section_id = opt_str(&lf, 1)
            .ok()
            .flatten()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("line_{line_idx}"));
        let title = opt_str(&lf, 3).ok().flatten().unwrap_or_default();
        let sub_title = opt_str(&lf, 9).ok().flatten().unwrap_or_default();
        let mut cards = Vec::new();
        let mut line_tracks = Vec::new();

        for (item_idx, ib) in repeated_bytes(&lf, 4).into_iter().enumerate() {
            if let Ok(it) = p::decode(ib) {
                decode_discover_item_fields(
                    &it,
                    format!("{section_id}_{item_idx}"),
                    &mut tracks,
                    &mut categories,
                    &mut line_tracks,
                    &mut cards,
                );
            }
        }
        if !cards.is_empty() || !line_tracks.is_empty() {
            sections.push(TingSectionItem {
                section_id,
                title,
                sub_title,
                cards,
                tracks: line_tracks,
            });
        }
    }

    let has_more = opt_u32(&f, 5)?.unwrap_or(0) != 0;
    let session_buffer_base64 = b64_bytes(&f, 4);
    Ok(TingFeedReply {
        tracks,
        categories,
        sections,
        has_more,
        session_buffer_base64,
    })
}

/// Decode a `listendiscoveritem` (8541) response payload.
pub fn decode_ting_discover_item_response(raw: &[u8]) -> Result<TingFeedReply> {
    let f = check_ting_response(raw)?;
    let mut tracks = Vec::new();
    let mut categories = Vec::new();
    let mut cards = Vec::new();
    let mut line_tracks = Vec::new();
    for (idx, ib) in repeated_bytes(&f, 2).into_iter().enumerate() {
        if let Ok(it) = p::decode(ib) {
            decode_discover_item_fields(
                &it,
                format!("item_{idx}"),
                &mut tracks,
                &mut categories,
                &mut line_tracks,
                &mut cards,
            );
        }
    }
    let sections = if cards.is_empty() && line_tracks.is_empty() {
        Vec::new()
    } else {
        vec![TingSectionItem {
            section_id: "discover_items".into(),
            title: String::new(),
            sub_title: String::new(),
            cards,
            tracks: line_tracks,
        }]
    };
    Ok(TingFeedReply {
        tracks,
        categories,
        sections,
        has_more: false,
        session_buffer_base64: None,
    })
}

/// Decode a `listenuserpage` (11775) or `listenaudiouserpage` (8166) response payload.
pub fn decode_ting_user_page_response(raw: &[u8]) -> Result<TingFeedReply> {
    let f = check_ting_response(raw)?;
    let mut sections = Vec::new();
    let mut categories = Vec::new();
    for (idx, sb) in repeated_bytes(&f, 3)
        .into_iter()
        .chain(repeated_bytes(&f, 4))
        .enumerate()
    {
        let Ok(sf) = p::decode(sb) else { continue };
        let title = opt_str(&sf, 1)
            .ok()
            .flatten()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "我的音频".into());
        let sec_cid = opt_str(&sf, 4).ok().flatten().unwrap_or_default();
        let mut cards = Vec::new();
        for (cidx, cb) in repeated_bytes(&sf, 2).into_iter().enumerate() {
            if let Some(cat) = decode_ting_category_item(cb) {
                push_unique_category(&mut categories, cat.clone());
                cards.push(card_from_category(
                    &cat,
                    format!("user_{idx}_{cidx}_{}", cat.category_id),
                    Vec::new(),
                ));
            }
        }
        if !cards.is_empty() || !sec_cid.is_empty() {
            sections.push(TingSectionItem {
                section_id: if sec_cid.is_empty() {
                    format!("user_sec_{idx}")
                } else {
                    sec_cid
                },
                title,
                sub_title: String::new(),
                cards,
                tracks: Vec::new(),
            });
        }
    }
    Ok(TingFeedReply {
        tracks: Vec::new(),
        categories,
        sections,
        has_more: false,
        session_buffer_base64: None,
    })
}

/// Decode a `listencategories` (6264) response payload.
pub fn decode_ting_categories_response(
    raw: &[u8],
    requested_category_id: &str,
) -> Result<TingFeedReply> {
    let f = check_ting_response(raw)?;
    let mut categories = Vec::new();
    for cb in repeated_bytes(&f, 3) {
        if let Some(cat) = decode_ting_category_item(cb) {
            if !requested_category_id.is_empty() && cat.category_id == requested_category_id {
                continue;
            }
            push_unique_category(&mut categories, cat);
        }
    }
    if requested_category_id.is_empty() {
        for tag in [102u32, 103, 104] {
            if let Ok(Some(cb)) = opt_bytes(&f, tag) {
                if let Some(cat) = decode_ting_category_item(cb) {
                    push_unique_category(&mut categories, cat);
                }
            }
        }
    }
    let cards: Vec<TingCardItem> = categories
        .iter()
        .enumerate()
        .map(|(i, c)| card_from_category(c, format!("cat_{i}_{}", c.category_id), Vec::new()))
        .collect();
    let sections = if cards.is_empty() {
        Vec::new()
    } else {
        vec![TingSectionItem {
            section_id: "categories".into(),
            title: "分类列表".into(),
            sub_title: String::new(),
            cards,
            tracks: Vec::new(),
        }]
    };
    Ok(TingFeedReply {
        tracks: Vec::new(),
        categories,
        sections,
        has_more: opt_u32(&f, 6)?.unwrap_or(0) != 0,
        session_buffer_base64: None,
    })
}

/// Decode a `listencategorylist` (22787) response payload.
pub fn decode_ting_category_list_response(
    raw: &[u8],
    requested_category_id: &str,
) -> Result<TingFeedReply> {
    let f = check_ting_response(raw)?;
    let mut categories = Vec::new();
    for rb in repeated_bytes(&f, 2)
        .into_iter()
        .chain(repeated_bytes(&f, 3))
    {
        let parsed = decode_ting_category_item(rb).or_else(|| {
            let rf = p::decode(rb).ok()?;
            for tag in [2u32, 3, 103] {
                if let Ok(Some(cb)) = opt_bytes(&rf, tag) {
                    if let Some(cat) = decode_ting_category_item(cb) {
                        return Some(cat);
                    }
                }
            }
            None
        });
        if let Some(cat) = parsed {
            if cat.category_id != requested_category_id {
                push_unique_category(&mut categories, cat);
            }
        }
    }
    let cards: Vec<TingCardItem> = categories
        .iter()
        .enumerate()
        .map(|(i, c)| card_from_category(c, format!("catlist_{i}_{}", c.category_id), Vec::new()))
        .collect();
    let sections = if cards.is_empty() {
        Vec::new()
    } else {
        vec![TingSectionItem {
            section_id: "category_list".into(),
            title: "歌单内容".into(),
            sub_title: String::new(),
            cards,
            tracks: Vec::new(),
        }]
    };
    Ok(TingFeedReply {
        tracks: Vec::new(),
        categories,
        sections,
        has_more: opt_u32(&f, 4)?.unwrap_or(0) != 0,
        session_buffer_base64: b64_bytes(&f, 6),
    })
}

/// Decode a `listenfeed` (6493) response payload.
/// `tag 2` is the continuation session buffer, `tag 3` holds `MMListenItem` records,
/// `tag 4` holds `MMListenCard` wrappers (`tag 3` = items), and `tag 5` is `has_more`.
pub fn decode_ting_feed_response(raw: &[u8]) -> Result<TingFeedReply> {
    let f = check_ting_response(raw)?;
    let mut tracks = Vec::new();
    for ib in repeated_bytes(&f, 3) {
        if let Some(track) = decode_ting_track_item(ib) {
            push_unique_track(&mut tracks, track);
        }
    }
    for cb in repeated_bytes(&f, 4) {
        if let Ok(cf) = p::decode(cb) {
            for ib in repeated_bytes(&cf, 3) {
                if let Some(track) = decode_ting_track_item(ib) {
                    push_unique_track(&mut tracks, track);
                }
            }
        }
    }
    Ok(TingFeedReply {
        tracks,
        categories: Vec::new(),
        sections: Vec::new(),
        has_more: opt_u32(&f, 5)?.unwrap_or(0) != 0,
        session_buffer_base64: b64_bytes(&f, 2),
    })
}

/// Decode a `listencategoryfeed` (10345) response payload.
/// `tag 2` holds repeated line messages (`tag 2` = items, `tag 3` = `has_more`, `tag 4` = cursor).
pub fn decode_ting_category_feed_response(raw: &[u8]) -> Result<TingFeedReply> {
    let f = check_ting_response(raw)?;
    let mut tracks = Vec::new();
    let mut categories = Vec::new();
    let mut sections = Vec::new();
    let mut has_more = false;
    let mut session_buffer_base64 = None;
    for (lidx, lb) in repeated_bytes(&f, 2).into_iter().enumerate() {
        let Ok(lf) = p::decode(lb) else { continue };
        if opt_u32(&lf, 3).ok().flatten().unwrap_or(0) != 0 {
            has_more = true;
        }
        if session_buffer_base64.is_none() {
            session_buffer_base64 = b64_bytes(&lf, 4);
        }
        let mut cards = Vec::new();
        let mut line_tracks = Vec::new();
        for (iidx, ib) in repeated_bytes(&lf, 2).into_iter().enumerate() {
            if let Ok(it) = p::decode(ib) {
                decode_discover_item_fields(
                    &it,
                    format!("catfeed_{lidx}_{iidx}"),
                    &mut tracks,
                    &mut categories,
                    &mut line_tracks,
                    &mut cards,
                );
            }
        }
        if !cards.is_empty() || !line_tracks.is_empty() {
            sections.push(TingSectionItem {
                section_id: format!("catfeed_line_{lidx}"),
                title: String::new(),
                sub_title: String::new(),
                cards,
                tracks: line_tracks,
            });
        }
    }
    Ok(TingFeedReply {
        tracks,
        categories,
        sections,
        has_more,
        session_buffer_base64,
    })
}

/// Decode a `listenfeedidlist` (8657) response payload.
/// `tag 2` holds wrapper rows (`tag 6/7`, `tag 8 -> tag 3`, or `tag 20 -> tag 5` = `MMListenItem`),
/// `tag 3` is `session_buffer`, and `tag 4` is `has_more`.
pub fn decode_ting_feed_id_list_response(raw: &[u8]) -> Result<TingFeedReply> {
    let f = check_ting_response(raw)?;
    let mut tracks = Vec::new();
    for rb in repeated_bytes(&f, 2) {
        let Ok(rf) = p::decode(rb) else { continue };
        let mut found = false;
        for tag in [6u32, 7] {
            if let Ok(Some(ib)) = opt_bytes(&rf, tag) {
                if let Some(track) = decode_ting_track_item(ib) {
                    push_unique_track(&mut tracks, track);
                    found = true;
                    break;
                }
            }
        }
        if !found {
            if let Ok(Some(rel_b)) = opt_bytes(&rf, 8) {
                if let Ok(rel_f) = p::decode(rel_b) {
                    if let Ok(Some(ib)) = opt_bytes(&rel_f, 3) {
                        if let Some(track) = decode_ting_track_item(ib) {
                            push_unique_track(&mut tracks, track);
                            found = true;
                        }
                    }
                }
            }
        }
        if !found {
            if let Ok(Some(eb)) = opt_bytes(&rf, 20) {
                if let Ok(ef) = p::decode(eb) {
                    if let Ok(Some(mb)) = opt_bytes(&ef, 5) {
                        if let Some(track) = decode_ting_track_item(mb) {
                            push_unique_track(&mut tracks, track);
                        }
                    }
                }
            }
        }
    }
    Ok(TingFeedReply {
        tracks,
        categories: Vec::new(),
        sections: Vec::new(),
        has_more: opt_u32(&f, 4)?.unwrap_or(0) != 0,
        session_buffer_base64: b64_bytes(&f, 3),
    })
}

/// Decode a `listenfeedmixedlist` (10812) response payload.
/// `tag 2` holds `MMListenAudioMixFeedItem` rows (`tag 3/6/2` = item, `tag 4 -> tag 2` = items),
/// `tag 3` is `session_buffer`, and `tag 4` is `has_more`.
pub fn decode_ting_feed_mixed_list_response(raw: &[u8]) -> Result<TingFeedReply> {
    let f = check_ting_response(raw)?;
    let mut tracks = Vec::new();
    for rb in repeated_bytes(&f, 2) {
        let Ok(rf) = p::decode(rb) else { continue };
        let mut found = false;
        for tag in [3u32, 6, 2] {
            if let Ok(Some(ib)) = opt_bytes(&rf, tag) {
                if let Some(track) = decode_ting_track_item(ib) {
                    if !track.listen_id.is_empty() {
                        push_unique_track(&mut tracks, track);
                        found = true;
                        break;
                    }
                }
            }
        }
        if let Ok(Some(cb)) = opt_bytes(&rf, 4) {
            if let Ok(cf) = p::decode(cb) {
                for eb in repeated_bytes(&cf, 2) {
                    if let Some(track) = decode_ting_track_item(eb) {
                        if !track.listen_id.is_empty() {
                            push_unique_track(&mut tracks, track);
                            found = true;
                        }
                    }
                }
            }
        }
        if !found {
            if let Some(track) = decode_ting_track_item(rb) {
                if !track.listen_id.is_empty() {
                    push_unique_track(&mut tracks, track);
                }
            }
        }
    }
    Ok(TingFeedReply {
        tracks,
        categories: Vec::new(),
        sections: Vec::new(),
        has_more: opt_u32(&f, 4)?.unwrap_or(0) != 0,
        session_buffer_base64: b64_bytes(&f, 3),
    })
}

/// Decode a `listenitem` (8167) response payload.
pub fn decode_ting_listen_item_response(raw: &[u8]) -> Result<Vec<TingTrackItem>> {
    let f = check_ting_response(raw)?;
    let mut tracks = Vec::new();
    for ib in repeated_bytes(&f, 2) {
        if let Some(track) = decode_ting_track_item(ib) {
            push_unique_track(&mut tracks, track);
        }
    }
    Ok(tracks)
}

fn decode_search_bucket(
    bucket_bytes: &[u8],
    default_title: &str,
    bucket_id: &str,
    is_track_bucket: bool,
    all_tracks: &mut Vec<TingTrackItem>,
    all_categories: &mut Vec<TingCategoryItem>,
    sections: &mut Vec<TingSectionItem>,
) {
    let Ok(bf) = p::decode(bucket_bytes) else {
        return;
    };
    let title = opt_str(&bf, 3)
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| default_title.to_owned());
    let mut sec_tracks = Vec::new();
    let mut sec_cards = Vec::new();

    for rb in repeated_bytes(&bf, 2) {
        let Ok(rf) = p::decode(rb) else { continue };
        if let Ok(Some(ib)) = opt_bytes(&rf, 5) {
            if let Some(track) = decode_ting_track_item(ib) {
                push_unique_track(all_tracks, track.clone());
                sec_tracks.push(track);
            }
        }
        if let Ok(Some(cb)) = opt_bytes(&rf, 6) {
            if let Some(cat) = decode_ting_category_item(cb) {
                push_unique_category(all_categories, cat.clone());
                let idx = sec_cards.len();
                sec_cards.push(card_from_category(
                    &cat,
                    format!("{bucket_id}_{idx}_{}", cat.category_id),
                    Vec::new(),
                ));
            }
        }
    }
    for ib in repeated_bytes(&bf, 1) {
        if is_track_bucket {
            if let Some(track) = decode_ting_track_item(ib) {
                push_unique_track(all_tracks, track.clone());
                sec_tracks.push(track);
            }
        } else if let Some(cat) = decode_ting_category_item(ib) {
            push_unique_category(all_categories, cat.clone());
            let idx = sec_cards.len();
            sec_cards.push(card_from_category(
                &cat,
                format!("{bucket_id}_raw_{idx}_{}", cat.category_id),
                Vec::new(),
            ));
        }
    }
    if !sec_tracks.is_empty() || !sec_cards.is_empty() {
        sections.push(TingSectionItem {
            section_id: bucket_id.to_owned(),
            title,
            sub_title: String::new(),
            cards: sec_cards,
            tracks: sec_tracks,
        });
    }
}

/// Decode a `listensearch` (7253) response payload.
pub fn decode_ting_search_response(raw: &[u8]) -> Result<TingFeedReply> {
    let f = check_ting_response(raw)?;
    let mut sections = Vec::new();
    let mut tracks = Vec::new();
    let mut categories = Vec::new();

    for (tag, title, id, is_track) in [
        (2u32, "单曲", "search_music", true),
        (3u32, "歌手", "search_singer", false),
        (7u32, "歌单", "search_playlist", false),
        (4u32, "专辑", "search_album", false),
        (5u32, "音频", "search_nonmusic", true),
        (6u32, "公众号", "search_mpuser", false),
    ] {
        if let Ok(Some(b)) = opt_bytes(&f, tag) {
            decode_search_bucket(
                b,
                title,
                id,
                is_track,
                &mut tracks,
                &mut categories,
                &mut sections,
            );
        }
    }
    for (lidx, lb) in repeated_bytes(&f, 8).into_iter().enumerate() {
        let Ok(lf) = p::decode(lb) else { continue };
        let line_title = opt_str(&lf, 102).ok().flatten().unwrap_or_default();
        for (tag, fallback_title, is_track) in [
            (2u32, "单曲", true),
            (3u32, "歌手", false),
            (7u32, "歌单", false),
            (4u32, "专辑", false),
            (5u32, "音频", true),
            (6u32, "公众号", false),
        ] {
            if let Ok(Some(b)) = opt_bytes(&lf, tag) {
                let heading = if line_title.is_empty() {
                    fallback_title
                } else {
                    &line_title
                };
                decode_search_bucket(
                    b,
                    heading,
                    &format!("search_line_{lidx}_{tag}"),
                    is_track,
                    &mut tracks,
                    &mut categories,
                    &mut sections,
                );
            }
        }
    }
    Ok(TingFeedReply {
        tracks,
        categories,
        sections,
        has_more: opt_u32(&f, 100)?.unwrap_or(0) != 0,
        session_buffer_base64: b64_bytes(&f, 50),
    })
}
