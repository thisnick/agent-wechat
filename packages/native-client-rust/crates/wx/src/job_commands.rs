//! `wx media-jobs` and `wx account-operations`: inspect, cancel or retry the
//! background work another command started, by the ID that command printed.
//! `wx jobs` and `wx operations` are their older names.
//!
//! A daemon from before the rename serves these routes only at their older
//! `jobs` and `operations` paths; `Remote` falls back to those, see [`older_path`].
use super::*;
use crate::outcome::failure_with_next;

/// Every media job ID starts with this, and no operation ID does.
const MEDIA_JOB_PREFIX: &str = "job_";

/// Renamed route segments and the names a daemon from before the rename uses.
const RENAMED_SEGMENTS: &[(&str, &str)] = &[("media-jobs", "jobs"), ("account-operations", "operations")];

/// The older path of a request to a renamed route, for a daemon from before
/// the rename, or `None` for any other path.
pub(crate) fn older_path(path: &str) -> Option<String> {
    let (account, rest) = path.strip_prefix("v1/accounts/")?.split_once('/')?;
    let (segment, tail) = rest.split_once('/')?;
    let (_, older) = RENAMED_SEGMENTS.iter().find(|(current, _)| *current == segment)?;
    Some(format!("v1/accounts/{account}/{older}/{tail}"))
}

#[derive(Subcommand)]
pub(crate) enum MediaJobsCommand {
    #[command(flatten)]
    Job(MediaJobAction),
    /// Repair local profile writes using saved bytes and receipts. It runs as an account operation.
    RepairWriteback {
        /// Repair at most this many saved items in one run (1 to 100).
        #[arg(long, default_value_t = 25)]
        limit: usize,
        /// Return as soon as the work is queued instead of waiting for it.
        #[arg(long)]
        detach: bool,
        /// Seconds to wait for completion; the work keeps running after the wait ends.
        #[arg(long, default_value_t = 30, conflicts_with = "detach")]
        wait: u64,
    },
}

#[derive(Subcommand)]
pub(crate) enum MediaJobAction {
    #[command(alias = "status")]
    /// Show a media job's current state, step and result.
    Get {
        /// Job ID, starting with job_, printed by a file, image, video or voice send, a download or a sticker command.
        id: String,
    },
    /// Ask a media job to stop.
    Cancel {
        /// Job ID, starting with job_, printed by a file, image, video or voice send, a download or a sticker command.
        id: String,
    },
    /// Retry a failed media job that reports retryable.
    Retry {
        /// Job ID, starting with job_, printed by a file, image, video or voice send, a download or a sticker command.
        id: String,
        /// Reuse a completed file upload whose message submission never started.
        #[arg(long)]
        reuse_completed_upload: bool,
    },
}

#[derive(Subcommand)]
pub(crate) enum OperationAction {
    #[command(alias = "status")]
    /// Show an account operation's current state and result.
    Get {
        /// Operation ID printed by a sign-in or sign-out, sync, recall, forward, contact or group change, or media writeback repair.
        id: String,
    },
    /// Ask an account operation to stop.
    Cancel {
        /// Operation ID printed by a sign-in or sign-out, sync, recall, forward, contact or group change, or media writeback repair.
        id: String,
    },
}

pub(crate) async fn media_jobs(r: &Remote, command: MediaJobsCommand) -> Result<Value> {
    match command {
        MediaJobsCommand::Job(action) => media_job(r, action).await,
        MediaJobsCommand::RepairWriteback {
            limit,
            detach,
            wait,
        } => {
            if !(1..=100).contains(&limit) {
                bail!("media repair limit must be 1..100");
            }
            let operation = r
                .post(&r.path("media-writeback/repair")?, json!({"limit":limit}))
                .await?;
            wait_operation(r, operation, if detach { 0 } else { wait }).await
        }
    }
}

