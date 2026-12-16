use super::*;
use crate::{DeviceProfile, LoginAttempt, LoginStatus};
use std::collections::VecDeque;

fn base_reply(code: i32) -> Vec<u8> {
    p::message(&[p::bytes(1, &p::uint(1, code as u32 as u64))]).unwrap()
}

fn redirect_reply(long_target: &str, short_target: &str) -> Vec<u8> {
    let entry = |source: &str, target: &str| {
        p::bytes(
            2,
            &p::message(&[
                p::bytes(1, source.as_bytes()),
                p::bytes(2, target.as_bytes()),
            ])
            .unwrap(),
        )
    };
    let host_list = p::message(&[
        entry("long.weixin.qq.com", long_target),
        entry("short.weixin.qq.com", short_target),
    ])
    .unwrap();
    let network = p::message(&[p::bytes(1, &host_list)]).unwrap();
    p::message(&[
        p::bytes(1, &p::uint(1, SERVICE_REDIRECT as u32 as u64)),
        p::bytes(5, &network),
    ])
    .unwrap()
}

/// Hand-assembled `0xbf` business response envelope header (not produced by
/// `business::pack`) with `return_code`, optional cookie, `cgi`, `encryption`,
/// and `payload`.
fn raw_bf_response(
    return_code: i32,
    cookie: &[u8],
    cgi: u16,
    encryption: u8,
    payload: &[u8],
) -> Vec<u8> {
    let mut tail = Vec::new();
    tail.extend_from_slice(&return_code.to_be_bytes());
    tail.extend_from_slice(&0u32.to_be_bytes());
    tail.extend_from_slice(cookie);
    tail.extend_from_slice(&p::varint(u64::from(cgi)));
    tail.extend_from_slice(&p::varint(payload.len() as u64));
    tail.extend_from_slice(&p::varint(payload.len() as u64));
    tail.extend_from_slice(&p::varint(0));
    tail.extend_from_slice(&p::varint(0));
    let header_len = (3 + tail.len()) as u16;
    let flags =
        (header_len << 2) | 2u16 | ((cookie.len() as u16) << 8) | (u16::from(encryption) << 12);
    let mut out = Vec::with_capacity(usize::from(header_len) + payload.len());
    out.push(0xbf);
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&tail);
    out.extend_from_slice(payload);
    out
}

struct Observed {
    long_host: String,
    short_host: String,
    cookie: Vec<u8>,
    key_version: u16,
    first_attempt: bool,
}

enum ScriptedReply {
    Decrypted(Vec<u8>),
    EnvelopeCertSwitch,
}

struct Scripted {
    region: u32,
    reply: ScriptedReply,
    cookie: Vec<u8>,
}

impl Scripted {
    fn decrypted(region: u32, plain: Vec<u8>, cookie: Vec<u8>) -> Self {
        Self {
            region,
            reply: ScriptedReply::Decrypted(plain),
            cookie,
        }
    }

    fn envelope_305(region: u32, cookie: Vec<u8>) -> Self {
        Self {
            region,
            reply: ScriptedReply::EnvelopeCertSwitch,
            cookie,
        }
    }
}

async fn run_script(
    initial_cert: PreloginCert,
    policy: PreloginPolicy,
    initial_cookie: &[u8],
    script: Vec<Scripted>,
) -> (Result<PreloginOutcome>, Vec<Observed>) {
    let mut queue = VecDeque::from(script);
    let mut seen = Vec::new();
    let outcome = execute_exchange(
        "long.weixin.qq.com",
        "short.weixin.qq.com",
        initial_cookie,
        initial_cert,
        policy,
        |attempt| {
            let next = queue
                .pop_front()
                .expect("unexpected extra prelogin attempt");
            let resolved = attempt.cert.resolve(next.region);
            let result = resolved.map(|profile| {
                seen.push(Observed {
                    long_host: attempt.long_host,
                    short_host: attempt.short_host,
                    cookie: attempt.cookie,
                    key_version: profile.version,
                    first_attempt: attempt.first_attempt,
                });
                match next.reply {
                    ScriptedReply::Decrypted(plain) => PreloginStep::Decrypted {
                        plain,
                        cookie: next.cookie,
                        key_version: profile.version,
                    },
                    ScriptedReply::EnvelopeCertSwitch => PreloginStep::EnvelopeCertSwitch {
                        cookie: next.cookie,
                        key_version: profile.version,
                    },
                }
            });
            async move { result }
        },
    )
    .await;
    assert!(queue.is_empty(), "scripted replies left unconsumed");
    (outcome, seen)
}

