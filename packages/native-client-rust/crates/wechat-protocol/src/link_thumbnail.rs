//! Fetch only a card's advertised thumbnail, without opening its target page.
use crate::transport::{HttpMethod, HttpRequest, HttpTransport};
use anyhow::{ensure, Result};
use std::{net::IpAddr, time::Duration};
pub const MAX_LINK_THUMBNAIL_BYTES: usize = 8 * 1024 * 1024;

pub fn validate_shared_link_url(value: &str) -> Result<url::Url> {
    ensure!(
        !value.is_empty() && value.len() <= 8192 && !value.chars().any(|c| c.is_control()),
        "link_source_not_allowed"
    );
    let url = url::Url::parse(value).map_err(|_| anyhow::anyhow!("link_source_not_allowed"))?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none(),
        "link_source_not_allowed"
    );
    Ok(url)
}
pub fn validate_link_thumbnail_url(value: &str) -> Result<url::Url> {
    let url = validate_shared_link_url(value)?;
    ensure!(
        url.fragment().is_none() && url.port().is_none(),
        "link_thumbnail_source_not_allowed"
    );
    let host = url.host_str().unwrap().trim_matches(['[', ']']);
    if let Ok(ip) = host.parse::<IpAddr>() {
        ensure!(
            super::sticker::public_ip(ip),
            "link_thumbnail_dns_not_public"
        );
    }
    Ok(url)
}
/// Asynchronously download one bounded link-card thumbnail from a validated
/// public URL using a pluggable [`HttpTransport`].
///
/// The caller's [`HttpTransport`] must not follow HTTP redirects and is
/// responsible for DNS/SSRF validation before connecting to non-literal hostnames.
/// On native targets, `transport::NativeHttpTransport` built with
/// `DestinationPolicy::PublicOnly` provides that boundary.
pub async fn fetch_link_thumbnail_async(
    value: &str,
    http: &dyn HttpTransport,
    mut progress: impl FnMut(u64, Option<u64>) -> Result<()>,
) -> Result<Vec<u8>> {
    let url = validate_link_thumbnail_url(value)?;
    progress(0, None)?;
    let response = http
        .send(HttpRequest {
            method: HttpMethod::Get,
            url,
            headers: vec![("Accept-Encoding".into(), "identity".into())],
            body: Vec::new(),
            timeout: Duration::from_secs(20),
            max_response_bytes: MAX_LINK_THUMBNAIL_BYTES,
        })
        .await
        .map_err(|error| {
            super::download_failure(
                &error,
                "link_thumbnail_size_limit",
                "link_thumbnail_dns_not_public",
                "link_thumbnail_fetch_failed",
            )
        })?;
    ensure!(response.status == 200, "link_thumbnail_fetch_failed");
    ensure!(
        response
            .header_values("content-encoding")
            .into_iter()
            .all(|v| v.trim().eq_ignore_ascii_case("identity")),
        "link_thumbnail_encoding_refused"
    );
    let total = response
        .content_length()
        .map_err(|_| anyhow::anyhow!("link_thumbnail_fetch_failed"))?;
    ensure!(
        total.is_none_or(|n| n <= MAX_LINK_THUMBNAIL_BYTES as u64),
        "link_thumbnail_size_limit"
    );
    ensure!(
        response.body.len() <= MAX_LINK_THUMBNAIL_BYTES,
        "link_thumbnail_size_limit"
    );
    progress(response.body.len() as u64, total)?;
    ensure!(
        !response.body.is_empty() && total.is_none_or(|n| n == response.body.len() as u64),
        "media_integrity_failed"
    );
    super::inspect_image(&response.body)?;
    Ok(response.body)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn thumbnail_sources_are_public_http_without_credentials_or_redirect_targets() {
        assert!(validate_link_thumbnail_url("https://example.invalid/preview.jpg?a=1&b=2").is_ok());
        for value in [
            "file:///etc/passwd",
            "https://user:pass@example.invalid/x",
            "http://127.0.0.1/x",
            "http://[::1]/x",
            "http://169.254.169.254/x",
            "https://example.invalid:8443/x",
            "https://example.invalid/x#fragment",
            "https://example.invalid/\nx",
        ] {
            assert!(validate_link_thumbnail_url(value).is_err(), "{value}");
        }
    }
    #[tokio::test]
    async fn async_link_thumbnail_checks_status_encoding_bounds_and_image() {
        let image = hex::decode("89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d49444154789c63606060f80f00010401005fe5c34b0000000049454e44ae426082").unwrap();
        struct StaticHttp(crate::transport::HttpResponse);
        impl HttpTransport for StaticHttp {
            fn send<'a>(
                &'a self,
                _req: HttpRequest,
            ) -> crate::transport::TransportFuture<'a, Result<crate::transport::HttpResponse>>
            {
                let resp = self.0.clone();
                Box::pin(async move { Ok(resp) })
            }
        }
        let ok = StaticHttp(crate::transport::HttpResponse {
            status: 200,
            headers: vec![("Content-Length".into(), image.len().to_string())],
            body: image.clone(),
        });
        assert_eq!(
            fetch_link_thumbnail_async("https://example.invalid/preview.png", &ok, |_, _| Ok(()))
                .await
                .unwrap(),
            image
        );
        let gzip = StaticHttp(crate::transport::HttpResponse {
            status: 200,
            headers: vec![("Content-Encoding".into(), "gzip".into())],
            body: image.clone(),
        });
        assert_eq!(
            fetch_link_thumbnail_async("https://example.invalid/preview.png", &gzip, |_, _| Ok(()))
                .await
                .unwrap_err()
                .to_string(),
            "link_thumbnail_encoding_refused"
        );
        let truncated = StaticHttp(crate::transport::HttpResponse {
            status: 200,
            headers: vec![("Content-Length".into(), (image.len() + 1).to_string())],
            body: image.clone(),
        });
        assert_eq!(
            fetch_link_thumbnail_async(
                "https://example.invalid/preview.png",
                &truncated,
                |_, _| Ok(())
            )
            .await
            .unwrap_err()
            .to_string(),
            "media_integrity_failed"
        );

        // Redirects and error statuses are refused, not followed.
        for status in [302, 404] {
            let refused = StaticHttp(crate::transport::HttpResponse {
                status,
                headers: vec![("Location".into(), "https://example.invalid/other".into())],
                body: image.clone(),
            });
            assert_eq!(
                fetch_link_thumbnail_async(
                    "https://example.invalid/preview.png",
                    &refused,
                    |_, _| Ok(())
                )
                .await
                .unwrap_err()
                .to_string(),
                "link_thumbnail_fetch_failed"
            );
        }
        let not_image = StaticHttp(crate::transport::HttpResponse {
            status: 200,
            headers: vec![("Content-Length".into(), "4".into())],
            body: b"html".to_vec(),
        });
        assert!(fetch_link_thumbnail_async(
            "https://example.invalid/preview.png",
            &not_image,
            |_, _| Ok(())
        )
        .await
        .unwrap_err()
        .to_string()
        .contains("unsupported"));

        struct TooLargeHttp;
        impl HttpTransport for TooLargeHttp {
            fn send<'a>(
                &'a self,
                _req: HttpRequest,
            ) -> crate::transport::TransportFuture<'a, Result<crate::transport::HttpResponse>>
            {
                Box::pin(async { Err(crate::transport::TransportError::ResponseTooLarge.into()) })
            }
        }
        assert_eq!(
            fetch_link_thumbnail_async(
                "https://example.invalid/preview.png",
                &TooLargeHttp,
                |_, _| Ok(())
            )
            .await
            .unwrap_err()
            .to_string(),
            "link_thumbnail_size_limit"
        );
    }

    #[tokio::test]
    async fn native_public_only_transport_reports_private_hosts_as_not_public() {
        // `localhost` passes URL validation but resolves to loopback, so the
        // transport refuses it before connecting and the downloader keeps its
        // `dns_not_public` code. The other downloaders share this mapping.
        let http = crate::transport::NativeHttpTransport::new(
            crate::transport::DestinationPolicy::PublicOnly,
        )
        .unwrap();
        let error = fetch_link_thumbnail_async("http://localhost/a.png", &http, |_, _| Ok(()))
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "link_thumbnail_dns_not_public");
        for (category, code) in [
            (
                crate::transport::TransportError::DestinationNotAllowed,
                "not_public",
            ),
            (
                crate::transport::TransportError::ResponseTooLarge,
                "too_large",
            ),
            (crate::transport::TransportError::Timeout, "failed"),
            (crate::transport::TransportError::Disconnected, "failed"),
        ] {
            let error = anyhow::Error::new(category).context("detail");
            assert_eq!(
                super::super::download_failure(&error, "too_large", "not_public", "failed")
                    .to_string(),
                code
            );
        }
    }
}
