//! `wx me status`: view, set, clear, and list icons for the logged-in
//! account's 24-hour personal text status.
use super::*;
use wechat_core::{
    OwnTextStatus, OwnTextStatusClearResult, OwnTextStatusView, SetOwnTextStatusInput,
    TextStatusIconCatalog, TextStatusVisibility,
};

/// Subcommands under `wx me status`.
#[derive(Subcommand)]
pub(crate) enum MeStatusCommand {
    /// Show the account's currently active 24-hour status and who can see it.
    Get,
    /// Publish or replace the account's 24-hour status with explicit visibility.
    Set(MeStatusSetArgs),
    /// End the currently active 24-hour status (no-op when none is active).
    Clear,
    /// List active status icons grouped by category from WeChat.
    Icons,
}

/// Parameters for `wx me status set`.
#[derive(clap::Args, Default)]
pub(crate) struct MeStatusSetArgs {
    /// Optional status text (up to 2000 half-width units; omit for an icon-only status).
    #[arg(value_name = "TEXT")]
    text: Option<String>,
    /// Active status icon ID from `wx me status icons` (for example `1011` or `userdefine`).
    #[arg(long, value_name = "ID")]
    icon: String,
    /// Display label for the icon (required when `--icon userdefine`).
    #[arg(long, value_name = "LABEL")]
    icon_label: Option<String>,
    /// Show the status to all contacts allowed by your privacy settings.
    #[arg(long, conflicts_with_all = ["only_me", "visible_to", "visible_to_label", "hidden_from", "hidden_from_label"])]
    everyone: bool,
    /// Show the status only to you.
    #[arg(long, conflicts_with_all = ["everyone", "visible_to", "visible_to_label", "hidden_from", "hidden_from_label"])]
    only_me: bool,
    /// Show the status only to this contact WeChat ID; repeat for more contacts.
    #[arg(long, value_name = "WXID", conflicts_with_all = ["hidden_from", "hidden_from_label"])]
    visible_to: Vec<String>,
    /// Show the status only to contacts with this label ID (from `wx contacts labels list`); repeat for more labels.
    #[arg(long, value_name = "ID", conflicts_with_all = ["hidden_from", "hidden_from_label"])]
    visible_to_label: Vec<u32>,
    /// Hide the status from this contact WeChat ID; repeat for more contacts.
    #[arg(long, value_name = "WXID")]
    hidden_from: Vec<String>,
    /// Hide the status from contacts with this label ID (from `wx contacts labels list`); repeat for more labels.
    #[arg(long, value_name = "ID")]
    hidden_from_label: Vec<u32>,
    /// Reuse this key when retrying so the daemon publishes the status only once.
    #[arg(long, value_name = "KEY")]
    idempotency_key: Option<String>,
}

fn build_set_input(args: MeStatusSetArgs) -> Result<(SetOwnTextStatusInput, Option<String>)> {
    let visibility = if args.everyone {
        TextStatusVisibility::Everyone
    } else if args.only_me {
        TextStatusVisibility::OnlyMe
    } else if !args.visible_to.is_empty() || !args.visible_to_label.is_empty() {
        TextStatusVisibility::VisibleTo {
            users: args.visible_to,
            label_ids: args.visible_to_label,
        }
    } else if !args.hidden_from.is_empty() || !args.hidden_from_label.is_empty() {
        TextStatusVisibility::HiddenFrom {
            users: args.hidden_from,
            label_ids: args.hidden_from_label,
        }
    } else {
        bail!(
            "choose who can see this status: --everyone, --only-me, \
             --visible-to/--visible-to-label, or --hidden-from/--hidden-from-label"
        );
    };
    let input = SetOwnTextStatusInput {
        icon_id: args.icon,
        icon_label: args.icon_label,
        text: args.text.unwrap_or_default(),
        visibility,
    };
    Ok((input, args.idempotency_key))
}

fn format_audience_list(users: &[String], label_ids: &[u32]) -> String {
    let mut parts = Vec::new();
    if !users.is_empty() {
        parts.push(format!("contacts: {}", users.join(", ")));
    }
    if !label_ids.is_empty() {
        let labels: Vec<String> = label_ids.iter().map(u32::to_string).collect();
        parts.push(format!("labels: {}", labels.join(", ")));
    }
    if parts.is_empty() {
        "none".into()
    } else {
        parts.join("; ")
    }
}

pub(crate) fn describe_visibility(visibility: &TextStatusVisibility) -> String {
    match visibility {
        TextStatusVisibility::Everyone => {
            "Everyone (all contacts allowed by your privacy settings)".into()
        }
        TextStatusVisibility::OnlyMe => "Only me".into(),
        TextStatusVisibility::VisibleTo { users, label_ids } => {
            format!("Only {}", format_audience_list(users, label_ids))
        }
        TextStatusVisibility::HiddenFrom { users, label_ids } => {
            format!("Everyone except {}", format_audience_list(users, label_ids))
        }
    }
}

fn format_status_lines(status: &OwnTextStatus, idempotency_key: Option<&str>) -> String {
    let mut out = String::new();
    if status.icon_label.is_empty() || status.icon_label == status.icon_id {
        out.push_str(&format!("Status: {}\n", status.icon_id));
    } else {
        out.push_str(&format!(
            "Status: {} ({})\n",
            status.icon_label, status.icon_id
        ));
    }
    if status.text.is_empty() {
        out.push_str("Text: (none)\n");
    } else {
        out.push_str(&format!("Text: {}\n", status.text));
    }
    out.push_str(&format!(
        "Visible to: {}\n",
        describe_visibility(&status.visibility)
    ));
    out.push_str(&format!("Created: {}\n", status.created_at));
    out.push_str(&format!("Expires: {}\n", status.expires_at));
    out.push_str(&format!("Status ID: {}\n", status.status_id));
    if let Some(key) = idempotency_key {
        out.push_str(&format!("Idempotency key: {key}\n"));
    }
    out
}

