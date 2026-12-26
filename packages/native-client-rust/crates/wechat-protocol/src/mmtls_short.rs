//! MMTLS short-link early-data exchange helpers for standard and opt-in raw RPCs.

use super::*;

/// Asynchronous MMTLS short-link exchange using a pluggable [`HttpTransport`]
/// and [`Clock`].
pub async fn short_exchange_async(
    session: &ShortSession,
    host: &str,
    path: &str,
    payload: &[u8],
    timeout: Duration,
    http: &dyn HttpTransport,
    clock: &dyn Clock,
) -> Result<Vec<u8>> {
    short_exchange_inner(session, host, path, payload, timeout, http, clock, false).await
}

/// Asynchronous MMTLS short-link exchange for opt-in raw authenticated RPCs,
/// validating `path` with [`crate::raw_rpc::validate_raw_rpc_path`] instead of
/// the standard route allowlist.
pub(crate) async fn short_exchange_raw_async(
    session: &ShortSession,
    host: &str,
    path: &str,
    payload: &[u8],
    timeout: Duration,
    http: &dyn HttpTransport,
    clock: &dyn Clock,
) -> Result<Vec<u8>> {
    short_exchange_inner(session, host, path, payload, timeout, http, clock, true).await
}

#[allow(clippy::too_many_arguments)]
async fn short_exchange_inner(
    session: &ShortSession,
    host: &str,
    path: &str,
    payload: &[u8],
    timeout: Duration,
    http: &dyn HttpTransport,
    clock: &dyn Clock,
    allow_raw_path: bool,
) -> Result<Vec<u8>> {
    let (hello, extensions, wire) = prepare_short_exchange_at_inner(
        session,
        host,
        path,
        payload,
        clock.unix_time_secs()?,
        allow_raw_path,
    )?;
    let url = url::Url::parse(&format!(
        "http://{host}/mmtls/{}",
        hex::encode(random::<4>()?)
    ))?;
    let response = http
        .send(HttpRequest {
            method: HttpMethod::Post,
            url,
            headers: vec![
                ("Content-Type".into(), "application/octet-stream".into()),
                ("User-Agent".into(), "MicroMessenger Client".into()),
                ("Upgrade".into(), "mmtls".into()),
                ("Accept".into(), "*/*".into()),
                ("Cache-Control".into(), "no-cache".into()),
                ("Connection".into(), "close".into()),
            ],
            body: wire,
            timeout,
            max_response_bytes: crate::MAX_MESSAGE_BYTES,
        })
        .await?;
    ensure!(
        response.status == 200,
        "Native shortlink HTTP status {}",
        response.status
    );
    ensure!(
        response.body.len() <= crate::MAX_MESSAGE_BYTES,
        "Shortlink receive budget exceeded"
    );
    decode_short_reply(&response.body, session, &hello, &extensions)
}

#[cfg(test)]
pub(super) fn prepare_short_exchange_at(
    session: &ShortSession,
    host: &str,
    path: &str,
    payload: &[u8],
    now_secs: u32,
) -> Result<(Vec<u8>, Vec<u8>, Vec<u8>)> {
    prepare_short_exchange_at_inner(session, host, path, payload, now_secs, false)
}

fn prepare_short_exchange_at_inner(
    session: &ShortSession,
    host: &str,
    path: &str,
    payload: &[u8],
    now_secs: u32,
    allow_raw_path: bool,
) -> Result<(Vec<u8>, Vec<u8>, Vec<u8>)> {
    validate_host(host)?;
    if allow_raw_path {
        crate::raw_rpc::validate_raw_rpc_path(path)?;
    } else {
        validate_short_route(path)?;
    }
    ensure!(
        payload.len() <= crate::MAX_MESSAGE_BYTES,
        "Payload too large"
    );
    let (hello, extensions) = early_hello_at(&session.ticket, now_secs)?;
    let keys = expand(
        &session.access_psk,
        &[b"early data key expansion".as_slice(), &sha256(&hello)].concat(),
        28,
    )?;
    let route = section(
        &[
            sized(path.as_bytes())?,
            sized(host.as_bytes())?,
            section(payload),
        ]
        .concat(),
    );
    let mut wire = [
        frame(0x19, &hello)?,
        seal(0x19, &extensions, &keys[..16], &keys[16..], 1)?,
    ]
    .concat();
    // The route is one application message, but large encrypted upload chunks
    // span records. Every data record and the close use consecutive nonces.
    let mut sequence = 2;
    for chunk in route.chunks(MAX_RECORD_PLAINTEXT) {
        wire.extend(seal(0x17, chunk, &keys[..16], &keys[16..], sequence)?);
        sequence += 1;
    }
    wire.extend(seal(
        0x15,
        &section(&[0, 1, 1]),
        &keys[..16],
        &keys[16..],
        sequence,
    )?);
    Ok((hello, extensions, wire))
}