#[tokio::test]
async fn service_305_switches_region_one_cert_once_and_succeeds() {
    let (outcome, seen) = run_script(
        PreloginCert::region(false),
        PreloginPolicy::REDIRECT_AND_CERT_SWITCH,
        b"cookie-0",
        vec![
            Scripted::decrypted(1, base_reply(SERVICE_CERT_SWITCH), b"cookie-1".to_vec()),
            Scripted::decrypted(1, base_reply(0), vec![]),
        ],
    )
    .await;
    let outcome = outcome.unwrap();
    assert_eq!(outcome.code, 0);
    assert_eq!(
        outcome.key_version,
        business::REGION_ONE_ALTERNATE_CERT_VERSION
    );
    // Outcome returns the final step's raw outer cookie (empty here), while
    // the cert-switch resend received the non-empty cookie from the -305 reply.
    assert!(outcome.cookie.is_empty());
    assert_eq!(seen.len(), 2);
    assert_eq!(
        seen[0].key_version,
        business::REGION_ONE_PRIMARY_CERT_VERSION
    );
    assert!(seen[0].first_attempt);
    assert_eq!(seen[0].cookie, b"cookie-0");
    assert_eq!(
        seen[1].key_version,
        business::REGION_ONE_ALTERNATE_CERT_VERSION
    );
    assert!(!seen[1].first_attempt);
    assert_eq!(seen[1].cookie, b"cookie-1");
}

#[tokio::test]
async fn outer_envelope_305_switches_once_and_maps_exhausted_or_region_two_to_native_envelope() {
    let (outcome, seen) = run_script(
        PreloginCert::region(false),
        PreloginPolicy::REDIRECT_AND_CERT_SWITCH,
        b"cookie-0",
        vec![
            Scripted::envelope_305(1, b"env-cookie".to_vec()),
            Scripted::decrypted(1, base_reply(0), vec![]),
        ],
    )
    .await;
    let outcome = outcome.unwrap();
    assert_eq!(outcome.code, 0);
    assert_eq!(
        outcome.key_version,
        business::REGION_ONE_ALTERNATE_CERT_VERSION
    );
    assert!(outcome.cookie.is_empty());
    assert_eq!(seen.len(), 2);
    assert_eq!(
        seen[0].key_version,
        business::REGION_ONE_PRIMARY_CERT_VERSION
    );
    assert_eq!(
        seen[1].key_version,
        business::REGION_ONE_ALTERNATE_CERT_VERSION
    );
    assert_eq!(seen[1].cookie, b"env-cookie");

    let (outcome, seen) = run_script(
        PreloginCert::region(false),
        PreloginPolicy::REDIRECT_AND_CERT_SWITCH,
        b"",
        vec![
            Scripted::envelope_305(1, vec![]),
            Scripted::envelope_305(1, vec![]),
        ],
    )
    .await;
    let rejected = outcome
        .err()
        .unwrap()
        .downcast_ref::<ServiceRejected>()
        .copied()
        .unwrap();
    assert_eq!(
        rejected,
        ServiceRejected {
            service: Service::NativeEnvelope,
            code: SERVICE_CERT_SWITCH,
        }
    );
    assert_eq!(seen.len(), 2);

    let (outcome, seen) = run_script(
        PreloginCert::region(false),
        PreloginPolicy::REDIRECT_AND_CERT_SWITCH,
        b"",
        vec![Scripted::envelope_305(2, vec![])],
    )
    .await;
    let rejected = outcome
        .err()
        .unwrap()
        .downcast_ref::<ServiceRejected>()
        .copied()
        .unwrap();
    assert_eq!(
        rejected,
        ServiceRejected {
            service: Service::NativeEnvelope,
            code: SERVICE_CERT_SWITCH,
        }
    );
    assert_eq!(seen.len(), 1);
}

