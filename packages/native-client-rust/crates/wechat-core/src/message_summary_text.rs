//! Plain-text renderings of [`MessageSummary`]: the `body` fallback older clients read, the
//! chat-list text, and the bounded copy a chat's `lastMessage` carries.
use crate::{CallMedia, CallOutcome, ContactCardKind, MessageSummary, TransferStatus};

fn format_call_duration(seconds: u32) -> String {
    if seconds >= 3600 {
        format!(
            "{:02}:{:02}:{:02}",
            seconds / 3600,
            (seconds % 3600) / 60,
            seconds % 60
        )
    } else {
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    }
}

fn call_outcome_label(outcome: CallOutcome) -> &'static str {
    match outcome {
        CallOutcome::Connected => "Duration",
        CallOutcome::NotConnected => "Not connected",
        CallOutcome::Canceled => "Canceled",
        CallOutcome::CanceledByPeer => "Call canceled by other user",
        CallOutcome::Declined => "Declined",
        CallOutcome::DeclinedByPeer => "Call declined by other user",
        CallOutcome::Busy | CallOutcome::BusyPeer => "Line busy",
        CallOutcome::NotAnswered | CallOutcome::NotAnsweredByPeer => "Not answered",
        CallOutcome::AnsweredElsewhere => "Already answered on another device",
        CallOutcome::DeclinedElsewhere => "Declined on other device",
        CallOutcome::Ended => "Call ended",
        CallOutcome::UnsupportedByPeer => "User can't accept calls",
        CallOutcome::Unknown => "Call",
    }
}

fn call_body(
    media: CallMedia,
    display_text: Option<&str>,
    outcome: Option<CallOutcome>,
    duration_seconds: Option<u32>,
) -> String {
    let header = match media {
        CallMedia::Video => "[Video call]",
        CallMedia::Voice => "[Voice call]",
        CallMedia::Unknown => "[Call]",
    };
    if let Some(text) = display_text.filter(|s| !s.trim().is_empty()) {
        return format!("{header}\n{text}");
    }
    if let Some(outcome) = outcome {
        let label = call_outcome_label(outcome);
        if let Some(secs) = duration_seconds
            .filter(|s| *s > 0 && matches!(outcome, CallOutcome::Connected | CallOutcome::Ended))
        {
            return format!("{header}\n{label} {}", format_call_duration(secs));
        }
        if outcome != CallOutcome::Unknown {
            return format!("{header}\n{label}");
        }
    }
    if let Some(secs) = duration_seconds.filter(|s| *s > 0) {
        return format!("{header}\nDuration {}", format_call_duration(secs));
    }
    header.to_owned()
}

fn transfer_status_label(status: TransferStatus) -> &'static str {
    match status {
        TransferStatus::Pending | TransferStatus::PendingDelayed => "Pending",
        TransferStatus::Accepted | TransferStatus::AcceptedDelayed => "Accepted",
        TransferStatus::Rejected => "Refunded",
        TransferStatus::Expired => "Expired",
        TransferStatus::Unknown => "Transfer",
    }
}

fn bound_preview_text(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(240)
        .collect()
}

fn bound_opt_preview(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(bound_preview_text)
        .filter(|s| !s.is_empty())
}

