//! `wx contacts labels`: the account's contact labels (tags).
use super::*;

#[derive(Subcommand)]
pub(crate) enum ContactLabelCommand {
    /// List the account's contact labels saved in the profile.
    List {
        /// Fetch the labels from WeChat first. Labels changed on another device
        /// show up only after a refresh.
        #[arg(long)]
        refresh: bool,
        /// Seconds to wait for the refresh; the work keeps running after the wait ends.
        #[arg(long, default_value_t = 30, requires = "refresh")]
        wait: u64,
    },
}

pub(crate) async fn labels(r: &Remote, command: ContactLabelCommand) -> Result<Value> {
    match command {
        ContactLabelCommand::List { refresh, wait } => {
            if refresh {
                let op = r
                    .post(&r.path("contact-labels/refresh")?, json!({}))
                    .await?;
                let op = wait_operation(r, op, wait).await?;
                if op["state"] != "succeeded" {
                    // Failed, or still running when the wait ended: show the operation.
                    return Ok(op);
                }
            }
            r.get(&r.path("contact-labels")?).await
        }
    }
}
