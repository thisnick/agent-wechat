//! Local attachment paths are resolved before the shared CLI upload step.
use super::{FavoriteNoteBlock, NoteBlockArg};
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    blocks: Vec<Block>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Block {
    Text {
        text: String,
    },
    Bold {
        text: String,
    },
    Highlight {
        text: String,
    },
    Todo {
        text: String,
        checked: bool,
    },
    List {
        text: String,
        ordered: bool,
    },
    Divider {},
    #[serde(rename_all = "camelCase")]
    Location {
        latitude_e6: i32,
        longitude_e6: i32,
        label: String,
    },
    #[serde(rename_all = "camelCase")]
    Recording {
        path: PathBuf,
        duration_ms: u32,
    },
    Image {
        path: PathBuf,
    },
    Video {
        path: PathBuf,
    },
    File {
        path: PathBuf,
    },
    #[serde(rename_all = "camelCase")]
    Message {
        message_id: String,
    },
}

pub(super) fn read(path: &Path) -> Result<Vec<NoteBlockArg>> {
    let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
    parse(&bytes, path.parent().context("missing document directory")?)
}

fn parse(bytes: &[u8], base: &Path) -> Result<Vec<NoteBlockArg>> {
    let doc: Document = serde_json::from_slice(bytes).context("invalid note JSON")?;
    ensure!(!doc.blocks.is_empty(), "empty note");
    use FavoriteNoteBlock as Api;
    use NoteBlockArg as Arg;
    Ok(doc
        .blocks
        .into_iter()
        .map(|block| match block {
            Block::Text { text } => Arg::Text(text),
            Block::Bold { text } => Arg::Layout(Api::Bold { text }),
            Block::Highlight { text } => Arg::Layout(Api::Highlight { text }),
            Block::Todo { text, checked } => Arg::Layout(Api::Todo { text, checked }),
            Block::List { text, ordered } => Arg::Layout(Api::List { text, ordered }),
            Block::Divider {} => Arg::Layout(Api::Divider {}),
            Block::Location {
                latitude_e6,
                longitude_e6,
                label,
            } => Arg::Layout(Api::Location {
                latitude_e6,
                longitude_e6,
                label,
            }),
            Block::Recording { path, duration_ms } => Arg::Recording(base.join(path), duration_ms),
            Block::Image { path } => Arg::Image(base.join(path)),
            Block::Video { path } => Arg::Video(base.join(path)),
            Block::File { path } => Arg::File(base.join(path)),
            Block::Message { message_id } => Arg::Message(message_id),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn divider_rejects_extra_fields() {
        let base = Path::new(".");
        assert_eq!(
            parse(br#"{"blocks":[{"kind":"divider"}]}"#, base).unwrap(),
            vec![NoteBlockArg::Layout(FavoriteNoteBlock::Divider {})]
        );
        assert!(parse(br#"{"blocks":[{"kind":"divider","text":"lost"}]}"#, base).is_err());
    }

    #[test]
    fn resolves_attachments_in_order_and_rejects_unknown_fields() {
        let base = Path::new("trip");
        let input = br#"{"blocks":[
            {"kind":"todo","checked":false,"text":"Go"},
            {"kind":"image","path":"pic.png"},
            {"kind":"recording","path":"voice.speex","durationMs":1300}
        ]}"#;
        let blocks = parse(input, base).unwrap();
        assert_eq!(
            blocks,
            vec![
                NoteBlockArg::Layout(FavoriteNoteBlock::Todo {
                    text: "Go".into(),
                    checked: false
                }),
                NoteBlockArg::Image(base.join("pic.png")),
                NoteBlockArg::Recording(base.join("voice.speex"), 1300)
            ]
        );
        assert!(parse(
            br#"{"blocks":[{"kind":"bold","text":"x","html":"unsafe"}]}"#,
            base
        )
        .is_err());
    }
}
