//! The note flags of `wx favorites add` and `wx favorites set`, kept in the
//! order they appear on the command line.
use clap::{ArgMatches, Args, Command, Error as ClapError, FromArgMatches};
use std::path::PathBuf;

/// One ordered block passed on the command line for a Favorites note.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoteBlockArg {
    Text(String),
    Layout(wechat_core::FavoriteNoteBlock),
    Recording(PathBuf, u32),
    Image(PathBuf),
    Video(PathBuf),
    File(PathBuf),
    Message(String),
    Existing(String),
}

#[derive(Args)]
struct RawAddNoteArgs {
    /// Create a note from a trusted JSON document. Resolve local attachments relative to the document.
    #[arg(long,value_name="PATH",conflicts_with_all=["note","image","video","file","from_message"])]
    note_json: Option<PathBuf>,
    /// Add text to the note: each line is a paragraph. Repeat with media flags in the order they appear in the note. Each add makes a new note.
    #[arg(long, value_name = "NOTE", action = clap::ArgAction::Append)]
    note: Vec<String>,
    /// Upload this local picture and insert it into the note in argument order. Repeat for more.
    #[arg(long, value_name = "PATH", action = clap::ArgAction::Append)]
    image: Vec<PathBuf>,
    /// Upload this local video and insert it into the note in argument order. Repeat for more.
    #[arg(long, value_name = "PATH", action = clap::ArgAction::Append)]
    video: Vec<PathBuf>,
    /// Upload this local file and insert it into the note in argument order. Repeat for more.
    #[arg(long, value_name = "PATH", action = clap::ArgAction::Append)]
    file: Vec<PathBuf>,
    /// Insert a picture, video or file from this chat message ID into the note in argument order. Repeat for more.
    #[arg(long = "from-message", value_name = "MESSAGE_ID", action = clap::ArgAction::Append)]
    from_message: Vec<String>,
}

/// Ordered note blocks parsed for `wx favorites add`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AddNoteArgs {
    pub note_json: Option<PathBuf>,
    pub blocks: Vec<NoteBlockArg>,
}

impl Args for AddNoteArgs {
    fn augment_args(cmd: Command) -> Command {
        RawAddNoteArgs::augment_args(cmd)
    }

    fn augment_args_for_update(cmd: Command) -> Command {
        RawAddNoteArgs::augment_args_for_update(cmd)
    }
}

impl FromArgMatches for AddNoteArgs {
    fn from_arg_matches(matches: &ArgMatches) -> std::result::Result<Self, ClapError> {
        let raw = RawAddNoteArgs::from_arg_matches(matches)?;
        Ok(Self {
            note_json: raw.note_json,
            blocks: collect_ordered_blocks(
                matches,
                raw.note,
                raw.image,
                raw.video,
                raw.file,
                raw.from_message,
                vec![],
            ),
        })
    }

    fn update_from_arg_matches(
        &mut self,
        matches: &ArgMatches,
    ) -> std::result::Result<(), ClapError> {
        *self = Self::from_arg_matches(matches)?;
        Ok(())
    }
}

