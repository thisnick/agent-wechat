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
    let adding = method == Method::POST;
    let answer = async {
        let response = r
            .response_with_timeout(method, &r.path(&path)?, body, None, REMINDER_TIMEOUT)
            .await?;
        bounded_bytes(response, 4 * 1024 * 1024).await
    };
    let answer = answer.await.map_err(|error| match adding {
        true => add_error(error),
        false => error,
    })?;
    Ok(serde_json::from_slice(&answer)?)
}

/// `add` sets another reminder each time, so when the daemon was reached but
/// its answer wasn't, the command must not call another try safe. A server
/// error without the daemon's own code comes from a proxy that gave up waiting.
fn add_error(error: anyhow::Error) -> anyhow::Error {
    let unanswered = error
        .chain()
        .filter_map(|cause| cause.downcast_ref::<reqwest::Error>())
        .any(|cause| !cause.is_connect() && !cause.is_builder());
    let described = crate::outcome::describe(&error);
    let from_proxy = (described.exit, described.code.as_str()) == (3, "request_failed");
    if !unanswered && !from_proxy {
        return error;
    }
    crate::outcome::failure_with_next(
        8,
        "reminder_uncertain",
        format!("the reminder may have been set: {error:#}"),
        false,
        vec!["wx messages reminders list".into()],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_add_without_an_answer_is_not_called_retryable() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let post = || reqwest::Client::new().post(&url).body("{}").send();
        // The connection is accepted and closed without an answer.
        let (error, _) = tokio::join!(post(), async { drop(listener.accept().await) });
        let described = crate::outcome::describe(&add_error(error.unwrap_err().into()));
        assert_eq!((described.exit, described.retryable), (8, false));
        assert_eq!(described.code, "reminder_uncertain");
        assert_eq!(described.next, ["wx messages reminders list"]);
        // A proxy gave up on the daemon and answered with a page of its own.
        let gave_up = reqwest::StatusCode::GATEWAY_TIMEOUT;
        let proxied = crate::outcome::daemon_failure(gave_up, &Value::Null);
        let described = crate::outcome::describe(&add_error(proxied));
        assert_eq!((described.exit, described.retryable), (8, false));
        // Nothing listens, so nothing was sent.
        drop(listener);
        let refused = add_error(post().await.unwrap_err().into());
        assert!(crate::outcome::describe(&refused).retryable);
    }

    #[test]
    fn a_reminder_time_needs_its_time_zone() {
        assert!(time("2026-12-24T09:00:00+08:00").is_ok());
        assert!(time("2026-12-24T01:00:00Z").is_ok());
        for bad in ["2026-12-24T09:00:00", "2026-12-24", "tomorrow", ""] {
            assert!(time(bad).is_err(), "{bad}");
        }
    }
}
