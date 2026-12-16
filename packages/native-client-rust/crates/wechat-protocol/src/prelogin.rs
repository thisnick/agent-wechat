//! Prelogin Hybrid12 exchange with bounded host redirection (`-301`) and
//! region-1 business-certificate switching (`-305`).
use crate::{
    business::{self, Prelogin},
    errors::{Service, ServiceRejected},
    mmtls, protobuf as p, NativeOptions,
};
use anyhow::{ensure, Result};
use std::future::Future;

/// Service code returned by WeChat when an auth request must follow the
/// redirected hosts carried in `NetworkSect`.
pub(crate) const SERVICE_REDIRECT: i32 = -301;
/// Service code returned by WeChat when a prelogin Hybrid12 request used the
/// wrong region-1 business ECDH certificate (`10014` vs `10001`).
pub(crate) const SERVICE_CERT_SWITCH: i32 = -305;

/// How one prelogin RPC chooses its Hybrid12 business certificate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PreloginCert {
    /// Follow the connected MMTLS certificate region (`2 => 50005`;
    /// `1 => 10001` when `use_alternate_region_one` is set, else `10014`).
    Region { use_alternate_region_one: bool },
    /// Pin an exact supported business certificate version (`10014`, `10001`,
    /// or `50005`).
    Fixed(u16),
}

impl PreloginCert {
    /// Select the initial certificate policy for a region-aware login or
    /// renewal RPC.
    pub(crate) fn region(use_alternate_region_one: bool) -> Self {
        Self::Region {
            use_alternate_region_one,
        }
    }

    /// Toggle between region-1 certificates (`10014 <-> 10001`) when
    /// `used_version` is a region-1 certificate. Region-2 (`50005`) has no
    /// alternate and returns `None`.
    pub(crate) fn switch_region_one(self, used_version: u16) -> Option<Self> {
        let next = business::alternate_region_one_version(used_version)?;
        Some(match self {
            Self::Region { .. } => Self::Region {
                use_alternate_region_one: next == business::REGION_ONE_ALTERNATE_CERT_VERSION,
            },
            Self::Fixed(_) => Self::Fixed(next),
        })
    }

    /// Resolve the business profile for a connected MMTLS `certificate_region`.
    pub(crate) fn resolve(self, certificate_region: u32) -> Result<business::PublicProfile> {
        match self {
            Self::Fixed(version) => business::profile_for_version(version),
            Self::Region {
                use_alternate_region_one,
            } => business::profile_for_region_policy(certificate_region, use_alternate_region_one),
        }
    }
}

/// Which bounded protocol-level resends a prelogin exchange may perform after
/// an authenticated service response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PreloginPolicy {
    /// Follow at most one `-301` host redirect from `NetworkSect`.
    pub(crate) allow_redirect: bool,
    /// Perform at most one `-305` region-1 certificate flip (`10014 <-> 10001`)
    /// per host pair.
    pub(crate) allow_cert_switch: bool,
}

impl PreloginPolicy {
    /// Policy for QR (`502`), poll (`503`) and saved-device push (`654`):
    /// at most one `-305` certificate switch, no `-301` redirect.
    pub(crate) const CERT_SWITCH_ONLY: Self = Self {
        allow_redirect: false,
        allow_cert_switch: true,
    };

    /// Policy for manual (`252`) and automatic (`763`) authentication:
    /// at most one `-301` redirect and at most one `-305` certificate switch
    /// per host pair.
    pub(crate) const REDIRECT_AND_CERT_SWITCH: Self = Self {
        allow_redirect: true,
        allow_cert_switch: true,
    };
}

/// Input for one prelogin exchange over MMTLS + Hybrid12.
pub(crate) struct PreloginInput<'a> {
    pub(crate) long_host: &'a str,
    pub(crate) short_host: &'a str,
    pub(crate) cgi: u16,
    pub(crate) path: &'a str,
    pub(crate) plain: &'a [u8],
    pub(crate) cookie: &'a [u8],
    pub(crate) auth_key: &'a [u8],
    pub(crate) cert: PreloginCert,
}