#[test]
fn decode_step_handles_outer_305_without_decrypting_empty_payload() {
    // 0xbf envelope carrying return_code = -305, empty payload, encryption = 0.
    let envelope = raw_bf_response(SERVICE_CERT_SWITCH, b"c1", 252, 0, &[]);
    let step = decode_step(
        &envelope,
        252,
        business::REGION_ONE_PRIMARY_CERT_VERSION,
        |_| unreachable!("outer -305 must not attempt Hybrid12 decryption"),
    )
    .unwrap();
    assert_eq!(
        step,
        PreloginStep::EnvelopeCertSwitch {
            cookie: b"c1".to_vec(),
            key_version: business::REGION_ONE_PRIMARY_CERT_VERSION,
        }
    );

    let other_error = raw_bf_response(-13, b"", 252, 12, &[]);
    let rejected = decode_step(
        &other_error,
        252,
        business::REGION_ONE_PRIMARY_CERT_VERSION,
        |_| unreachable!("non-zero outer return code must fail before decrypt"),
    )
    .unwrap_err()
    .downcast_ref::<ServiceRejected>()
    .copied()
    .unwrap();
    assert_eq!(
        rejected,
        ServiceRejected {
            service: Service::NativeEnvelope,
            code: -13,
        }
    );

    let ok_envelope = raw_bf_response(0, b"c2", 252, 12, b"cipher");
    let step = decode_step(
        &ok_envelope,
        252,
        business::REGION_ONE_ALTERNATE_CERT_VERSION,
        |payload| {
            assert_eq!(payload, b"cipher");
            Ok(b"plain".to_vec())
        },
    )
    .unwrap();
    assert_eq!(
        step,
        PreloginStep::Decrypted {
            plain: b"plain".to_vec(),
            cookie: b"c2".to_vec(),
            key_version: business::REGION_ONE_ALTERNATE_CERT_VERSION,
        }
    );
}

#[tokio::test]
async fn redirect_301_followed_by_305_switches_cert_on_redirected_region_one_host() {
    let (outcome, seen) = run_script(
        PreloginCert::region(false),
        PreloginPolicy::REDIRECT_AND_CERT_SWITCH,
        b"qr-cookie",
        vec![
            Scripted::decrypted(
                1,
                redirect_reply("mllong.weixin.qq.com", "mlshort.weixin.qq.com"),
                b"redir-cookie".to_vec(),
            ),
            Scripted::decrypted(1, base_reply(SERVICE_CERT_SWITCH), vec![]),
            Scripted::decrypted(1, base_reply(0), b"final-cookie".to_vec()),
        ],
    )
    .await;
    let outcome = outcome.unwrap();
    assert_eq!(outcome.code, 0);
    assert_eq!(outcome.long_host, "mllong.weixin.qq.com");
    assert_eq!(outcome.short_host, "mlshort.weixin.qq.com");
    assert_eq!(
        outcome.key_version,
        business::REGION_ONE_ALTERNATE_CERT_VERSION
    );
    assert_eq!(outcome.cookie, b"final-cookie");
    assert_eq!(seen.len(), 3);
    assert_eq!(seen[0].long_host, "long.weixin.qq.com");
    assert_eq!(seen[0].short_host, "short.weixin.qq.com");
    assert_eq!(
        seen[0].key_version,
        business::REGION_ONE_PRIMARY_CERT_VERSION
    );
    assert_eq!(seen[1].long_host, "mllong.weixin.qq.com");
    assert_eq!(seen[1].short_host, "mlshort.weixin.qq.com");
    assert_eq!(
        seen[1].key_version,
        business::REGION_ONE_PRIMARY_CERT_VERSION
    );
    assert_eq!(seen[1].cookie, b"redir-cookie");
    assert_eq!(seen[2].long_host, "mllong.weixin.qq.com");
    assert_eq!(seen[2].short_host, "mlshort.weixin.qq.com");
    assert_eq!(
        seen[2].key_version,
        business::REGION_ONE_ALTERNATE_CERT_VERSION
    );
    assert_eq!(seen[2].cookie, b"redir-cookie");
}

