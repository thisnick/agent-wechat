//! Upload notices and the files that replace them. While a sender's client
//! uploads a file it posts an upload notice (49/74, or 49/131). The file that
//! follows (49/6, or 49/130) names the notice's server ID in
//! `appattach/overwrite_newmsgid`, and the official Linux client overwrites the
//! notice's row with the file. `sync_upload_notices.rs` applies that rule on
//! receive; this module reads the XML and keeps what the rule remembers.
//!
//! As in the official client, what is remembered lives in memory only: the
//! notices a file already handled, and for 300 seconds after a replacement, the
//! notice's server ID so a recall aimed at it reaches the file. Nothing is
//! written to the sidecar, so both are forgotten on restart, as there.
use crate::app_subtypes::{FILE, FILE_UPLOAD_NOTICE, FILE_UPLOAD_NOTICE_VARIANT, FILE_VARIANT};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// How long a recall aimed at a replaced notice is sent to its file, in seconds.
pub(crate) const RECALL_REDIRECT_SECONDS: i64 = 300;
/// Most notices remembered as handled per process; the oldest go first.
const HANDLED_LIMIT: usize = 4096;

/// Whether an application-message subtype is an upload notice.
pub(crate) fn is_upload_notice(subtype: i32) -> bool {
    matches!(subtype, FILE_UPLOAD_NOTICE | FILE_UPLOAD_NOTICE_VARIANT)
}

/// Whether an application-message subtype is a file that can replace a notice.
pub(crate) fn is_upload_file(subtype: i32) -> bool {
    matches!(subtype, FILE | FILE_VARIANT)
}

/// What an incoming application message is to the upload-notice rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UploadRole {
    /// An upload notice.
    Notice,
    /// A file naming the server ID of the notice it replaces.
    File { subtype: i32, notice: u64 },
}

fn child<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
    name: &str,
) -> Option<roxmltree::Node<'a, 'input>> {
    crate::quotes::child(node, name)
}

fn text<'a>(node: roxmltree::Node<'a, '_>, name: &str) -> Option<&'a str> {
    child(node, name)?
        .text()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// The `<appmsg>` element of a message body, after a group sender prefix.
fn with_app<T>(body: &[u8], read: impl FnOnce(roxmltree::Node<'_, '_>) -> Option<T>) -> Option<T> {
    let text = std::str::from_utf8(body).ok()?.trim_start();
    let xml = if text.starts_with('<') {
        text
    } else {
        text.split_once(":\n")?.1
    };
    if xml.len() > 1024 * 1024 || xml.to_ascii_uppercase().contains("<!DOCTYPE") {
        return None;
    }
    let doc = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 20_000,
            ..Default::default()
        },
    )
    .ok()?;
    let root = doc.root_element();
    if root.tag_name().name() != "msg" {
        return None;
    }
    read(child(root, "appmsg")?)
}

/// The server ID a file names in `overwrite_newmsgid`. As in the official
/// parser, the value is read only on the ordinary attachment form, not when the
/// attachment has no `attachid` and comes from a third-party URL.
fn overwritten_notice(app: roxmltree::Node<'_, '_>) -> Option<u64> {
    let attach = child(app, "appattach")?;
    let third_party = text(attach, "attachid").is_none()
        && (text(attach, "tpurl").is_some() || text(attach, "tpthumburl").is_some());
    if third_party {
        return None;
    }
    text(attach, "overwrite_newmsgid")?
        .parse::<u64>()
        .ok()
        .filter(|id| *id != 0)
}

/// Whether a message body is an upload notice or a file naming its notice.
pub(crate) fn upload_role(body: &[u8]) -> Option<UploadRole> {
    // Most bodies are neither; skip parsing them.
    let notice_or_file = body.windows(b"<type>".len()).any(|part| part == b"<type>");
    if !notice_or_file {
        return None;
    }
    with_app(body, |app| {
        let subtype = text(app, "type")?.parse::<i32>().ok()?;
        if is_upload_notice(subtype) {
            Some(UploadRole::Notice)
        } else if is_upload_file(subtype) {
            Some(UploadRole::File {
                subtype,
                notice: overwritten_notice(app)?,
            })
        } else {
            None
        }
    })
}

/// The notice a file in a sync batch names, before the batch is applied. Only
/// bodies that mention `overwrite_newmsgid` are parsed.
pub(crate) fn named_notice(body: &[u8]) -> Option<u64> {
    let needle = b"overwrite_newmsgid";
    if !body.windows(needle.len()).any(|part| part == needle) {
        return None;
    }
    match upload_role(body)? {
        UploadRole::File { notice, .. } => Some(notice),
        UploadRole::Notice => None,
    }
}