/// Decrypted result of one authenticated prelogin wire round-trip.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct DecryptedStep {
    pub(crate) plain: Vec<u8>,
    pub(crate) cookie: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
enum PreloginStep {
    Decrypted {
        plain: Vec<u8>,
        cookie: Vec<u8>,
        key_version: u16,
    },
    /// Outer `0xbf` envelope returned `-305` before Hybrid12 body decryption.
    EnvelopeCertSwitch { cookie: Vec<u8>, key_version: u16 },
}

/// Final outcome of a bounded prelogin exchange after any `-301` redirect
/// and/or `-305` certificate switch.
pub(crate) struct PreloginOutcome {
    pub(crate) reply: Vec<u8>,
    pub(crate) code: i32,
    pub(crate) cookie: Vec<u8>,
    pub(crate) key_version: u16,
    pub(crate) long_host: String,
    pub(crate) short_host: String,
}

struct AttemptArgs {
    long_host: String,
    short_host: String,
    cookie: Vec<u8>,
    cert: PreloginCert,
    first_attempt: bool,
}

fn decode_step(
    reply: &[u8],
    cgi: u16,
    key_version: u16,
    decrypt: impl FnOnce(&[u8]) -> Result<Vec<u8>>,
) -> Result<PreloginStep> {
    let envelope = business::split(reply)?;
    if envelope.return_code == SERVICE_CERT_SWITCH {
        return Ok(PreloginStep::EnvelopeCertSwitch {
            cookie: envelope.cookie,
            key_version,
        });
    }
    ServiceRejected::check(Service::NativeEnvelope, envelope.return_code)?;
    ensure!(
        envelope.cgi == cgi as u64 && envelope.encryption == 12,
        "Unexpected prelogin response policy"
    );
    let plain = decrypt(&envelope.payload)?;
    Ok(PreloginStep::Decrypted {
        plain,
        cookie: envelope.cookie,
        key_version,
    })
}

async fn send_step<F>(
    options: &NativeOptions,
    transport: &crate::transport::ProtocolTransport,
    input: &PreloginInput<'_>,
    before_submit: F,
) -> Result<PreloginStep>
where
    F: FnOnce() -> Result<()>,
{
    let session = mmtls::AsyncSession::connect(
        input.long_host,
        options.timeout,
        options.receive_budget,
        &*transport.streams,
        transport.clock.clone(),
    )
    .await?;
    let short = session.short.clone();
    let region = session.certificate_region;
    let _ = session.close().await;
    let profile = input.cert.resolve(region)?;
    let prepared = Prelogin::prepare(input.plain, &profile, input.auth_key)?;
    let packet = business::prelogin_packet(&prepared, input.cgi, profile.version, input.cookie)?;
    before_submit()?;
    let reply = mmtls::short_exchange_async(
        &short,
        input.short_host,
        input.path,
        &packet,
        options.timeout,
        &*transport.http,
        &*transport.clock,
    )
    .await?;
    decode_step(&reply, input.cgi, profile.version, |payload| {
        prepared.decrypt_reply(payload)
    })
}

/// Perform one prelogin Hybrid12 RPC with a fresh MMTLS handshake and no
/// protocol-level retries.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn send_once<F>(
    options: &NativeOptions,
    transport: &crate::transport::ProtocolTransport,
    input: &PreloginInput<'_>,
    before_submit: F,
) -> Result<DecryptedStep>
where
    F: FnOnce() -> Result<()>,
{
    match send_step(options, transport, input, before_submit).await? {
        PreloginStep::Decrypted { plain, cookie, .. } => Ok(DecryptedStep { plain, cookie }),
        PreloginStep::EnvelopeCertSwitch { .. } => {
            ServiceRejected::check(Service::NativeEnvelope, SERVICE_CERT_SWITCH)?;
            unreachable!("SERVICE_CERT_SWITCH is non-zero")
        }
    }
}

