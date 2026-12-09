//! TLS client connections for [`TokioStreamTransport::connect_tls`]: rustls
//! with the ring provider and the webpki root store, which the native HTTP
//! client already builds in. TLS 1.3, or 1.2 when the server offers nothing
//! newer; no ALPN. The server's certificate is verified for the name given as
//! SNI, as for any HTTPS request.
//!
//! When verification fails, the error names the reason and describes the
//! chain the server presented: each certificate's subject, issuer, DNS and IP
//! names, validity and SHA-256 fingerprint, and the chain in PEM. Server
//! certificates are public and carry no account data.
use super::*;
use base64::Engine;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use std::sync::Mutex;

/// Verifies as the webpki verifier does and keeps the chain it refused.
#[derive(Debug)]
struct ChainRecorder {
    inner: Arc<WebPkiServerVerifier>,
    refused: Mutex<Vec<CertificateDer<'static>>>,
}

impl ServerCertVerifier for ChainRecorder {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let verified = self.inner.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        );
        if verified.is_err() {
            if let Ok(mut refused) = self.refused.lock() {
                *refused = std::iter::once(end_entity)
                    .chain(intermediates)
                    .map(|c| c.clone().into_owned())
                    .collect();
            }
        }
        verified
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

/// Run the TLS handshake on `tcp` (connected to `endpoint`) for
/// `server_name` before `deadline`.
pub(super) async fn handshake(
    tcp: TcpStream,
    server_name: &str,
    endpoint: &str,
    deadline: Instant,
) -> Result<Box<dyn AsyncByteStream>> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let inner = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
        .build()
        .context("TLS verifier unavailable")?;
    let recorder = Arc::new(ChainRecorder {
        inner,
        refused: Mutex::new(Vec::new()),
    });
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .context("TLS versions unavailable")?
        .dangerous()
        .with_custom_certificate_verifier(recorder.clone())
        .with_no_client_auth();
    let name = ServerName::try_from(server_name.to_owned()).context("Invalid TLS server name")?;
    let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
    match tokio::time::timeout_at(deadline, connector.connect(name, tcp)).await {
        Err(_) => Err(anyhow::Error::new(TransportError::Timeout)
            .context(format!("TLS handshake with {endpoint} timed out"))),
        Ok(Ok(stream)) => Ok(Box::new(TokioTlsStream { stream })),
        Ok(Err(error)) => {
            let refused = recorder
                .refused
                .lock()
                .map(|chain| chain.clone())
                .unwrap_or_default();
            let message = if refused.is_empty() {
                format!("TLS handshake with {endpoint} for {server_name} failed: {error}")
            } else {
                format!(
                    "TLS certificate of {endpoint} for {server_name} not verified: {error}; {}",
                    describe_chain(&refused)
                )
            };
            let error = match name_mismatch(&error) {
                Some(mismatch) => {
                    anyhow::Error::new(TransportError::Disconnected).context(mismatch)
                }
                None => anyhow::Error::new(TransportError::Disconnected),
            };
            Err(error.context(message))
        }
    }
}

