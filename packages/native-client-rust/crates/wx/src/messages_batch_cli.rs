//! `wx messages batch`: read 1 to 100 saved messages in one request.
use super::*;

/// Most messages one batch read accepts, as in the daemon.
const BATCH_MAX: usize = 100;

#[derive(Args)]
pub(crate) struct MessageBatchArgs {
    /// Message IDs from wx messages list --json (the id field). Give 1 to 100 of them.
    #[arg(required = true, num_args = 1..=BATCH_MAX, value_name = "ID")]
    ids: Vec<String>,
}

fn checked_batch(value: Value, account: &str) -> Result<Value> {
    if !value["items"].is_array() || !value["missingIds"].is_array() {
        bail!("daemon returned an invalid batch message response");
    }
    for message in value["items"].as_array().into_iter().flatten() {
        if message["accountId"].as_str() != Some(account) || message["id"].as_str().is_none() {
            bail!("daemon returned a batch message from another account or without an ID");
        }
    }
    Ok(value)
}

pub(crate) async fn run(r: &Remote, args: MessageBatchArgs, output: Output) -> Result<()> {
    if args.ids.is_empty() || args.ids.len() > BATCH_MAX {
        bail!("give between 1 and {BATCH_MAX} message IDs");
    }
    let batch = r
        .post(
            &r.path("messages/batch")?,
            json!({ "messageIds": args.ids }),
        )
        .await?;
    let batch = checked_batch(batch, r.account()?)?;
    if !output.is_json() {
        let missing = batch["missingIds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>();
        if !missing.is_empty() {
            eprintln!(
                "Not found locally ({}): {}",
                missing.len(),
                missing.join(", ")
            );
        }
    }
    output.messages(&batch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{extract::State, routing::post, Json, Router};
    use clap::FromArgMatches;
    use std::sync::{Arc, Mutex};

    fn parse(ids: &[&str]) -> Result<MessageCommand> {
        let mut argv = vec!["wx", "messages", "batch"];
        argv.extend_from_slice(ids);
        let matches = crate::cli_help::command().try_get_matches_from(argv)?;
        let cli = Cli::from_arg_matches(&matches)?;
        match cli.command {
            crate::Command::Messages { command } => Ok(command),
            _ => bail!("expected messages command"),
        }
    }

    #[test]
    fn batch_accepts_one_to_one_hundred_ids_and_rejects_zero_or_more() {
        let one = parse(&["m1"]).unwrap();
        match one {
            MessageCommand::Batch(args) => assert_eq!(args.ids, vec!["m1"]),
            _ => panic!("expected batch"),
        }
        let hundred: Vec<String> = (0..BATCH_MAX).map(|i| format!("m{i}")).collect();
        let refs: Vec<&str> = hundred.iter().map(String::as_str).collect();
        match parse(&refs).unwrap() {
            MessageCommand::Batch(args) => assert_eq!(args.ids.len(), BATCH_MAX),
            _ => panic!("expected batch"),
        }
        assert!(parse(&[]).is_err());
        let hundred_one: Vec<String> = (0..BATCH_MAX + 1).map(|i| format!("m{i}")).collect();
        let refs: Vec<&str> = hundred_one.iter().map(String::as_str).collect();
        assert!(parse(&refs).is_err());
    }

    #[tokio::test]
    async fn batch_posts_once_with_json_body_and_checks_account_identity() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let state_seen = seen.clone();
        let app = Router::new()
            .route(
                "/v1/accounts/one/messages/batch",
                post(move |State(()): State<()>, Json(body): Json<Value>| {
                    let seen = state_seen.clone();
                    async move {
                        seen.lock().unwrap().push(body);
                        Json(json!({
                            "items": [{ "id": "m2", "accountId": "one" }, { "id": "m1", "accountId": "one" }],
                            "missingIds": ["m404"],
                            "sourceGeneration": "g",
                            "coverage": { "partial": false }
                        }))
                    }
                }),
            )
            .with_state(());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let remote = Remote::from_parts(
            reqwest::Client::new(),
            reqwest::Url::parse(&format!("http://{addr}/")).unwrap(),
            "test-token",
            Some("one".into()),
        );
        outcome::set_exit(0);
        let args = MessageBatchArgs {
            ids: vec!["m2".into(), "m1".into()],
        };
        run(&remote, args, Output::new(true)).await.unwrap();
        assert_eq!(outcome::exit(), 0);
        assert_eq!(
            *seen.lock().unwrap(),
            vec![json!({ "messageIds": ["m2", "m1"] })]
        );

        // An empty batch is refused locally before sending anything.
        assert!(
            run(&remote, MessageBatchArgs { ids: vec![] }, Output::new(true))
                .await
                .is_err()
        );
        assert_eq!(seen.lock().unwrap().len(), 1);
        server.abort();
    }

    #[test]
    fn batch_rejects_a_message_from_another_account() {
        assert!(checked_batch(
            json!({ "items": [{ "id": "m1", "accountId": "two" }], "missingIds": [] }),
            "one"
        )
        .is_err());
        assert!(checked_batch(json!({ "items": [] }), "one").is_err());
    }
}