pub(crate) async fn media_job(r: &Remote, action: MediaJobAction) -> Result<Value> {
    match action {
        MediaJobAction::Get { id } => {
            expect_media_job(&id, Some("get"))?;
            r.get(&r.path(&format!("media-jobs/{}", encode(&id)))?).await
        }
        MediaJobAction::Cancel { id } => {
            expect_media_job(&id, Some("cancel"))?;
            let path = r.path(&format!("media-jobs/{}/cancel", encode(&id)))?;
            r.post(&path, json!({})).await
        }
        MediaJobAction::Retry {
            id,
            reuse_completed_upload,
        } => {
            // An operation is never retried, so there is no command to suggest.
            expect_media_job(&id, None)?;
            let (action, body) = if reuse_completed_upload {
                (
                    "retry-completed-upload",
                    json!({"reuseCompletedUpload":true}),
                )
            } else {
                ("retry", json!({}))
            };
            let path = r.path(&format!("media-jobs/{}/{action}", encode(&id)))?;
            r.post(&path, body).await
        }
    }
}

pub(crate) async fn operation(r: &Remote, action: OperationAction) -> Result<Value> {
    match action {
        OperationAction::Get { id } => {
            expect_operation(&id, "get")?;
            r.get(&r.path(&format!("account-operations/{}", encode(&id)))?)
                .await
        }
        OperationAction::Cancel { id } => {
            expect_operation(&id, "cancel")?;
            let path = r.path(&format!("account-operations/{}", encode(&id)))?;
            r.request(reqwest::Method::DELETE, &path, None, None).await
        }
    }
}

/// Points an operation ID given to `media-jobs` at `account-operations`,
/// suggesting the same subcommand there when it has one.
fn expect_media_job(id: &str, subcommand: Option<&str>) -> Result<()> {
    if id.starts_with(MEDIA_JOB_PREFIX) {
        return Ok(());
    }
    Err(failure_with_next(
        2,
        "id_kind_mismatch",
        format!("{id} is not a media job ID, which starts with {MEDIA_JOB_PREFIX}; an account operation is looked up with wx account-operations"),
        false,
        subcommand
            .map(|subcommand| format!("wx account-operations {subcommand} {id}"))
            .into_iter()
            .collect(),
    ))
}