impl MessageSummary {
    /// Returns a copy with all string fields stripped of control characters and
    /// bounded for inclusion on `/threads` pages (`lastMessage.summary`).
    pub(crate) fn bounded_for_thread_preview(&self) -> Self {
        match self {
            Self::ContactCard {
                card_kind,
                nickname,
                username,
                alias,
                organization,
                verified,
                cert_info,
                region,
                contact_id,
                is_self,
                avatar_available,
                recipient_ref: _,
            } => Self::ContactCard {
                card_kind: *card_kind,
                nickname: bound_opt_preview(nickname),
                username: bound_opt_preview(username),
                alias: bound_opt_preview(alias),
                organization: bound_opt_preview(organization),
                verified: *verified,
                cert_info: bound_opt_preview(cert_info),
                region: bound_opt_preview(region),
                contact_id: bound_opt_preview(contact_id),
                is_self: *is_self,
                avatar_available: *avatar_available,
                recipient_ref: None,
            },
            Self::Call {
                media,
                display_text,
                outcome,
                duration_seconds,
            } => Self::Call {
                media: *media,
                display_text: bound_opt_preview(display_text),
                outcome: *outcome,
                duration_seconds: *duration_seconds,
            },
            Self::Note { title, excerpt } => Self::Note {
                title: bound_opt_preview(title),
                excerpt: bound_opt_preview(excerpt),
            },
            Self::MiniProgram {
                title,
                description,
                app_name,
                is_profile_card,
                app_id: _,
                app_username: _,
                page_path: _,
                has_share_token: _,
            } => Self::MiniProgram {
                title: bound_opt_preview(title),
                description: bound_opt_preview(description),
                app_name: bound_opt_preview(app_name),
                is_profile_card: *is_profile_card,
                app_id: None,
                app_username: None,
                page_path: None,
                has_share_token: None,
            },
            Self::ChannelsLive {
                title,
                host_name,
                live_status,
            } => Self::ChannelsLive {
                title: bound_opt_preview(title),
                host_name: bound_opt_preview(host_name),
                live_status: *live_status,
            },
            Self::Transfer {
                status,
                amount_text,
                memo,
                is_group,
                payer_id,
                recipient_id,
            } => Self::Transfer {
                status: *status,
                amount_text: bound_opt_preview(amount_text),
                memo: bound_opt_preview(memo),
                is_group: *is_group,
                payer_id: bound_opt_preview(payer_id),
                recipient_id: bound_opt_preview(recipient_id),
            },
            Self::RedPacket {
                scene,
                status,
                greeting,
                description,
                recipient_id,
            } => Self::RedPacket {
                scene: *scene,
                status: *status,
                greeting: bound_opt_preview(greeting),
                description: bound_opt_preview(description),
                recipient_id: bound_opt_preview(recipient_id),
            },
            Self::SplitBill { title, involvement } => Self::SplitBill {
                title: bound_opt_preview(title),
                involvement: *involvement,
            },
            Self::LocationSharing { title } => Self::LocationSharing {
                title: bound_opt_preview(title),
            },
            Self::FileUpload { filename, size } => Self::FileUpload {
                filename: bound_opt_preview(filename),
                size: *size,
            },
            Self::GroupAnnouncement { text } => Self::GroupAnnouncement {
                text: bound_preview_text(text),
            },
            // A chat preview needs the note's title, not every entry.
            Self::GroupNote {
                note_id,
                title,
                format,
                extra,
                author_id,
                entries: _,
            } => Self::GroupNote {
                note_id: bound_preview_text(note_id),
                title: bound_opt_preview(title),
                format: bound_opt_preview(format),
                extra: bound_opt_preview(extra),
                author_id: bound_opt_preview(author_id),
                entries: Vec::new(),
            },
            Self::Pat {
                from_id,
                patted_id,
                targets_self,
                template,
                suffix,
            } => Self::Pat {
                from_id: from_id.clone(),
                patted_id: patted_id.clone(),
                targets_self: *targets_self,
                template: bound_preview_text(template),
                suffix: bound_opt_preview(suffix),
            },
        }
    }

    /// Readable plain-text fallback kept in `body` / `embeddedText` for older clients and scripts.
    pub(crate) fn fallback_body(&self) -> String {
        match self {
            Self::ContactCard {
                card_kind,
                nickname,
                username,
                ..
            } => {
                let name = nickname
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .or(username.as_deref())
                    .unwrap_or("Unknown");
                if *card_kind == ContactCardKind::Channels {
                    format!("[Channels contact card]\n{name}")
                } else {
                    format!("[Shared contact]\n{name}")
                }
            }
            Self::Call {
                media,
                display_text,
                outcome,
                duration_seconds,
            } => call_body(*media, display_text.as_deref(), *outcome, *duration_seconds),
            Self::Note { title, excerpt } => {
                let mut lines = vec!["[Note]".to_owned()];
                if let Some(title) = title.as_deref().filter(|s| !s.trim().is_empty()) {
                    lines.push(title.to_owned());
                }
                if let Some(excerpt) = excerpt
                    .as_deref()
                    .filter(|s| !s.trim().is_empty() && Some(*s) != title.as_deref())
                {
                    lines.push(excerpt.to_owned());
                }
                lines.join("\n")
            }
            Self::MiniProgram {
                title,
                description,
                app_name,
                ..
            } => {
                let mut lines = vec!["[Mini Program]".to_owned()];
                if let Some(app_name) = app_name.as_deref().filter(|s| !s.trim().is_empty()) {
                    lines.push(app_name.to_owned());
                }
                if let Some(title) = title
                    .as_deref()
                    .filter(|s| !s.trim().is_empty() && Some(*s) != app_name.as_deref())
                {
                    lines.push(title.to_owned());
                }
                if let Some(desc) = description.as_deref().filter(|s| {
                    !s.trim().is_empty()
                        && Some(*s) != title.as_deref()
                        && Some(*s) != app_name.as_deref()
                }) {
                    lines.push(desc.to_owned());
                }
                lines.join("\n")
            }
            Self::ChannelsLive {
                title, host_name, ..
            } => {
                let mut lines = vec!["[Channels Live]".to_owned()];
                if let Some(host) = host_name.as_deref().filter(|s| !s.trim().is_empty()) {
                    lines.push(host.to_owned());
                }
                if let Some(title) = title
                    .as_deref()
                    .filter(|s| !s.trim().is_empty() && Some(*s) != host_name.as_deref())
                {
                    lines.push(title.to_owned());
                }
                lines.join("\n")
            }
            Self::Transfer {
                status,
                amount_text,
                memo,
                ..
            } => {
                let mut lines = vec!["[Transfer]".to_owned()];
                let mut detail = Vec::new();
                if let Some(amount) = amount_text.as_deref().filter(|s| !s.trim().is_empty()) {
                    detail.push(amount.to_owned());
                }
                if *status != TransferStatus::Unknown {
                    detail.push(transfer_status_label(*status).to_owned());
                }
                if !detail.is_empty() {
                    lines.push(detail.join(" · "));
                }
                if let Some(memo) = memo.as_deref().filter(|s| !s.trim().is_empty()) {
                    lines.push(memo.to_owned());
                }
                lines.join("\n")
            }
            Self::RedPacket { greeting, .. } => match greeting.as_deref() {
                Some(text) if !text.trim().is_empty() => format!("[Red Packet]\n{text}"),
                _ => "[Red Packet]".to_owned(),
            },
            Self::SplitBill { title, .. } => match title.as_deref() {
                Some(text) if !text.trim().is_empty() => format!("[Split Bill]\n{text}"),
                _ => "[Split Bill]".to_owned(),
            },
            Self::LocationSharing { title } => match title.as_deref() {
                Some(text) if !text.trim().is_empty() => {
                    format!("[Location sharing notice]\n{text}")
                }
                _ => "[Location sharing notice]".to_owned(),
            },
            Self::FileUpload { filename, .. } => match filename.as_deref() {
                Some(text) if !text.trim().is_empty() => format!("[File uploading] {text}"),
                _ => "[File uploading]".to_owned(),
            },
            Self::GroupAnnouncement { text } => format!("[Group announcement]\n{text}"),
            Self::GroupNote {
                title,
                format,
                extra,
                entries,
                ..
            } => crate::group_notes::render(
                title.as_deref().unwrap_or_default(),
                format.as_deref(),
                entries.iter().map(|entry| entry.text.as_str()),
                extra.as_deref(),
            ),
            Self::Pat { template, .. } => crate::pats::render(template, str::to_owned),
        }
    }