#[tokio::test]
async fn redirect_301_to_different_region_one_host_allows_one_cert_switch_on_new_host() {
    let (outcome, seen) = run_script(
        PreloginCert::region(false),
        PreloginPolicy::REDIRECT_AND_CERT_SWITCH,
        b"",
        vec![
            Scripted::decrypted(1, base_reply(SERVICE_CERT_SWITCH), vec![]),
            Scripted::decrypted(
                1,
                redirect_reply("szlong.weixin.qq.com", "szshort.weixin.qq.com"),
                b"sz-cookie".to_vec(),
            ),
            Scripted::decrypted(1, base_reply(SERVICE_CERT_SWITCH), vec![]),
            Scripted::decrypted(1, base_reply(0), vec![]),
        ],
    )
    .await;
    let outcome = outcome.unwrap();
    assert_eq!(outcome.code, 0);
    assert_eq!(outcome.long_host, "szlong.weixin.qq.com");
    assert_eq!(outcome.short_host, "szshort.weixin.qq.com");
    assert_eq!(
        outcome.key_version,
        business::REGION_ONE_PRIMARY_CERT_VERSION
    );
    assert_eq!(seen.len(), 4);
    assert_eq!(
        seen[0].key_version,
        business::REGION_ONE_PRIMARY_CERT_VERSION
    );
    assert_eq!(
        seen[1].key_version,
        business::REGION_ONE_ALTERNATE_CERT_VERSION
    );
    assert_eq!(seen[2].long_host, "szlong.weixin.qq.com");
    assert_eq!(
        seen[2].key_version,
        business::REGION_ONE_ALTERNATE_CERT_VERSION
    );
    assert_eq!(seen[3].long_host, "szlong.weixin.qq.com");
    assert_eq!(
        seen[3].key_version,
        business::REGION_ONE_PRIMARY_CERT_VERSION
    );

    // Repeated -305 on the redirected host still stops after one switch there.
    let (outcome, seen) = run_script(
        PreloginCert::region(false),
        PreloginPolicy::REDIRECT_AND_CERT_SWITCH,
        b"",
        vec![
            Scripted::decrypted(1, base_reply(SERVICE_CERT_SWITCH), vec![]),
            Scripted::decrypted(
                1,
                redirect_reply("szlong.weixin.qq.com", "szshort.weixin.qq.com"),
                vec![],
            ),
            Scripted::decrypted(1, base_reply(SERVICE_CERT_SWITCH), vec![]),
            Scripted::decrypted(1, base_reply(SERVICE_CERT_SWITCH), vec![]),
        ],
    )
    .await;
    let outcome = outcome.unwrap();
    assert_eq!(outcome.code, SERVICE_CERT_SWITCH);
    assert_eq!(seen.len(), 4);

    // A degenerate -301 back to the same host pair does not reset switched_cert.
    let (outcome, seen) = run_script(
        PreloginCert::region(false),
        PreloginPolicy::REDIRECT_AND_CERT_SWITCH,
        b"",
        vec![
            Scripted::decrypted(1, base_reply(SERVICE_CERT_SWITCH), vec![]),
            Scripted::decrypted(
                1,
                redirect_reply("long.weixin.qq.com", "short.weixin.qq.com"),
                vec![],
            ),
            Scripted::decrypted(1, base_reply(SERVICE_CERT_SWITCH), vec![]),
        ],
    )
    .await;
    let outcome = outcome.unwrap();
    assert_eq!(outcome.code, SERVICE_CERT_SWITCH);
    assert_eq!(seen.len(), 3);
}