/// Points a media job ID given to `account-operations` at `media-jobs`, with
/// the same subcommand.
fn expect_operation(id: &str, subcommand: &str) -> Result<()> {
    if !id.starts_with(MEDIA_JOB_PREFIX) {
        return Ok(());
    }
    Err(failure_with_next(
        2,
        "id_kind_mismatch",
        format!("{id} is a media job ID; media jobs are looked up with wx media-jobs"),
        false,
        vec![format!("wx media-jobs {subcommand} {id}")],
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        extract::Path,
        http::{StatusCode, Uri},
        response::IntoResponse,
        routing::get,
        Json, Router,
    };
    use std::sync::{Arc, Mutex};

    /// A daemon that serves only the given job and operation paths, and the
    /// paths it was asked for.
    async fn daemon(older: bool) -> (Remote, Arc<Mutex<Vec<String>>>) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let (jobs, operations) = if older {
            ("jobs", "operations")
        } else {
            ("media-jobs", "account-operations")
        };
        let seen = asked.clone();
        let app = Router::new()
            .route(
                &format!("/v1/accounts/synthetic/{jobs}/{{id}}"),
                get(|Path(id): Path<String>| async move {
                    if id == "job_missing" {
                        let missing = json!({"error": {"code": "not_found"}});
                        return (StatusCode::NOT_FOUND, Json(missing)).into_response();
                    }
                    Json(json!({"id": id})).into_response()
                }),
            )
            .route(
                &format!("/v1/accounts/synthetic/{operations}/{{id}}"),
                get(|Path(id): Path<String>| async move { Json(json!({"id": id})) }),
            )
            .layer(axum::middleware::map_request(move |uri: Uri, request: axum::extract::Request| {
                seen.lock().unwrap().push(uri.path().to_owned());
                async move { request }
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let remote = Remote::from_parts(
            reqwest::Client::new(),
            reqwest::Url::parse(&format!("http://{address}/")).unwrap(),
            "synthetic-token",
            Some("synthetic".into()),
        );
        (remote, asked)
    }

    #[test]
    fn only_the_renamed_routes_have_an_older_path() {
        assert_eq!(
            older_path("v1/accounts/a%2Fb/media-jobs/job_1/retry-completed-upload").as_deref(),
            Some("v1/accounts/a%2Fb/jobs/job_1/retry-completed-upload")
        );
        assert_eq!(
            older_path("v1/accounts/a/account-operations/op/qr").as_deref(),
            Some("v1/accounts/a/operations/op/qr")
        );
        assert_eq!(older_path("v1/accounts/a/sends/id"), None);
        assert_eq!(older_path("v1/accounts/a/media/job_1"), None);
        assert_eq!(older_path("v1/accounts/media-jobs"), None);
    }

    #[tokio::test]
    async fn a_daemon_from_before_the_rename_is_asked_at_the_older_paths() {
        let (remote, asked) = daemon(true).await;
        let job = media_job(&remote, MediaJobAction::Get { id: "job_1".into() }).await;
        assert_eq!(job.unwrap()["id"], "job_1");
        let op = operation(&remote, OperationAction::Get { id: "op_1".into() }).await;
        assert_eq!(op.unwrap()["id"], "op_1");
        // After the first unknown route, requests go straight to the older paths.
        assert_eq!(
            *asked.lock().unwrap(),
            [
                "/v1/accounts/synthetic/media-jobs/job_1",
                "/v1/accounts/synthetic/jobs/job_1",
                "/v1/accounts/synthetic/operations/op_1",
            ]
        );
    }

    #[tokio::test]
    async fn a_current_daemon_is_asked_at_the_new_paths_only() {
        let (remote, asked) = daemon(false).await;
        media_job(&remote, MediaJobAction::Get { id: "job_1".into() }).await.unwrap();
        operation(&remote, OperationAction::Get { id: "op_1".into() }).await.unwrap();
        // A missing job carries an error code, so it is not asked for again at the older path.
        let missing = MediaJobAction::Get { id: "job_missing".into() };
        let error = media_job(&remote, missing).await.unwrap_err();
        assert_eq!(outcome::describe(&error).code, "not_found");
        assert_eq!(
            *asked.lock().unwrap(),
            [
                "/v1/accounts/synthetic/media-jobs/job_1",
                "/v1/accounts/synthetic/account-operations/op_1",
                "/v1/accounts/synthetic/media-jobs/job_missing",
            ]
        );
    }

    #[test]
    fn a_job_id_and_an_operation_id_are_sent_to_their_own_commands() {
        assert!(expect_media_job("job_0b8f", Some("get")).is_ok());
        assert!(expect_operation("6f1c2d3e-0000-4000-8000-000000000000", "get").is_ok());
        assert!(expect_operation("logout-9a8b", "cancel").is_ok());

        let wrong = outcome::describe(&expect_media_job("6f1c2d3e", Some("cancel")).unwrap_err());
        assert_eq!((wrong.exit, wrong.code.as_str()), (2, "id_kind_mismatch"));
        assert_eq!(wrong.next, ["wx account-operations cancel 6f1c2d3e"]);
        let retry = outcome::describe(&expect_media_job("6f1c2d3e", None).unwrap_err());
        assert!(retry.next.is_empty());

        let wrong = outcome::describe(&expect_operation("job_0b8f", "get").unwrap_err());
        assert_eq!((wrong.exit, wrong.code.as_str()), (2, "id_kind_mismatch"));
        assert_eq!(wrong.next, ["wx media-jobs get job_0b8f"]);
    }
}
