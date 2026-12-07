//! `wx contacts labels`: the account's contact labels (tags), and the label
//! options of `wx contacts set`.
use super::*;

#[derive(Subcommand)]
pub(crate) enum ContactLabelCommand {
    /// List the account's contact labels saved in the profile, without asking WeChat.
    List,
    /// Fetch the account's contact labels from WeChat and save them. Labels renamed or
    /// deleted on another device show up only after a refresh.
    Refresh {
        /// Return as soon as the work is queued instead of waiting for it.
        #[arg(long)]
        detach: bool,
        /// Seconds to wait for completion; the work keeps running after the wait ends.
        #[arg(long, default_value_t = 30, conflicts_with = "detach")]
        wait: u64,
    },
    /// Create a label. The result's `label` carries the new label's ID.
    Create {
        /// Label name: not blank, at most 36 UTF-16 units, none of `、，；,;`, and
        /// not the name of another label.
        name: String,
        #[command(flatten)]
        options: MutationOptions,
    },
    /// Rename a label.
    Rename {
        /// Label ID from `wx contacts labels list`.
        id: u32,
        /// New name, under the same rules as `create`.
        name: String,
        #[command(flatten)]
        options: MutationOptions,
    },
    /// Delete a label. WeChat removes it from every contact that has it.
    Delete {
        /// Label ID from `wx contacts labels list`.
        id: u32,
        #[command(flatten)]
        options: MutationOptions,
    },
}

/// The label part of `wx contacts set`.
#[derive(Args, Clone, Default)]
pub(crate) struct ContactLabelOptions {
    /// Replace this contact's labels with these label IDs, comma-separated (from `wx contacts
    /// labels list`). Change privacy or the remark in a separate command.
    #[arg(long, value_delimiter = ',', num_args = 1, conflicts_with_all = ["clear_labels", "remark", "clear_remark", "chats_only", "hide_my_posts", "hide_their_posts"])]
    labels: Option<Vec<u32>>,
    /// Remove all labels from this contact.
    #[arg(long, conflicts_with_all = ["remark", "clear_remark", "chats_only", "hide_my_posts", "hide_their_posts"])]
    clear_labels: bool,
}

impl ContactLabelOptions {
    /// The caller's input: `{"labelIds": [...]}`, empty to clear; `None` when not given.
    pub(crate) fn input(self) -> Option<Value> {
        if self.clear_labels {
            return Some(json!({"labelIds":[]}));
        }
        self.labels.map(|ids| json!({"labelIds":ids}))
    }
}

pub(crate) async fn labels(
    r: &Remote,
    config: &settings::File,
    command: ContactLabelCommand,
) -> Result<Value> {
    let (method, path, body, options) = match command {
        ContactLabelCommand::List => return r.get(&r.path("contact-labels")?).await,
        ContactLabelCommand::Refresh { detach, wait } => {
            let op = r
                .post(&r.path("contact-labels/refresh")?, json!({}))
                .await?;
            return wait_operation(r, op, if detach { 0 } else { wait }).await;
        }
        ContactLabelCommand::Create { name, options } => (
            reqwest::Method::POST,
            "contact-labels".to_owned(),
            json!({"name":name}),
            options,
        ),
        ContactLabelCommand::Rename { id, name, options } => (
            reqwest::Method::PATCH,
            format!("contact-labels/{id}"),
            json!({"name":name}),
            options,
        ),
        ContactLabelCommand::Delete { id, options } => (
            reqwest::Method::DELETE,
            format!("contact-labels/{id}"),
            json!({}),
            options,
        ),
    };
    client_actions::mutation(r, config, method, &path, body, options).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn parse(args: &[&str]) -> std::result::Result<ContactCommand, clap::Error> {
        let mut argv = vec!["wx", "contacts"];
        argv.extend_from_slice(args);
        match Cli::try_parse_from(argv)?.command {
            Command::Contacts {
                command: Some(command),
                ..
            } => Ok(command),
            _ => panic!("contacts command expected"),
        }
    }

    #[test]
    fn label_commands_parse_with_the_usual_mutation_options() {
        assert!(parse(&[
            "labels",
            "create",
            "Work",
            "--idempotency-key",
            "k",
            "--detach"
        ])
        .is_ok());
        assert!(parse(&["labels", "rename", "7", "Office", "--wait", "60"]).is_ok());
        assert!(parse(&["labels", "delete", "7"]).is_ok());
        assert!(parse(&["labels", "delete", "seven"]).is_err());
        assert!(parse(&["labels", "create"]).is_err());
    }

    #[test]
    fn set_takes_a_label_list_or_clears_it_but_not_with_other_changes() {
        let labels = |args: &[&str]| match parse(args).unwrap() {
            ContactCommand::Set { labels, .. } => labels.input(),
            _ => panic!("set expected"),
        };
        assert_eq!(
            labels(&["set", "peer", "--labels", "7,9"]),
            Some(json!({"labelIds":[7,9]}))
        );
        assert_eq!(
            labels(&["set", "peer", "--clear-labels"]),
            Some(json!({"labelIds":[]}))
        );
        assert!(parse(&["set", "peer", "--labels", "7", "--clear-labels"]).is_err());
        assert!(parse(&["set", "peer", "--labels", "7", "--remark", "Mei"]).is_err());
        assert!(parse(&["set", "peer", "--clear-labels", "--chats-only", "true"]).is_err());
        assert!(parse(&["set", "peer", "--labels", "x"]).is_err());
    }
}