#[tokio::test]
async fn service_305_before_redirect_301_to_region_two_still_uses_region_two_cert() {
    let (outcome, seen) = run_script(
        PreloginCert::region(false),
        PreloginPolicy::REDIRECT_AND_CERT_SWITCH,
        b"",
        vec![
            Scripted::decrypted(1, base_reply(SERVICE_CERT_SWITCH), vec![]),
            Scripted::decrypted(
                1,
                redirect_reply("sglong.wechat.com", "sgshort.wechat.com"),
                b"sg-cookie".to_vec(),
            ),
            Scripted::decrypted(2, base_reply(0), b"auth-cookie".to_vec()),
        ],
    )
    .await;
    let outcome = outcome.unwrap();
    assert_eq!(outcome.code, 0);
    assert_eq!(outcome.long_host, "sglong.wechat.com");
    assert_eq!(outcome.short_host, "sgshort.wechat.com");
    assert_eq!(outcome.key_version, business::REGION_TWO_CERT_VERSION);
    assert_eq!(seen.len(), 3);
    assert_eq!(
        seen[0].key_version,
        business::REGION_ONE_PRIMARY_CERT_VERSION
    );
    assert_eq!(
        seen[1].key_version,
        business::REGION_ONE_ALTERNATE_CERT_VERSION
    );
    assert_eq!(seen[2].key_version, business::REGION_TWO_CERT_VERSION);
}

#[tokio::test]
async fn service_305_can_switch_from_alternate_back_to_primary_region_one_cert() {
    let (outcome, seen) = run_script(
        PreloginCert::region(true),
        PreloginPolicy::REDIRECT_AND_CERT_SWITCH,
        b"",
        vec![
            Scripted::decrypted(1, base_reply(SERVICE_CERT_SWITCH), vec![]),
            Scripted::decrypted(1, base_reply(0), vec![]),
        ],
    )
    .await;
    let outcome = outcome.unwrap();
    assert_eq!(outcome.code, 0);
    assert_eq!(
        outcome.key_version,
        business::REGION_ONE_PRIMARY_CERT_VERSION
    );
    assert_eq!(seen.len(), 2);
    assert_eq!(
        seen[0].key_version,
        business::REGION_ONE_ALTERNATE_CERT_VERSION
    );
    assert_eq!(
        seen[1].key_version,
        business::REGION_ONE_PRIMARY_CERT_VERSION
    );
}

#[tokio::test]
async fn repeated_305_or_301_stops_after_one_retry_each() {
    let (outcome, seen) = run_script(
        PreloginCert::region(false),
        PreloginPolicy::REDIRECT_AND_CERT_SWITCH,
        b"",
        vec![
            Scripted::decrypted(1, base_reply(SERVICE_CERT_SWITCH), vec![]),
            Scripted::decrypted(1, base_reply(SERVICE_CERT_SWITCH), vec![]),
        ],
    )
    .await;
    let outcome = outcome.unwrap();
    assert_eq!(outcome.code, SERVICE_CERT_SWITCH);
    assert_eq!(seen.len(), 2);

    let (outcome, seen) = run_script(
        PreloginCert::region(false),
        PreloginPolicy::REDIRECT_AND_CERT_SWITCH,
        b"",
        vec![
            Scripted::decrypted(
                1,
                redirect_reply("mllong.weixin.qq.com", "mlshort.weixin.qq.com"),
                vec![],
            ),
            Scripted::decrypted(
                1,
                redirect_reply("shlong.weixin.qq.com", "shshort.weixin.qq.com"),
                vec![],
            ),
        ],
    )
    .await;
    let outcome = outcome.unwrap();
    assert_eq!(outcome.code, SERVICE_REDIRECT);
    assert_eq!(seen.len(), 2);
}