/// The summary of an upload notice: the file's name and, from `totallen`, its size.
pub(crate) fn notice_summary(app: roxmltree::Node<'_, '_>) -> Option<crate::MessageSummary> {
    let filename = crate::links::text(app, "title", 16384)?;
    let size = child(app, "appattach")
        .and_then(|attach| text(attach, "totallen"))
        .and_then(|value| value.parse::<u64>().ok());
    Some(crate::MessageSummary::FileUpload {
        filename: Some(filename),
        size,
    })
}

/// A notice as the rule remembers it: account, chat, notice server ID and the
/// notice's sender, which must be the file's sender.
type Notice = (String, String, u64, String);

/// What the upload-notice rule remembers between sync commands, per account.
#[derive(Default)]
pub(crate) struct UploadNoticeMemory {
    /// Notices whose file was saved before them, or that a file already
    /// replaced or removed, oldest first. Such a notice is dropped whenever it
    /// arrives in this process, as the official client's sync layer also drops
    /// a message delivered again.
    handled: VecDeque<Notice>,
    /// For each replaced notice, the file's server ID and the Unix time until
    /// which a recall aimed at the notice is sent to the file. A recall names no
    /// sender, so the key leaves it out.
    redirects: BTreeMap<(String, String, u64), (u64, i64)>,
    /// The notices files name in the sync batch each account is applying, as
    /// `(chat, notice server ID, file sender)`.
    batches: BTreeMap<String, BTreeSet<(String, u64, String)>>,
}

fn key(account: &str, chat: &str, notice: u64, sender: &str) -> Notice {
    (
        account.to_owned(),
        chat.to_owned(),
        notice,
        sender.to_owned(),
    )
}

impl UploadNoticeMemory {
    /// Start applying a batch whose files name these notices.
    pub(crate) fn begin_batch(&mut self, account: &str, named: BTreeSet<(String, u64, String)>) {
        if named.is_empty() {
            self.batches.remove(account);
        } else {
            self.batches.insert(account.to_owned(), named);
        }
    }

    /// Finish applying the account's batch.
    pub(crate) fn end_batch(&mut self, account: &str) {
        self.batches.remove(account);
    }

    /// Whether a file from the notice's sender in the batch being applied names it.
    pub(crate) fn named_in_batch(
        &self,
        account: &str,
        chat: &str,
        notice: u64,
        sender: &str,
    ) -> bool {
        self.batches
            .get(account)
            .is_some_and(|named| named.contains(&(chat.to_owned(), notice, sender.to_owned())))
    }

    /// Remember a notice whose file from the same sender was saved, replaced
    /// it or removed it.
    pub(crate) fn remember_handled(
        &mut self,
        account: &str,
        chat: &str,
        notice: u64,
        sender: &str,
    ) {
        let entry = key(account, chat, notice, sender);
        if self.handled.contains(&entry) {
            return;
        }
        if self.handled.len() == HANDLED_LIMIT {
            self.handled.pop_front();
        }
        self.handled.push_back(entry);
    }

    /// Whether this notice from this sender was already handled by its file.
    pub(crate) fn is_handled(&self, account: &str, chat: &str, notice: u64, sender: &str) -> bool {
        self.handled.contains(&key(account, chat, notice, sender))
    }

    /// Send recalls aimed at a replaced notice to its file until `now` plus
    /// [`RECALL_REDIRECT_SECONDS`].
    pub(crate) fn remember_redirect(
        &mut self,
        account: &str,
        chat: &str,
        notice: u64,
        file: u64,
        now: i64,
    ) {
        self.redirects.retain(|_, (_, until)| *until >= now);
        self.redirects.insert(
            (account.to_owned(), chat.to_owned(), notice),
            (file, now.saturating_add(RECALL_REDIRECT_SECONDS)),
        );
    }

    /// The file a recall aimed at this notice is sent to, while that lasts.
    pub(crate) fn redirect(
        &mut self,
        account: &str,
        chat: &str,
        notice: u64,
        now: i64,
    ) -> Option<u64> {
        self.redirects.retain(|_, (_, until)| *until >= now);
        self.redirects
            .get(&(account.to_owned(), chat.to_owned(), notice))
            .map(|(file, _)| *file)
    }
}

#[cfg(test)]
#[path = "upload_notices_tests.rs"]
mod tests;
