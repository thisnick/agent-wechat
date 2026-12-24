//! `wx messages reminders`: WeChat's own reminders about messages.
use super::*;

/// The daemon asks WeChat once.
const REMINDER_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Subcommand)]
pub(crate) enum ReminderCommand {
    /// Set a reminder for a message. Each run sets another one.
    Add {
        /// Message ID from wx messages list (the id field).
        id: String,
        /// When to remind, more than five minutes ahead, with its time zone, such as 2026-12-24T09:00:00+08:00.
        #[arg(long, value_name = "TIME", value_parser = time)]
        at: String,
    },
    /// List the reminders that haven't fired yet, soonest first, including those set on a phone.
    List,
    /// Remove one reminder.
    Remove {
        /// Reminder ID from wx messages reminders list.
        id: String,
    },
}

fn time(value: &str) -> Result<String, String> {
    chrono::DateTime::parse_from_rfc3339(value)
        .map(|_| value.to_owned())
        .map_err(|_| "expected a time with its time zone, such as 2026-12-24T09:00:00+08:00".into())
}

pub(crate) async fn run(r: &Remote, command: ReminderCommand) -> Result<Value> {
    use reqwest::Method;
    let (method, path, body) = match command {
        ReminderCommand::List => (Method::GET, "message-reminders".to_owned(), None),
        ReminderCommand::Add { id, at } => {
            let request = wechat_core::MessageReminderRequest {
                message_id: id,
                remind_at: at,
            };
            let body = Some(serde_json::to_value(request)?);
            (Method::POST, "message-reminders".to_owned(), body)
        }
        ReminderCommand::Remove { id } => {
            let path = format!("message-reminders/{}", encode(&id));
            (Method::DELETE, path, None)
        }
    };
    let response = r
        .response_with_timeout(method, &r.path(&path)?, body, None, REMINDER_TIMEOUT)
        .await?;
    Ok(serde_json::from_slice(
        &bounded_bytes(response, 4 * 1024 * 1024).await?,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reminder_time_needs_its_time_zone() {
        assert!(time("2026-12-24T09:00:00+08:00").is_ok());
        assert!(time("2026-12-24T01:00:00Z").is_ok());
        for bad in ["2026-12-24T09:00:00", "2026-12-24", "tomorrow", ""] {
            assert!(time(bad).is_err(), "{bad}");
        }
    }
}