#[tokio::test]
async fn service_305_on_region_two_does_not_resend() {
    for initial in [
        PreloginCert::region(false),
        PreloginCert::Fixed(business::REGION_TWO_CERT_VERSION),
    ] {
        let (outcome, seen) = run_script(
            initial,
            PreloginPolicy::REDIRECT_AND_CERT_SWITCH,
            b"",
            vec![Scripted::decrypted(
                2,
                base_reply(SERVICE_CERT_SWITCH),
                vec![],
            )],
        )
        .await;
        let outcome = outcome.unwrap();
        assert_eq!(outcome.code, SERVICE_CERT_SWITCH);
        assert_eq!(outcome.key_version, business::REGION_TWO_CERT_VERSION);
        assert_eq!(seen.len(), 1);
    }
}

#[tokio::test]
async fn cert_switch_only_policy_flips_fixed_region_one_cert_and_refuses_redirect() {
    let (outcome, seen) = run_script(
        PreloginCert::Fixed(business::REGION_ONE_PRIMARY_CERT_VERSION),
        PreloginPolicy::CERT_SWITCH_ONLY,
        b"poll-cookie",
        vec![
            Scripted::decrypted(1, base_reply(SERVICE_CERT_SWITCH), vec![]),
            Scripted::decrypted(1, base_reply(0), vec![]),
        ],
    )
    .await;
    let outcome = outcome.unwrap();
    assert_eq!(outcome.code, 0);
    assert_eq!(
        outcome.key_version,
        business::REGION_ONE_ALTERNATE_CERT_VERSION
    );
    assert!(outcome.cookie.is_empty());
    assert_eq!(seen.len(), 2);
    assert_eq!(
        seen[0].key_version,
        business::REGION_ONE_PRIMARY_CERT_VERSION
    );
    assert_eq!(seen[0].cookie, b"poll-cookie");
    assert_eq!(
        seen[1].key_version,
        business::REGION_ONE_ALTERNATE_CERT_VERSION
    );
    // An empty outer cookie on -305 preserves the prior cookie for the resend.
    assert_eq!(seen[1].cookie, b"poll-cookie");

    let (outcome, seen) = run_script(
        PreloginCert::Fixed(business::REGION_ONE_ALTERNATE_CERT_VERSION),
        PreloginPolicy::CERT_SWITCH_ONLY,
        b"",
        vec![Scripted::decrypted(
            1,
            redirect_reply("mllong.weixin.qq.com", "mlshort.weixin.qq.com"),
            vec![],
        )],
    )
    .await;
    let outcome = outcome.unwrap();
    assert_eq!(outcome.code, SERVICE_REDIRECT);
    assert_eq!(
        outcome.key_version,
        business::REGION_ONE_ALTERNATE_CERT_VERSION
    );
    assert_eq!(seen.len(), 1);
}

#[tokio::test]
async fn empty_reply_cookies_stay_verbatim_without_retry_and_on_redirect() {
    let (outcome, seen) = run_script(
        PreloginCert::region(false),
        PreloginPolicy::REDIRECT_AND_CERT_SWITCH,
        b"initial-cookie",
        vec![Scripted::decrypted(1, base_reply(0), vec![])],
    )
    .await;
    let outcome = outcome.unwrap();
    assert_eq!(outcome.code, 0);
    assert!(outcome.cookie.is_empty());
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].cookie, b"initial-cookie");

    let (outcome, seen) = run_script(
        PreloginCert::region(false),
        PreloginPolicy::REDIRECT_AND_CERT_SWITCH,
        b"initial-cookie",
        vec![
            Scripted::decrypted(
                1,
                redirect_reply("mllong.weixin.qq.com", "mlshort.weixin.qq.com"),
                vec![],
            ),
            Scripted::decrypted(1, base_reply(0), vec![]),
        ],
    )
    .await;
    let outcome = outcome.unwrap();
    assert_eq!(outcome.code, 0);
    assert!(outcome.cookie.is_empty());
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].cookie, b"initial-cookie");
    assert!(seen[1].cookie.is_empty());
}

