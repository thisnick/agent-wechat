//! Route registration. Test builds record each path the router registers, so a
//! test can prove the route table behind `interfaces/http/routes.txt` lists
//! every route.
//!
//! A renamed route keeps answering at its older path with the same handler, so
//! clients written against the older name keep working. The listings show the
//! older path as a deprecated alias of the current one.
use super::App;
use axum::{routing::MethodRouter, Router};

/// Current path and the older path that still reaches the same handler.
pub(crate) const RENAMED_PATHS: &[(&str, &str)] = &[
    (
        "/v1/accounts/{a}/media-jobs/{id}",
        "/v1/accounts/{a}/jobs/{id}",
    ),
    (
        "/v1/accounts/{a}/media-jobs/{id}/cancel",
        "/v1/accounts/{a}/jobs/{id}/cancel",
    ),
    (
        "/v1/accounts/{a}/media-jobs/{id}/retry",
        "/v1/accounts/{a}/jobs/{id}/retry",
    ),
    (
        "/v1/accounts/{a}/media-jobs/{id}/retry-completed-upload",
        "/v1/accounts/{a}/jobs/{id}/retry-completed-upload",
    ),
    (
        "/v1/accounts/{a}/account-operations/{id}",
        "/v1/accounts/{a}/operations/{id}",
    ),
    (
        "/v1/accounts/{a}/account-operations/{id}/qr",
        "/v1/accounts/{a}/operations/{id}/qr",
    ),
];

/// The older path that a renamed route also answers at.
pub(crate) fn older_path(path: &str) -> Option<&'static str> {
    RENAMED_PATHS
        .iter()
        .find(|(current, _)| *current == path)
        .map(|(_, older)| *older)
}

/// Registers a route, and its older path when it was renamed.
pub(crate) trait ApiRoute {
    fn api_route(self, path: &'static str, methods: MethodRouter<App>) -> Self;
}
impl ApiRoute for Router<App> {
    fn api_route(self, path: &'static str, methods: MethodRouter<App>) -> Self {
        #[cfg(test)]
        recorded_routes::record(path);
        let older = older_path(path).map(|older| (older, methods.clone()));
        let router = self.route(path, methods);
        match older {
            Some((older, methods)) => router.api_route(older, methods),
            None => router,
        }
    }
}
#[cfg(test)]
pub(crate) mod recorded_routes {
    use std::cell::RefCell;
    thread_local! {
        static PATHS: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
    }
    pub(crate) fn record(path: &'static str) {
        PATHS.with(|paths| paths.borrow_mut().push(path));
    }
    /// Builds with a clean record and returns the paths registered meanwhile.
    pub(crate) fn capture<T>(build: impl FnOnce() -> T) -> (T, Vec<&'static str>) {
        PATHS.with(|paths| paths.borrow_mut().clear());
        let built = build();
        (
            built,
            PATHS.with(|paths| std::mem::take(&mut *paths.borrow_mut())),
        )
    }
}
