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
        #[command(flatten)]
        options: LabelWaitOptions,
    },
    /// Create a label, or return the label that already has the name. The result's `label`
    /// carries its ID. Running it again is safe.
    Create {
        /// Label name: not blank, at most 36 UTF-16 units and none of `、，；,;`.
        name: String,
        #[command(flatten)]
        options: LabelWaitOptions,
    },
    /// Rename a label. It can't take the name of another label.
    Rename {
        /// Label ID from `wx contacts labels list`.
        id: u32,
        /// New name, under the same rules as `create`.
        name: String,
        #[command(flatten)]
        options: LabelWaitOptions,
    },
    /// Delete a label. It no longer shows on any contact that had it. A label that is already
    /// gone is reported as `contact_label_not_found`.
    Delete {
        /// Label ID from `wx contacts labels list`.
        id: u32,
        #[command(flatten)]
        options: LabelWaitOptions,
    },
}

/// How long a label command waits for its operation. Label edits take no idempotency key: each
/// run is its own operation.
#[derive(Args, Clone, Copy)]
pub(crate) struct LabelWaitOptions {
    /// Return as soon as the work is queued instead of waiting for it.
    #[arg(long)]
    detach: bool,
    /// Seconds to wait for completion; the work keeps running after the wait ends.
    #[arg(long, default_value_t = 30, conflicts_with = "detach")]
    wait: u64,
}

impl LabelWaitOptions {
    fn seconds(self) -> u64 {
        if self.detach {
            0
        } else {
            self.wait
        }
    }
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

pub(crate) async fn labels(r: &Remote, command: ContactLabelCommand) -> Result<Value> {
    let (method, path, body, options) = match command {
        ContactLabelCommand::List => return r.get(&r.path("contact-labels")?).await,
        ContactLabelCommand::Refresh { options } => {
            let op = r
                .post(&r.path("contact-labels/refresh")?, json!({}))
                .await?;
            return wait_operation(r, op, options.seconds()).await;
        }
        ContactLabelCommand::Create { name, options } => (
            reqwest::Method::POST,
            "contact-labels".to_owned(),
            Some(json!({"name":name})),
            options,
        ),
        ContactLabelCommand::Rename { id, name, options } => (
            reqwest::Method::PATCH,
            format!("contact-labels/{id}"),
            Some(json!({"name":name})),
            options,
        ),
        ContactLabelCommand::Delete { id, options } => (
            reqwest::Method::DELETE,
            format!("contact-labels/{id}"),
            None,
            options,
        ),
    };
    let op = r.request(method, &r.path(&path)?, body, None).await?;
    wait_operation_checked(r, op, options.seconds(), |op| {
        if op["accountId"].as_str() != Some(r.account()?)
            || op["kind"] != "contact_mutation"
            || op["id"].as_str().is_none_or(str::is_empty)
        {
            bail!("contact label operation identity unverified");
        }
        Ok(())
    })
    .await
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
    fn label_commands_parse_with_wait_options_and_no_key() {
        assert!(parse(&["labels", "create", "Work", "--detach"]).is_ok());
        assert!(parse(&["labels", "create", "Work", "--idempotency-key", "k"]).is_err());
        assert!(parse(&["labels", "delete", "7", "--idempotency-key", "k"]).is_err());
        assert!(parse(&["labels", "refresh", "--wait", "5"]).is_ok());
        assert!(parse(&["labels", "create", "Work", "--detach", "--wait", "5"]).is_err());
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