#[tokio::test]
async fn other_service_rejections_do_not_retry() {
    for code in [-13, -100, -2007, -2017] {
        let (outcome, seen) = run_script(
            PreloginCert::region(false),
            PreloginPolicy::REDIRECT_AND_CERT_SWITCH,
            b"",
            vec![Scripted::decrypted(1, base_reply(code), vec![])],
        )
        .await;
        let outcome = outcome.unwrap();
        assert_eq!(outcome.code, code);
        assert_eq!(seen.len(), 1);
    }
}

#[tokio::test]
async fn transport_or_guard_error_stops_exchange_without_retrying() {
    let mut attempts = Vec::new();
    let error = execute_exchange(
        "long.weixin.qq.com",
        "short.weixin.qq.com",
        b"",
        PreloginCert::region(false),
        PreloginPolicy::REDIRECT_AND_CERT_SWITCH,
        |attempt| {
            attempts.push((attempt.cert, attempt.first_attempt));
            async move {
                if attempt.first_attempt {
                    Ok(PreloginStep::Decrypted {
                        plain: base_reply(SERVICE_CERT_SWITCH),
                        cookie: vec![],
                        key_version: business::REGION_ONE_PRIMARY_CERT_VERSION,
                    })
                } else {
                    Err(anyhow::anyhow!("cancelled before resend"))
                }
            }
        },
    )
    .await
    .err()
    .unwrap();
    assert_eq!(error.to_string(), "cancelled before resend");
    assert_eq!(
        attempts,
        vec![
            (PreloginCert::region(false), true),
            (PreloginCert::region(true), false),
        ]
    );
}

#[test]
fn fixed_cert_resolves_pinned_version_verbatim_and_rejects_unknown_versions() {
    for version in [
        business::REGION_ONE_PRIMARY_CERT_VERSION,
        business::REGION_ONE_ALTERNATE_CERT_VERSION,
        business::REGION_TWO_CERT_VERSION,
    ] {
        assert_eq!(
            PreloginCert::Fixed(version).resolve(1).unwrap().version,
            version
        );
        assert_eq!(
            PreloginCert::Fixed(version).resolve(2).unwrap().version,
            version
        );
    }
    assert!(PreloginCert::Fixed(9999).resolve(1).is_err());
}

#[test]
fn login_attempt_accepts_all_three_pinned_business_key_versions() {
    let base = LoginAttempt {
        schema: 1,
        device: DeviceProfile {
            device_id: vec![1; 16],
            device_type: "UnifiedPCLinux synthetic x86_64".into(),
            client_version: -227271398,
        },
        computer_name: "synthetic".into(),
        qr_png: vec![1],
        width: 0,
        height: 0,
        created_at: 1000,
        expires_at: 1240,
        identifier: vec![1; 16],
        notify_key: vec![2; 16],
        cookie: vec![3; 15],
        key_version: business::REGION_ONE_PRIMARY_CERT_VERSION,
        long_host: "long.weixin.qq.com".into(),
        short_host: "short.weixin.qq.com".into(),
        status: LoginStatus::Pending,
        key_info: vec![],
        credential3: None,
        credential4: None,
        lan_upload_attempted: false,
        lan_challenge: None,
    };
    for version in [
        business::REGION_ONE_PRIMARY_CERT_VERSION,
        business::REGION_ONE_ALTERNATE_CERT_VERSION,
        business::REGION_TWO_CERT_VERSION,
    ] {
        let mut attempt = base.clone();
        attempt.key_version = version;
        attempt.validate_at(1100).unwrap();
    }
    for bad in [0, 10000, 10015, 50004] {
        let mut attempt = base.clone();
        attempt.key_version = bad;
        assert!(attempt.validate_at(1100).is_err());
    }
}
