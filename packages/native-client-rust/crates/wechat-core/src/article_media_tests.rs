//! Synthetic HTML fixtures verifying structured media extraction from `#js_content`.
use super::*;
use scraper::{Html, Selector};

fn extract_from_html(html: &str) -> Vec<ArticleMedia> {
    let document = Html::parse_document(html);
    let selector = Selector::parse("#js_content").unwrap();
    let body = document.select(&selector).next().expect("#js_content");
    extract(body)
}

#[test]
fn extracts_gif_image_and_video_iframe_in_document_order() {
    let html = r#"<html><body>
        <div id="js_content" style="visibility: hidden; opacity: 0;">
            <p><img data-src="//img.example.invalid/a?wx_fmt=gif" alt="Animated   demo" data-w="640" data-h="360" /></p>
            <section><iframe class="video_iframe rich_pages" data-src="https://v.example.invalid/player?vid=demo" data-cover="https%3A%2F%2Fimg.example.invalid%2Fposter.jpg" data-w="1280" data-h="720" data-duration="95" title="Demo clip"></iframe></section>
        </div>
    </body></html>"#;
    let media = extract_from_html(html);
    assert_eq!(
        media,
        vec![
            ArticleMedia {
                kind: ArticleMediaKind::Image,
                source_kind: ArticleMediaSourceKind::Direct,
                url: Some("https://img.example.invalid/a?wx_fmt=gif".into()),
                format: Some("gif".into()),
                poster_url: None,
                alt: Some("Animated demo".into()),
                title: None,
                width: Some(640),
                height: Some(360),
                duration_seconds: None,
                media_id: None,
            },
            ArticleMedia {
                kind: ArticleMediaKind::Video,
                source_kind: ArticleMediaSourceKind::Player,
                url: Some("https://v.example.invalid/player?vid=demo".into()),
                format: None,
                poster_url: Some("https://img.example.invalid/poster.jpg".into()),
                alt: None,
                title: Some("Demo clip".into()),
                width: Some(1280),
                height: Some(720),
                duration_seconds: Some(95),
                media_id: Some("demo".into()),
            },
        ]
    );
}

#[test]
fn distinguishes_direct_player_and_id_only_references_without_guessing_urls() {
    let html = r#"<div id="js_content">
        <video poster="//img.example.invalid/v-poster.png" width="800px" height="450px" data-duration="01:30">
            <source data-src="https://v.example.invalid/clip" type="video/mp4; codecs=avc1" />
        </video>
        <audio src="https://a.example.invalid/note.mp3" title="Voice note" duration="12.6"></audio>
        <mpvoice src="/cgi-bin/readtemplate?t=tmpl/audio_tmpl" name="Episode 1" play_length="65000" voice_encode_fileid="voice_ref_1"></mpvoice>
        <qqmusic music_name="Track A" mid="song_mid_1" albumurl="//img.example.invalid/album.jpg" play_length="210"></qqmusic>
        <qqmusic music_name="Track B" mid="song_mid_2" audiourl="https://a.example.invalid/track.m4a"></qqmusic>
        <mp-common-videosnap data-id="snap_1" data-url="https://img.example.invalid/snap-cover.jpg" data-title="Short clip" data-width="720" data-height="1280"></mp-common-videosnap>
        <mp-common-profile data-nickname="Not media"></mp-common-profile>
    </div>"#;
    let media = extract_from_html(html);
    assert_eq!(media.len(), 6);

    assert_eq!(media[0].kind, ArticleMediaKind::Video);
    assert_eq!(media[0].source_kind, ArticleMediaSourceKind::Direct);
    assert_eq!(
        media[0].url.as_deref(),
        Some("https://v.example.invalid/clip")
    );
    assert_eq!(media[0].format.as_deref(), Some("mp4"));
    assert_eq!(
        media[0].poster_url.as_deref(),
        Some("https://img.example.invalid/v-poster.png")
    );
    assert_eq!((media[0].width, media[0].height), (Some(800), Some(450)));
    assert_eq!(media[0].duration_seconds, Some(90));

    assert_eq!(media[1].kind, ArticleMediaKind::Audio);
    assert_eq!(media[1].source_kind, ArticleMediaSourceKind::Direct);
    assert_eq!(
        media[1].url.as_deref(),
        Some("https://a.example.invalid/note.mp3")
    );
    assert_eq!(media[1].format.as_deref(), Some("mp3"));
    assert_eq!(media[1].title.as_deref(), Some("Voice note"));
    assert_eq!(media[1].duration_seconds, Some(13));

    // Relative template src on mpvoice is not turned into a guessed URL.
    assert_eq!(media[2].kind, ArticleMediaKind::Audio);
    assert_eq!(media[2].source_kind, ArticleMediaSourceKind::Reference);
    assert_eq!(media[2].url, None);
    assert_eq!(media[2].media_id.as_deref(), Some("voice_ref_1"));
    assert_eq!(media[2].title.as_deref(), Some("Episode 1"));
    assert_eq!(media[2].duration_seconds, Some(65));

    // qqmusic without audiourl or http src stays Reference, and bare numeric play_length is omitted
    // rather than guessing seconds vs milliseconds.
    assert_eq!(media[3].kind, ArticleMediaKind::Audio);
    assert_eq!(media[3].source_kind, ArticleMediaSourceKind::Reference);
    assert_eq!(media[3].url, None);
    assert_eq!(media[3].media_id.as_deref(), Some("song_mid_1"));
    assert_eq!(media[3].title.as_deref(), Some("Track A"));
    assert_eq!(
        media[3].poster_url.as_deref(),
        Some("https://img.example.invalid/album.jpg")
    );
    assert_eq!(media[3].duration_seconds, None);

    // qqmusic with audiourl is Direct.
    assert_eq!(media[4].kind, ArticleMediaKind::Audio);
    assert_eq!(media[4].source_kind, ArticleMediaSourceKind::Direct);
    assert_eq!(
        media[4].url.as_deref(),
        Some("https://a.example.invalid/track.m4a")
    );
    assert_eq!(media[4].format.as_deref(), Some("m4a"));
    assert_eq!(media[4].media_id.as_deref(), Some("song_mid_2"));

    // videosnap keeps data-url strictly as posterUrl, never as a direct video url.
    assert_eq!(media[5].kind, ArticleMediaKind::Video);
    assert_eq!(media[5].source_kind, ArticleMediaSourceKind::Reference);
    assert_eq!(media[5].url, None);
    assert_eq!(
        media[5].poster_url.as_deref(),
        Some("https://img.example.invalid/snap-cover.jpg")
    );
    assert_eq!(media[5].media_id.as_deref(), Some("snap_1"));
    assert_eq!(media[5].title.as_deref(), Some("Short clip"));
    assert_eq!((media[5].width, media[5].height), (Some(720), Some(1280)));
}