fn format_icons_text(catalog: &TextStatusIconCatalog) -> String {
    if catalog.groups.is_empty() {
        return "No active status icons found.\n".into();
    }
    let mut out = String::new();
    for (idx, group) in catalog.groups.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        out.push_str(&format!("{}\n", group.name));
        for icon in &group.icons {
            if icon.custom_label_allowed {
                out.push_str(&format!(
                    "  {:<12} {} (custom label)\n",
                    icon.id, icon.label
                ));
            } else {
                out.push_str(&format!("  {:<12} {}\n", icon.id, icon.label));
            }
        }
    }
    out
}

pub(crate) async fn run(
    r: &Remote,
    command: Option<MeStatusCommand>,
    output: Output,
) -> Result<()> {
    let command = command.unwrap_or(MeStatusCommand::Get);
    match command {
        MeStatusCommand::Get => {
            let value = r.get(&r.path("profile/status")?).await?;
            if output.is_json() {
                return output.print(&value);
            }
            outcome::record(&value);
            let view: OwnTextStatusView = serde_json::from_value(value)?;
            match view.status {
                Some(status) => print!("{}", format_status_lines(&status, None)),
                None => println!("No active status."),
            }
            Ok(())
        }
        MeStatusCommand::Set(args) => {
            let (input, provided_key) = build_set_input(args)?;
            let key = provided_key.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            let body = serde_json::to_value(&input)?;
            let value = r
                .request(
                    reqwest::Method::PUT,
                    &r.path("profile/status")?,
                    Some(body),
                    Some(&key),
                )
                .await?;
            if output.is_json() {
                return output.print(&value);
            }
            outcome::record(&value);
            let status: OwnTextStatus = serde_json::from_value(value)?;
            print!("{}", format_status_lines(&status, Some(&key)));
            Ok(())
        }
        MeStatusCommand::Clear => {
            let value = r
                .request(
                    reqwest::Method::DELETE,
                    &r.path("profile/status")?,
                    None,
                    None,
                )
                .await?;
            if output.is_json() {
                return output.print(&value);
            }
            outcome::record(&value);
            let result: OwnTextStatusClearResult = serde_json::from_value(value)?;
            if result.cleared {
                let id = result.cleared_status_id.as_deref().unwrap_or("unknown");
                println!("Status cleared ({id}).");
            } else {
                println!("No active status to clear.");
            }
            Ok(())
        }
        MeStatusCommand::Icons => {
            let value = r.get(&r.path("profile/status/icons")?).await?;
            if output.is_json() {
                return output.print(&value);
            }
            outcome::record(&value);
            let catalog: TextStatusIconCatalog = serde_json::from_value(value)?;
            print!("{}", format_icons_text(&catalog));
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_me_status_commands_and_requires_explicit_visibility() {
        assert!(Cli::try_parse_from(["wx", "me", "status", "get"]).is_ok());
        assert!(Cli::try_parse_from(["wx", "me", "status", "clear"]).is_ok());
        assert!(Cli::try_parse_from(["wx", "me", "status", "icons"]).is_ok());

        // Conflicting visibility flags are rejected by clap.
        assert!(Cli::try_parse_from([
            "wx",
            "me",
            "status",
            "set",
            "--icon",
            "1011",
            "--everyone",
            "--only-me",
        ])
        .is_err());

        // Missing visibility fails explicitly instead of defaulting to everyone.
        let missing = MeStatusSetArgs {
            icon: "1011".into(),
            text: Some("test".into()),
            ..Default::default()
        };
        assert!(build_set_input(missing).is_err());

        // Visible-to builds exact audience payload.
        let (input, key) = build_set_input(MeStatusSetArgs {
            icon: "1011".into(),
            text: Some("working".into()),
            visible_to: vec!["wxid_peer1".into()],
            visible_to_label: vec![7],
            idempotency_key: Some("k-1".into()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(key.as_deref(), Some("k-1"));
        assert_eq!(
            input.visibility,
            TextStatusVisibility::VisibleTo {
                users: vec!["wxid_peer1".into()],
                label_ids: vec![7],
            }
        );

        // Formatted output always states who can see the status.
        let rendered = format_status_lines(
            &OwnTextStatus {
                status_id: "v2_1".into(),
                icon_id: "1011".into(),
                icon_label: "Coffee".into(),
                text: "test".into(),
                visibility: input.visibility,
                created_at: "2026-12-25T04:18:14Z".into(),
                expires_at: "2026-12-26T04:18:14Z".into(),
            },
            Some("k-1"),
        );
        assert!(rendered.contains("Visible to: Only contacts: wxid_peer1; labels: 7\n"));
        assert!(rendered.contains("Status: Coffee (1011)\n"));
        assert!(rendered.contains("Idempotency key: k-1\n"));
        assert_eq!(
            describe_visibility(&TextStatusVisibility::OnlyMe),
            "Only me"
        );
        assert!(describe_visibility(&TextStatusVisibility::Everyone).starts_with("Everyone"));
        assert_eq!(
            describe_visibility(&TextStatusVisibility::HiddenFrom {
                users: vec!["wxid_a".into()],
                label_ids: vec![],
            }),
            "Everyone except contacts: wxid_a"
        );
    }
}
