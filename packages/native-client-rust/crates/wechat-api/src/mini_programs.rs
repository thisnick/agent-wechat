//! Looking up a Mini Program and downloading its package.
use super::*;
#[cfg(test)]
use crate::http_route_types::{Body as Payload, Idempotency, Route, Scope};
use wechat_error::codes;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route("/v1/accounts/{a}/mini-programs/{app}", get(mini_program))
        .api_route(
            "/v1/accounts/{a}/mini-programs/{app}/packages/{version}/{package}",
            get(package),
        )
}

#[cfg(test)]
pub(crate) const ROUTES: &[Route] = &[
    Route {
        method: "GET",
        path: "/v1/accounts/{a}/mini-programs/{app}",
        id: "getMiniProgram",
        tag: "mini-programs",
        scope: Scope::One("read"),
        idempotency: Idempotency::No,
        request: Payload::None,
        query: Payload::None,
        response: Payload::Type("MiniProgram"),
        status: 200,
        sdk: &[("response", "MiniProgram")],
        summary: "Look up a Mini Program by its public AppID: name, description, icon, released version and the addresses it may connect to. Asks WeChat each time and stores nothing. It does not open the program.",
    },
    Route {
        method: "GET",
        path: "/v1/accounts/{a}/mini-programs/{app}/packages/{version}/{package}",
        id: "getMiniProgramPackage",
        tag: "mini-programs",
        scope: Scope::One("media"),
        idempotency: Idempotency::No,
        request: Payload::None,
        query: Payload::None,
        response: Payload::Bytes("application/octet-stream"),
        status: 200,
        sdk: &[],
        summary: "Download a Mini Program's package (.wxapkg, up to 32 MiB) as WeChat delivers it. `version` must be the released version and `package` must be `whole`. The daemon checks the file against WeChat's MD5 and never runs it.",
    },
];

pub(crate) fn declarations() -> [String; 4] {
    use ts_rs::TS;
    [
        wechat_core::MiniProgramSubpackage::decl(),
        wechat_core::MiniProgramRelease::decl(),
        wechat_core::MiniProgramDomains::decl(),
        wechat_core::MiniProgram::decl(),
    ]
}

async fn mini_program(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<wechat_core::MiniProgram>> {
    c.require(Some(&a), "read")?;
    Ok(Json(app.core.mini_program(&a, &id).await?))
}

async fn package(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id, version, package)): Path<(String, String, String, String)>,
) -> ApiResult<Response> {
    c.require(Some(&a), "media")?;
    let version = version
        .parse()
        .map_err(|_| anyhow::anyhow!(codes::MINI_PROGRAM_PACKAGE_UNAVAILABLE))?;
    let package = app
        .core
        .mini_program_package(&a, &id, version, &package)
        .await?;
    // `id` is a checked AppID here, so it is safe in a header.
    Ok((
        [
            ("content-type", "application/octet-stream".to_owned()),
            (
                "content-disposition",
                format!("attachment; filename=\"{id}-{version}.wxapkg\""),
            ),
            ("cache-control", "private, no-store".to_owned()),
            ("x-content-type-options", "nosniff".to_owned()),
            ("etag", format!("\"{}\"", package.md5)),
        ],
        package.bytes,
    )
        .into_response())
}

#[cfg(test)]
#[path = "mini_programs_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "mini_program_card_tests.rs"]
mod card_tests;
