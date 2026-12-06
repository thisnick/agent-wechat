//! Paths of renamed daemon routes. A daemon from before the rename serves
//! `media-jobs` and `account-operations` only at their older `jobs` and
//! `operations` paths. `Remote` asks again at the older path when the daemon
//! answers the new one as an unknown route, and keeps using the older paths.
use reqwest::StatusCode;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};

/// Renamed route segments and the names a daemon from before the rename uses.
const RENAMED_SEGMENTS: &[(&str, &str)] =
    &[("media-jobs", "jobs"), ("account-operations", "operations")];

/// The older path of a request to a renamed route, or `None` for any other path.
pub(crate) fn older_path(path: &str) -> Option<String> {
    let (account, rest) = path.strip_prefix("v1/accounts/")?.split_once('/')?;
    let (segment, tail) = rest.split_once('/')?;
    let (_, older) = RENAMED_SEGMENTS
        .iter()
        .find(|(current, _)| *current == segment)?;
    Some(format!("v1/accounts/{account}/{older}/{tail}"))
}

/// Whether the daemon predates the rename. It is set once the daemon answers a
/// renamed route as unknown, and stays set for this client.
#[derive(Default)]
pub(crate) struct OlderPaths(AtomicBool);

impl OlderPaths {
    /// The path to request: the older one once the daemon has shown that it
    /// predates the rename.
    pub(crate) fn choose<'a>(&self, path: &'a str, older: Option<&'a str>) -> &'a str {
        match older {
            Some(older) if self.0.load(Ordering::Relaxed) => older,
            _ => path,
        }
    }

    /// The older path to ask again at when the daemon answered `path` as an
    /// unknown route: 404 with a body that is not JSON. The daemon reports a
    /// missing job or operation with a JSON error instead.
    pub(crate) fn retry<'a>(
        &self,
        path: &str,
        older: Option<&'a str>,
        status: StatusCode,
        body: &Value,
    ) -> Option<&'a str> {
        let older = older.filter(|older| *older != path)?;
        if status != StatusCode::NOT_FOUND || !body.is_null() {
            return None;
        }
        self.0.store(true, Ordering::Relaxed);
        Some(older)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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

    #[test]
    fn only_an_unknown_route_switches_to_the_older_paths() {
        let current = "v1/accounts/a/media-jobs/job_1";
        let older = older_path(current);
        let older = older.as_deref();
        let paths = OlderPaths::default();
        let coded = json!({"error": {"code": "not_found"}});
        assert_eq!(
            paths.retry(current, older, StatusCode::NOT_FOUND, &coded),
            None
        );
        let gone = StatusCode::GONE;
        assert_eq!(paths.retry(current, older, gone, &Value::Null), None);
        assert_eq!(paths.choose(current, older), current);

        let unknown = paths.retry(current, older, StatusCode::NOT_FOUND, &Value::Null);
        assert_eq!(unknown, older);
        assert_eq!(paths.choose(current, older), "v1/accounts/a/jobs/job_1");
        // A 404 at the older path itself is final.
        let at_older = older.unwrap();
        let again = paths.retry(at_older, older, StatusCode::NOT_FOUND, &Value::Null);
        assert_eq!(again, None);
    }
}