/// Run a prelogin exchange with bounded `-301` redirect and `-305` certificate
/// switching over `options` and `transport`.
///
/// `before_submit` runs right before each shortlink submission (after the
/// MMTLS handshake) and receives `true` only on the initial attempt (before
/// any request bytes have been sent).
pub(crate) async fn exchange<F>(
    options: &NativeOptions,
    transport: &crate::transport::ProtocolTransport,
    input: PreloginInput<'_>,
    policy: PreloginPolicy,
    before_submit: F,
) -> Result<PreloginOutcome>
where
    F: Fn(bool) -> Result<()>,
{
    let PreloginInput {
        long_host,
        short_host,
        cgi,
        path,
        plain,
        cookie,
        auth_key,
        cert,
    } = input;
    let before_submit = &before_submit;
    execute_exchange(
        long_host,
        short_host,
        cookie,
        cert,
        policy,
        |attempt| async move {
            let step_input = PreloginInput {
                long_host: &attempt.long_host,
                short_host: &attempt.short_host,
                cgi,
                path,
                plain,
                cookie: &attempt.cookie,
                auth_key,
                cert: attempt.cert,
            };
            send_step(options, transport, &step_input, || {
                before_submit(attempt.first_attempt)
            })
            .await
        },
    )
    .await
}

async fn execute_exchange<F, Fut>(
    initial_long_host: &str,
    initial_short_host: &str,
    initial_cookie: &[u8],
    initial_cert: PreloginCert,
    policy: PreloginPolicy,
    mut send: F,
) -> Result<PreloginOutcome>
where
    F: FnMut(AttemptArgs) -> Fut,
    Fut: Future<Output = Result<PreloginStep>>,
{
    let mut long_host = initial_long_host.to_string();
    let mut short_host = initial_short_host.to_string();
    let mut cookie = initial_cookie.to_vec();
    let mut cert = initial_cert;
    let mut redirected = false;
    let mut switched_cert = false;
    let mut first_attempt = true;
    loop {
        let step = send(AttemptArgs {
            long_host: long_host.clone(),
            short_host: short_host.clone(),
            cookie: cookie.clone(),
            cert,
            first_attempt,
        })
        .await?;
        first_attempt = false;
        let (plain, step_cookie, key_version) = match step {
            PreloginStep::Decrypted {
                plain,
                cookie,
                key_version,
            } => (plain, cookie, key_version),
            PreloginStep::EnvelopeCertSwitch {
                cookie: step_cookie,
                key_version,
            } => {
                if !step_cookie.is_empty() {
                    cookie = step_cookie;
                }
                if policy.allow_cert_switch && !switched_cert {
                    if let Some(next_cert) = cert.switch_region_one(key_version) {
                        cert = next_cert;
                        switched_cert = true;
                        continue;
                    }
                }
                ServiceRejected::check(Service::NativeEnvelope, SERVICE_CERT_SWITCH)?;
                unreachable!("SERVICE_CERT_SWITCH is non-zero");
            }
        };
        let fields = p::decode(&plain)?;
        let code = p::base_code(&fields)?;
        if policy.allow_redirect && code == SERVICE_REDIRECT && !redirected {
            let (next_long, next_short) = super::redirect(&fields)?;
            if next_long != long_host || next_short != short_host {
                switched_cert = false;
            }
            long_host = next_long;
            short_host = next_short;
            cookie = step_cookie;
            redirected = true;
            continue;
        }
        if policy.allow_cert_switch && code == SERVICE_CERT_SWITCH && !switched_cert {
            if let Some(next_cert) = cert.switch_region_one(key_version) {
                if !step_cookie.is_empty() {
                    cookie = step_cookie;
                }
                cert = next_cert;
                switched_cert = true;
                continue;
            }
        }
        return Ok(PreloginOutcome {
            reply: plain,
            code,
            cookie: step_cookie,
            key_version,
            long_host,
            short_host,
        });
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "prelogin_tests.rs"]
mod tests;