/// The name mismatch a failed TLS handshake reports anywhere in `error`'s
/// causes: a certificate whose chain is trusted but which is not valid for the
/// requested name. TLS errors arrive wrapped in `io::Error`s, whose `source`
/// skips the error they wrap, so each one is opened here.
pub(super) fn name_mismatch(
    error: &(dyn std::error::Error + 'static),
) -> Option<CertificateNameMismatch> {
    let mut next = Some(error);
    while let Some(cause) = next {
        if let Some(rustls::Error::InvalidCertificate(
            rustls::CertificateError::NotValidForNameContext {
                expected,
                presented,
            },
        )) = cause.downcast_ref::<rustls::Error>()
        {
            return Some(CertificateNameMismatch {
                host: expected.to_str().into_owned(),
                // rustls writes each name as `DnsName("…")`; keep the name.
                presented: presented
                    .iter()
                    .map(|name| {
                        name.strip_prefix("DnsName(\"")
                            .and_then(|n| n.strip_suffix("\")"))
                            .unwrap_or(name)
                            .to_owned()
                    })
                    .collect(),
            });
        }
        if let Some(wrapped) = cause
            .downcast_ref::<std::io::Error>()
            .and_then(std::io::Error::get_ref)
        {
            if let Some(found) = name_mismatch(wrapped) {
                return Some(found);
            }
        }
        next = cause.source();
    }
    None
}

struct TokioTlsStream {
    stream: tokio_rustls::client::TlsStream<TcpStream>,
}

impl AsyncByteStream for TokioTlsStream {
    fn read<'a>(
        &'a mut self,
        buf: &'a mut [u8],
        timeout: Duration,
    ) -> TransportFuture<'a, Result<ReadOutcome>> {
        Box::pin(async move {
            match tokio::time::timeout(timeout, self.stream.read(buf)).await {
                Err(_) => Ok(ReadOutcome::TimedOut),
                Ok(Ok(0)) => Ok(ReadOutcome::Eof),
                Ok(Ok(read)) => Ok(ReadOutcome::Bytes(read)),
                Ok(Err(error)) => Err(anyhow::Error::new(TransportError::Disconnected)
                    .context(format!("Native TLS read failed: {error}"))),
            }
        })
    }

    fn write_all<'a>(
        &'a mut self,
        buf: &'a [u8],
        timeout: Duration,
    ) -> TransportFuture<'a, Result<()>> {
        Box::pin(async move {
            let write = async {
                self.stream.write_all(buf).await?;
                self.stream.flush().await
            };
            match tokio::time::timeout(timeout, write).await {
                Err(_) => Err(anyhow::Error::new(TransportError::Timeout)
                    .context("Native TLS write timed out")),
                Ok(Ok(())) => Ok(()),
                Ok(Err(error)) => Err(anyhow::Error::new(TransportError::Disconnected)
                    .context(format!("Native TLS write failed: {error}"))),
            }
        })
    }

    fn close<'a>(&'a mut self) -> TransportFuture<'a, Result<()>> {
        Box::pin(async move {
            let _ = tokio::time::timeout(CLOSE_TIMEOUT, self.stream.shutdown()).await;
            Ok(())
        })
    }
}

