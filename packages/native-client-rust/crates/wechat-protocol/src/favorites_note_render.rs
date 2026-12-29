//! Render the editable body and the plain search preview from the same blocks.
use super::super::{
    append_html_escaped, append_note_text_html, note_lines, NOTE_ABSTRACT_LIMIT, OBJECT_REPLACEMENT,
};
use super::{check_media_html_id, FavoriteNotePart};
use anyhow::Result;

/// The note body HTML fragment the official editor saves for ordered text and
/// media parts: `<p>{line}</p>` per non-empty text line, `<br/>` per empty
/// line, `<div><object data-type="…" id="…" name="…" class="item item-"></object></div>`
/// per media item, and a trailing `<br/>` when the last part is media.
pub fn favorite_note_parts_html(parts: &[FavoriteNotePart]) -> Result<String> {
    let mut html = String::with_capacity(128);
    for part in parts {
        match part {
            FavoriteNotePart::Text(text) => append_note_text_html(&mut html, text),
            FavoriteNotePart::Bold { text } => wrapped_lines(&mut html, text, "<p><b>", "</b></p>"),
            FavoriteNotePart::Highlight { text } => {
                wrapped_lines(&mut html, text, "<p><mark>", "</mark></p>")
            }
            FavoriteNotePart::List { text, ordered } => {
                let (start, end) = if *ordered {
                    ("<ol>", "</ol>")
                } else {
                    ("<ul>", "</ul>")
                };
                html.push_str(start);
                wrapped_lines(&mut html, text, "<li>", "</li>");
                html.push_str(end);
            }
            FavoriteNotePart::Todo { text, checked } => {
                html.push_str(if *checked {
                    r#"<wn-todo checked="1">"#
                } else {
                    r#"<wn-todo checked="0">"#
                });
                append_html_escaped(&mut html, text);
                html.push_str("</wn-todo>");
            }
            FavoriteNotePart::Divider => html.push_str("<hr/>"),
            FavoriteNotePart::Location { html_id, .. } => append_object(&mut html, 6, html_id)?,
            FavoriteNotePart::Media(media) => {
                append_object(&mut html, media.kind.data_type(), &media.html_id)?
            }
        }
    }
    if matches!(
        parts.last(),
        Some(FavoriteNotePart::Media(_) | FavoriteNotePart::Location { .. })
    ) {
        html.push_str("<br/>");
    }
    Ok(html)
}

fn wrapped_lines(html: &mut String, text: &str, start: &str, end: &str) {
    for line in note_lines(text) {
        html.push_str(start);
        append_html_escaped(html, line);
        html.push_str(end);
    }
}

fn append_object(html: &mut String, kind: u32, id: &str) -> Result<()> {
    check_media_html_id(id)?;
    html.push_str(r#"<div><object data-type=""#);
    html.push_str(&kind.to_string());
    html.push_str(r#"" id=""#);
    append_html_escaped(html, id);
    html.push_str(r#"" name=""#);
    append_html_escaped(html, id);
    html.push_str(r#"" class="item item-"></object></div>"#);
    Ok(())
}

/// The text abstract the official editor repeats in a note's text data item:
/// every non-empty line across all text parts followed by a line feed, with
/// `\u{fffc}` written as a space and cut to [`NOTE_ABSTRACT_LIMIT`]
/// characters. Empty when the note has no non-empty text line.
pub fn favorite_note_parts_abstract(parts: &[FavoriteNotePart]) -> String {
    let mut summary = String::new();
    for part in parts {
        if let FavoriteNotePart::Text(text)
        | FavoriteNotePart::Bold { text }
        | FavoriteNotePart::Highlight { text }
        | FavoriteNotePart::Todo { text, .. }
        | FavoriteNotePart::List { text, .. } = part
        {
            for line in note_lines(text).into_iter().filter(|line| !line.is_empty()) {
                summary.push_str(line);
                summary.push('\n');
            }
        }
    }
    summary
        .chars()
        .map(|c| if c == OBJECT_REPLACEMENT { ' ' } else { c })
        .take(NOTE_ABSTRACT_LIMIT)
        .collect()
}