    /// Concise English fallback for `lastMessage.text` in thread summaries.
    pub(crate) fn fallback_thread_text(&self) -> String {
        match self {
            Self::ContactCard {
                card_kind: ContactCardKind::Channels,
                ..
            } => "Channels contact card".to_owned(),
            Self::ContactCard { .. } => "Shared contact".to_owned(),
            Self::Call { media, .. } => match media {
                CallMedia::Video => "Video call".to_owned(),
                CallMedia::Voice => "Voice call".to_owned(),
                CallMedia::Unknown => "Call".to_owned(),
            },
            Self::Note { title, .. } => match title.as_deref() {
                Some(text) if !text.trim().is_empty() => format!("[Note] {text}"),
                _ => "Note".to_owned(),
            },
            Self::MiniProgram {
                title, app_name, ..
            } => match title.as_deref().or(app_name.as_deref()) {
                Some(text) if !text.trim().is_empty() => format!("[Mini Program] {text}"),
                _ => "Mini Program".to_owned(),
            },
            Self::ChannelsLive {
                title, host_name, ..
            } => match title.as_deref().or(host_name.as_deref()) {
                Some(text) if !text.trim().is_empty() => format!("[Channels Live] {text}"),
                _ => "Channels Live".to_owned(),
            },
            Self::Transfer {
                status,
                amount_text,
                ..
            } => {
                let mut parts = Vec::new();
                if let Some(amount) = amount_text.as_deref().filter(|s| !s.trim().is_empty()) {
                    parts.push(amount);
                }
                if *status != TransferStatus::Unknown {
                    parts.push(transfer_status_label(*status));
                }
                if parts.is_empty() {
                    "Transfer".to_owned()
                } else {
                    format!("[Transfer] {}", parts.join(" · "))
                }
            }
            Self::RedPacket { greeting, .. } => match greeting.as_deref() {
                Some(text) if !text.trim().is_empty() => format!("[Red Packet] {text}"),
                _ => "Red Packet".to_owned(),
            },
            Self::SplitBill { title, .. } => match title.as_deref() {
                Some(text) if !text.trim().is_empty() => format!("[Split Bill] {text}"),
                _ => "Split Bill".to_owned(),
            },
            Self::LocationSharing { title } => match title.as_deref() {
                Some(text) if !text.trim().is_empty() => {
                    format!("[Location sharing notice] {text}")
                }
                _ => "Location sharing notice".to_owned(),
            },
            // The official client previews a notice like the file it becomes.
            Self::FileUpload { filename, .. } => match filename.as_deref() {
                Some(text) if !text.trim().is_empty() => format!("[File] {text}"),
                _ => "File".to_owned(),
            },
            Self::GroupAnnouncement { text } => format!("[Group announcement] {text}"),
            Self::GroupNote { title, .. } => match title.as_deref() {
                Some(text) if !text.trim().is_empty() => format!("[Group Note] {text}"),
                _ => "Group Note".to_owned(),
            },
            Self::Pat { template, .. } => crate::pats::render(template, str::to_owned),
        }
    }
}