/// Each certificate's summary, then the whole chain in PEM.
fn describe_chain(chain: &[CertificateDer<'_>]) -> String {
    let mut parts = Vec::new();
    for (index, cert) in chain.iter().enumerate() {
        let fingerprint = hex::encode(crate::crypto::sha256(cert));
        let summary = match certificate_summary(cert) {
            Some(s) => format!(
                "subject {}; issuer {}; names {}; valid {} to {}",
                s.subject,
                s.issuer,
                if s.names.is_empty() {
                    "none".to_owned()
                } else {
                    s.names.join(",")
                },
                s.not_before,
                s.not_after
            ),
            None => "unreadable".to_owned(),
        };
        parts.push(format!(
            "certificate {index}: {summary}; sha256 {fingerprint}"
        ));
    }
    let pem: String = chain
        .iter()
        .map(|cert| {
            let body = base64::engine::general_purpose::STANDARD.encode(cert);
            let lines: Vec<&str> = body
                .as_bytes()
                .chunks(64)
                .map(|c| std::str::from_utf8(c).unwrap_or_default())
                .collect();
            format!(
                "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
                lines.join("\n")
            )
        })
        .collect();
    format!(
        "{} certificates presented: {}\n{pem}",
        chain.len(),
        parts.join("; ")
    )
}

/// What a certificate says about itself, read from its DER.
struct CertificateSummary {
    subject: String,
    issuer: String,
    names: Vec<String>,
    not_before: String,
    not_after: String,
}

/// One DER element: its tag, its contents and what follows it.
fn element(input: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = input.split_first()?;
    let (&first, rest) = rest.split_first()?;
    let (length, rest) = if first < 0x80 {
        (usize::from(first), rest)
    } else {
        let count = usize::from(first & 0x7f);
        if count == 0 || count > 4 || rest.len() < count {
            return None;
        }
        let length = rest[..count]
            .iter()
            .fold(0usize, |l, b| (l << 8) | usize::from(*b));
        (length, &rest[count..])
    };
    if rest.len() < length {
        return None;
    }
    Some((tag, &rest[..length], &rest[length..]))
}

fn elements(mut input: &[u8]) -> Vec<(u8, &[u8])> {
    let mut out = Vec::new();
    while let Some((tag, value, rest)) = element(input) {
        out.push((tag, value));
        input = rest;
    }
    out
}

/// The subject, issuer, alternative names and validity of an X.509
/// certificate (RFC 5280), or `None` when it can't be read.
fn certificate_summary(der: &[u8]) -> Option<CertificateSummary> {
    let (_, certificate, _) = element(der)?;
    let (_, tbs, _) = element(certificate)?;
    let mut fields = elements(tbs).into_iter().peekable();
    if fields.peek()?.0 == 0xa0 {
        fields.next();
    }
    let _serial = fields.next()?;
    let _signature = fields.next()?;
    let issuer = fields.next()?;
    let validity = fields.next()?;
    let subject = fields.next()?;
    let _key = fields.next()?;
    let names = fields
        .find(|(tag, _)| *tag == 0xa3)
        .map(|(_, extensions)| alternative_names(extensions))
        .unwrap_or_default();
    let times = elements(validity.1);
    let time = |index: usize| {
        times
            .get(index)
            .map(|(_, t)| String::from_utf8_lossy(t).into_owned())
            .unwrap_or_default()
    };
    Some(CertificateSummary {
        subject: distinguished_name(subject.1),
        issuer: distinguished_name(issuer.1),
        names,
        not_before: time(0),
        not_after: time(1),
    })
}

fn distinguished_name(rdns: &[u8]) -> String {
    let mut parts = Vec::new();
    for (_, set) in elements(rdns) {
        for (_, attribute) in elements(set) {
            if let [(0x06, oid), (_, value)] = elements(attribute).as_slice() {
                let label = match oid {
                    [0x55, 0x04, 0x03] => "CN",
                    [0x55, 0x04, 0x0a] => "O",
                    [0x55, 0x04, 0x0b] => "OU",
                    [0x55, 0x04, 0x06] => "C",
                    [0x55, 0x04, 0x08] => "ST",
                    [0x55, 0x04, 0x07] => "L",
                    _ => continue,
                };
                parts.push(format!("{label}={}", String::from_utf8_lossy(value)));
            }
        }
    }
    parts.join(", ")
}

/// The DNS and IP names of the subject alternative name extension
/// (2.5.29.17) in a certificate's extensions (`[3]`).
fn alternative_names(extensions: &[u8]) -> Vec<String> {
    let Some((_, list, _)) = element(extensions) else {
        return Vec::new();
    };
    for (_, extension) in elements(list) {
        let parts = elements(extension);
        if !matches!(parts.first(), Some((0x06, [0x55, 0x1d, 0x11]))) {
            continue;
        }
        let Some((_, value)) = parts.iter().rev().find(|(tag, _)| *tag == 0x04) else {
            continue;
        };
        let Some((_, general_names, _)) = element(value) else {
            continue;
        };
        return elements(general_names)
            .into_iter()
            .filter_map(|(tag, name)| match (tag, name.len()) {
                (0x82, _) => Some(format!("dns:{}", String::from_utf8_lossy(name))),
                (0x87, 4) => Some(format!(
                    "ip:{}",
                    std::net::Ipv4Addr::new(name[0], name[1], name[2], name[3])
                )),
                _ => None,
            })
            .collect();
    }
    Vec::new()
}

#[cfg(test)]
#[path = "native_tls_tests.rs"]
mod tests;
