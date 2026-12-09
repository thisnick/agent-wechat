//! The certificate description a failed verification reports, read from a
//! certificate written by hand in DER (RFC 5280 layout, synthetic names, no
//! real key or signature). Not produced by this crate.
use super::*;

fn certificate() -> Vec<u8> {
    hex::decode(concat!(
        "3081ad",                                                           // Certificate, 173 bytes
        "3081a5",                                             //   TBSCertificate, 165 bytes
        "a003020102",                                         // version 3
        "020101",                                             // serial 1
        "300b06092a864886f70d01010b",                         // signature algorithm sha256WithRSA
        "30173115301306035504030c0c53796e746865746963204341", // issuer CN=Synthetic CA
        "301e170d3236303130313030303030305a170d3237303130313030303030305a", // validity
        "302a310b300906035504061302434e311b301906035504030c12", // subject C=CN, CN=
        "75706c6f61642e6578616d706c652e636f6d",               //   upload.example.com
        "3000",                                               // key, left empty
        "a327302530230603551d11041c301a8212",                 // subjectAltName: dns
        "75706c6f61642e6578616d706c652e636f6d",               //   upload.example.com
        "870401020304",                                       //   ip 1.2.3.4
        "3000030100", // signature algorithm and signature, left empty
    ))
    .unwrap()
}

#[test]
fn a_certificate_is_described_by_its_names_and_validity() {
    let summary = certificate_summary(&certificate()).unwrap();
    assert_eq!(summary.subject, "C=CN, CN=upload.example.com");
    assert_eq!(summary.issuer, "CN=Synthetic CA");
    assert_eq!(summary.names, ["dns:upload.example.com", "ip:1.2.3.4"]);
    assert_eq!(
        (summary.not_before.as_str(), summary.not_after.as_str()),
        ("260101000000Z", "270101000000Z")
    );
    // A cut-short certificate is unreadable, not misread.
    let der = certificate();
    assert!(certificate_summary(&der[..40]).is_none());
}

#[test]
fn a_refused_chain_is_described_with_fingerprints_and_pem() {
    let der = certificate();
    let chain = [CertificateDer::from(der.clone())];
    let described = describe_chain(&chain);
    let fingerprint = hex::encode(crate::crypto::sha256(&der));
    assert!(
        described.starts_with(&format!(
            "1 certificates presented: certificate 0: subject C=CN, CN=upload.example.com; \
             issuer CN=Synthetic CA; names dns:upload.example.com,ip:1.2.3.4; \
             valid 260101000000Z to 270101000000Z; sha256 {fingerprint}\n\
             -----BEGIN CERTIFICATE-----\n"
        )),
        "{described}"
    );
    assert!(described.ends_with("-----END CERTIFICATE-----\n"));
}

/// An error whose `source` is the error it wraps, as HTTP client layers are.
#[derive(Debug)]
struct Layer(Box<dyn std::error::Error + Send + Sync>);

impl fmt::Display for Layer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("client error")
    }
}

impl std::error::Error for Layer {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&*self.0)
    }
}

#[test]
fn a_name_mismatch_is_found_through_wrapping_io_errors() {
    let refused = || {
        rustls::Error::InvalidCertificate(rustls::CertificateError::NotValidForNameContext {
            expected: ServerName::try_from("video.example.com").unwrap(),
            presented: vec![r#"DnsName("*.example.net")"#.into(), "example.net".into()],
        })
    };
    let expected = CertificateNameMismatch {
        host: "video.example.com".into(),
        presented: vec!["*.example.net".into(), "example.net".into()],
    };
    // tokio-rustls wraps the rustls error in an io::Error, an HTTPS connector
    // wraps that in another, and the client's own errors sit on top.
    let handshake = std::io::Error::new(std::io::ErrorKind::InvalidData, refused());
    assert_eq!(name_mismatch(&handshake), Some(expected.clone()));
    let connector = std::io::Error::other(handshake);
    let client = Layer(Box::new(Layer(Box::new(connector))));
    assert_eq!(name_mismatch(&client), Some(expected.clone()));
    assert_eq!(
        expected.to_string(),
        "the certificate video.example.com presented is valid only for *.example.net, example.net"
    );
    // Any other certificate failure is not a name mismatch.
    let untrusted = std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer),
    );
    assert_eq!(name_mismatch(&Layer(Box::new(untrusted))), None);
}
