//! `wx contacts labels`: the account's contact labels (tags).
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
}

pub(crate) async fn labels(r: &Remote, command: ContactLabelCommand) -> Result<Value> {
    match command {
        ContactLabelCommand::List => r.get(&r.path("contact-labels")?).await,
        ContactLabelCommand::Refresh { detach, wait } => {
            let op = r
                .post(&r.path("contact-labels/refresh")?, json!({}))
                .await?;
            wait_operation(r, op, if detach { 0 } else { wait }).await
        }
    }
}