#[test]
fn excludes_hidden_script_template_svg_outside_body_and_unsafe_urls() {
    let html = r#"<html><body>
        <img data-src="https://img.example.invalid/outside.png" />
        <div id="js_content" style="visibility: hidden; opacity: 0;">
            <div style="display: none;"><img data-src="https://img.example.invalid/none.png" /></div>
            <div style="display: none !important;"><div style="visibility: visible;"><img data-src="https://img.example.invalid/none-important.png" /></div></div>
            <div hidden><img data-src="https://img.example.invalid/hidden-attr.png" /></div>
            <div style="visibility: hidden;"><img data-src="https://img.example.invalid/vis-hidden.png" /></div>
            <div style="visibility: hidden;"><div style="visibility: visible;"><img data-src="https://img.example.invalid/vis-override.png" /></div></div>
            <script><img data-src="https://img.example.invalid/in-script.png" /></script>
            <style>.x { background: url(https://img.example.invalid/in-style.png); }</style>
            <noscript><img data-src="https://img.example.invalid/in-noscript.png" /></noscript>
            <template><img data-src="https://img.example.invalid/in-template.png" /></template>
            <svg><foreignObject><img data-src="https://img.example.invalid/in-svg.png" /></foreignObject></svg>
            <img src="data:image/svg+xml,%3Csvg%3E%3C/svg%3E" />
            <img data-src="javascript:alert(1)" />
            <img data-src="https://user:pass@img.example.invalid/cred.png" />
            <iframe src="https://ads.example.invalid/widget"></iframe>
            <iframe class="video_iframe" data-src="javascript:void(0)"></iframe>
            <img data-src="https://img.example.invalid/visible.webp" data-type="webp" width="100%" />
        </div>
    </body></html>"#;
    let media = extract_from_html(html);
    let urls: Vec<Option<&str>> = media.iter().map(|m| m.url.as_deref()).collect();
    assert_eq!(
        urls,
        vec![
            Some("https://img.example.invalid/vis-override.png"),
            Some("https://img.example.invalid/visible.webp"),
        ]
    );
    assert_eq!(media[1].format.as_deref(), Some("webp"));
    assert_eq!(media[1].width, None);
}

#[test]
fn enforces_media_item_count_and_string_bounds() {
    let mut body = String::from(r#"<div id="js_content">"#);
    for i in 0..(MAX_MEDIA_ITEMS + 25) {
        body.push_str(&format!(
            r#"<img data-src="https://img.example.invalid/{i}.png" alt="{}" />"#,
            "a".repeat(MAX_TEXT_CHARS + 50)
        ));
    }
    body.push_str("</div>");
    let media = extract_from_html(&body);
    assert_eq!(media.len(), MAX_MEDIA_ITEMS);
    assert_eq!(media[0].alt.as_ref().unwrap().len(), MAX_TEXT_CHARS);
}

#[test]
fn handles_non_ascii_dimensions_important_css_non_media_mid_iframes_and_custom_video_audio() {
    let oversized_poster = format!(
        "https%3A%2F%2Fimg.example.invalid%2F{}",
        "a".repeat(MAX_URL_BYTES * 4)
    );
    let html = format!(
        r#"<div id="js_content">
            <img data-src="https://img.example.invalid/unicode-dim.png" width="100％" height="自动" />
            <div style="display: none !important; display: block;"><img data-src="https://img.example.invalid/hidden-important.png" /></div>
            <div style="visibility: hidden !important; visibility: visible;"><img data-src="https://img.example.invalid/vis-important.png" /></div>
            <iframe src="https://mp.weixin.qq.com/mp/newappmsgvote?action=show&amp;mid=2650012345&amp;idx=1"></iframe>
            <iframe class="audio_iframe" data-src="https://a.example.invalid/player?voice_encode_fileid=v_iframe_1" play_length="42000" name="Audio embed"></iframe>
            <iframe class="qqmusic_iframe" data-src="https://music.example.invalid/player?mid=song_9" play_length="185" music_name="Embedded Song"></iframe>
            <iframe musicid="song_unclassed" play_length="270000" music_name="Unclassed Song"></iframe>
            <qqmusic mid="song_mid_clock" play_length="03:30" music_name="Clock Song"></qqmusic>
            <mpvideo data-mpvid="mpvid_1" data-cover="{oversized_poster}" data-title="Ref video"></mpvideo>
            <mp-common-video data-src="https://v.example.invalid/clip.mp4" data-mpvid="mpvid_2" data-title="Direct mp video"></mp-common-video>
        </div>"#
    );
    let media = extract_from_html(&html);
    assert_eq!(media.len(), 7);

    // Non-ASCII dimension attributes return None without panicking.
    assert_eq!(
        media[0].url.as_deref(),
        Some("https://img.example.invalid/unicode-dim.png")
    );
    assert_eq!((media[0].width, media[0].height), (None, None));

    // Audio iframe with voice_encode_fileid and millisecond play_length.
    assert_eq!(media[1].kind, ArticleMediaKind::Audio);
    assert_eq!(media[1].source_kind, ArticleMediaSourceKind::Player);
    assert_eq!(media[1].media_id.as_deref(), Some("v_iframe_1"));
    assert_eq!(media[1].duration_seconds, Some(42));
    assert_eq!(media[1].title.as_deref(), Some("Audio embed"));

    // QQ Music iframe keeps `mid` and omits ambiguous bare numeric `play_length`.
    assert_eq!(media[2].kind, ArticleMediaKind::Audio);
    assert_eq!(media[2].source_kind, ArticleMediaSourceKind::Player);
    assert_eq!(media[2].media_id.as_deref(), Some("song_9"));
    assert_eq!(media[2].duration_seconds, None);
    assert_eq!(media[2].title.as_deref(), Some("Embedded Song"));

    // Unclassed music iframe also omits bare numeric `play_length` instead of assuming ms.
    assert_eq!(media[3].kind, ArticleMediaKind::Audio);
    assert_eq!(media[3].source_kind, ArticleMediaSourceKind::Reference);
    assert_eq!(media[3].media_id.as_deref(), Some("song_unclassed"));
    assert_eq!(media[3].duration_seconds, None);

    // Unambiguous clock-formatted `play_length` on `<qqmusic>` is parsed as seconds.
    assert_eq!(media[4].kind, ArticleMediaKind::Audio);
    assert_eq!(media[4].source_kind, ArticleMediaSourceKind::Reference);
    assert_eq!(media[4].media_id.as_deref(), Some("song_mid_clock"));
    assert_eq!(media[4].duration_seconds, Some(210));

    // mpvideo reference ignores oversized encoded poster without unbounded decode.
    assert_eq!(media[5].kind, ArticleMediaKind::Video);
    assert_eq!(media[5].source_kind, ArticleMediaSourceKind::Reference);
    assert_eq!(media[5].url, None);
    assert_eq!(media[5].poster_url, None);
    assert_eq!(media[5].media_id.as_deref(), Some("mpvid_1"));

    // mp-common-video with direct .mp4 URL.
    assert_eq!(media[6].kind, ArticleMediaKind::Video);
    assert_eq!(media[6].source_kind, ArticleMediaSourceKind::Direct);
    assert_eq!(
        media[6].url.as_deref(),
        Some("https://v.example.invalid/clip.mp4")
    );
    assert_eq!(media[6].format.as_deref(), Some("mp4"));
    assert_eq!(media[6].media_id.as_deref(), Some("mpvid_2"));
}