#[derive(Args)]
struct RawSetNoteArgs {
    /// Replace the note's text (when only --note flags are given, they are joined with newlines and stored pictures, videos and files are kept), or add a text block in argument order with --keep or media flags. Not together with tags. Exit 0 also covers outcome conflict_copy, where the note changed elsewhere and the edit was saved as a new note instead: check outcome.
    #[arg(
        long,
        value_name = "NOTE",
        action = clap::ArgAction::Append,
        conflicts_with_all = ["add_tags", "remove_tags"]
    )]
    note: Vec<String>,
    /// Upload this local picture and insert it into the note in argument order. Repeat for more. Not together with tags.
    #[arg(
        long,
        value_name = "PATH",
        action = clap::ArgAction::Append,
        conflicts_with_all = ["add_tags", "remove_tags"]
    )]
    image: Vec<PathBuf>,
    /// Upload this local video and insert it into the note in argument order. Repeat for more. Not together with tags.
    #[arg(
        long,
        value_name = "PATH",
        action = clap::ArgAction::Append,
        conflicts_with_all = ["add_tags", "remove_tags"]
    )]
    video: Vec<PathBuf>,
    /// Upload this local file and insert it into the note in argument order. Repeat for more. Not together with tags.
    #[arg(
        long,
        value_name = "PATH",
        action = clap::ArgAction::Append,
        conflicts_with_all = ["add_tags", "remove_tags"]
    )]
    file: Vec<PathBuf>,
    /// Insert a picture, video or file from this chat message ID into the note in argument order. Repeat for more. Not together with tags.
    #[arg(
        long = "from-message",
        value_name = "MESSAGE_ID",
        action = clap::ArgAction::Append,
        conflicts_with_all = ["add_tags", "remove_tags"]
    )]
    from_message: Vec<String>,
    /// Keep this existing attachment from the note in argument order, by its dataId from wx favorites get --json. Repeat for more. Not together with tags.
    #[arg(
        long,
        value_name = "DATA_ID",
        action = clap::ArgAction::Append,
        conflicts_with_all = ["add_tags", "remove_tags"]
    )]
    keep: Vec<String>,
}

/// Ordered note blocks parsed for `wx favorites set`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SetNoteArgs {
    pub blocks: Vec<NoteBlockArg>,
}

impl Args for SetNoteArgs {
    fn augment_args(cmd: Command) -> Command {
        RawSetNoteArgs::augment_args(cmd)
    }

    fn augment_args_for_update(cmd: Command) -> Command {
        RawSetNoteArgs::augment_args_for_update(cmd)
    }
}

impl FromArgMatches for SetNoteArgs {
    fn from_arg_matches(matches: &ArgMatches) -> std::result::Result<Self, ClapError> {
        let raw = RawSetNoteArgs::from_arg_matches(matches)?;
        Ok(Self {
            blocks: collect_ordered_blocks(
                matches,
                raw.note,
                raw.image,
                raw.video,
                raw.file,
                raw.from_message,
                raw.keep,
            ),
        })
    }

    fn update_from_arg_matches(
        &mut self,
        matches: &ArgMatches,
    ) -> std::result::Result<(), ClapError> {
        *self = Self::from_arg_matches(matches)?;
        Ok(())
    }
}

fn collect_ordered_blocks(
    matches: &ArgMatches,
    notes: Vec<String>,
    images: Vec<PathBuf>,
    videos: Vec<PathBuf>,
    files: Vec<PathBuf>,
    messages: Vec<String>,
    keeps: Vec<String>,
) -> Vec<NoteBlockArg> {
    let mut indexed: Vec<(usize, NoteBlockArg)> = Vec::new();
    push_indexed(matches, "note", notes, NoteBlockArg::Text, &mut indexed);
    push_indexed(matches, "image", images, NoteBlockArg::Image, &mut indexed);
    push_indexed(matches, "video", videos, NoteBlockArg::Video, &mut indexed);
    push_indexed(matches, "file", files, NoteBlockArg::File, &mut indexed);
    push_indexed(
        matches,
        "from_message",
        messages,
        NoteBlockArg::Message,
        &mut indexed,
    );
    push_indexed(matches, "keep", keeps, NoteBlockArg::Existing, &mut indexed);
    indexed.sort_by_key(|(index, _)| *index);
    indexed.into_iter().map(|(_, block)| block).collect()
}

fn push_indexed<T>(
    matches: &ArgMatches,
    id: &str,
    values: Vec<T>,
    wrap: fn(T) -> NoteBlockArg,
    out: &mut Vec<(usize, NoteBlockArg)>,
) {
    if values.is_empty() {
        return;
    }
    let indices: Vec<usize> = matches
        .indices_of(id)
        .map(|iter| iter.collect())
        .unwrap_or_default();
    for (idx, value) in values.into_iter().enumerate() {
        let position = indices.get(idx).copied().unwrap_or(usize::MAX);
        out.push((position, wrap(value)));
    }
}
