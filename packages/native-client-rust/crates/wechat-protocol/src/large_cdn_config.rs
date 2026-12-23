use super::cdn_rules::{number, route_table, RouteQuery, MAX_BOOTSTRAP_BYTES};
#[cfg(test)]
use super::cdn_rules::{wire_u32, MAX_CONFIGS, MAX_RULES};
use super::{decode_cdn_config, CdnConfig};
use crate::{protobuf as p, AccountState};
use anyhow::{ensure, Result};
#[cfg(test)]
use std::net::Ipv4Addr;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LargeCdnRoute {
    Upload,
    Download,
    VideoDownload,
}

/// Decode the safe C2C routing table in an authenticated GetCDNDns response.
/// The safe CDN UIN belongs to that routing table and may differ from the account UIN.
pub fn decode_large_cdn_config(
    input: &[u8],
    account: &AccountState,
    route: LargeCdnRoute,
) -> Result<CdnConfig> {
    ensure!(
        input.len() <= MAX_BOOTSTRAP_BYTES,
        "CDN bootstrap too large"
    );
    // The normal group binds this authenticated response to the active account.
    // Its credentials are separate from the safe group's credentials.
    let normal = decode_cdn_config(input, account)?;
    let response = p::decode(input)?;
    let safe = p::decode(p::data(&response, 7)?)?;
    let version = number(&safe, 1)?;
    let uin = number(&safe, 2)?;
    ensure!(
        uin != 0 && version == normal.version,
        "Invalid safe CDN identity"
    );
    let safe_auth = p::unbuffer(p::data(&safe, 8)?)?;
    ensure!(
        !safe_auth.is_empty() && safe_auth.len() <= 65536,
        "Invalid safe CDN auth key"
    );
    // Uploadbig promotes routing type to 7, independently of the actual
    // request type. Video download retains actual type 4 and operation 2.
    let query = RouteQuery {
        biz: 1,
        app: 1,
        file_type: if route == LargeCdnRoute::VideoDownload {
            4
        } else {
            7
        },
        op: match route {
            LargeCdnRoute::Upload => 1,
            LargeCdnRoute::Download | LargeCdnRoute::VideoDownload => 2,
        },
    };
    let entry = route_table(&response, 6, (version, uin), account, query)?
        .ok_or_else(|| anyhow::anyhow!("No large-file CDN route"))?;
    // This transport implements the observed cleartext HTTP carrier on 443.
    ensure!(
        entry.ports.contains(&443),
        "CDN route does not advertise port 443"
    );
    Ok(entry.config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AuthSnapshot, DeviceProfile};

    const ACCOUNT_UIN: u32 = 123;
    const SAFE_UIN: u32 = 0xf1234567;

    fn state() -> AccountState {
        AccountState {
            schema: 1,
            device: DeviceProfile {
                device_id: vec![1; 16],
                device_type: "UnifiedPCLinux synthetic x86_64".into(),
                client_version: -227271398,
            },
            uin: ACCOUNT_UIN,
            own_username: "synthetic-user".into(),
            cookie: vec![5],
            session_key: vec![6; 16],
            request_key: vec![7; 24],
            response_key: vec![8; 24],
            auto_auth_key: vec![],
            key_info: vec![],
            database_password: vec![],
            auth_snapshot: AuthSnapshot::default(),
            long_host: "long.weixin.qq.com".into(),
            short_host: "short.weixin.qq.com".into(),
        }
    }

    fn rule(sequence: u32, biz: u32, app: u32, file: u32, op: u32, proid: u32) -> Vec<u8> {
        [sequence, biz, app, file, op, proid]
            .into_iter()
            .enumerate()
            .flat_map(|(i, value)| p::uint(i as u32 + 1, u64::from(value)))
            .collect()
    }

    fn config(id: u32, ip: [u8; 4], auth: &[u8]) -> Vec<u8> {
        [
            p::uint(1, u64::from(id)),
            p::uint(2, 1000 + u64::from(id)),
            p::int32(3, u32::from_le_bytes(ip) as i32),
            p::uint(7, 443),
            p::bytes(8, auth),
        ]
        .concat()
    }

    fn bootstrap(rules: &[Vec<u8>], configs: &[Vec<u8>]) -> Vec<u8> {
        let group = |uin| {
            [
                p::uint(1, 1),
                p::uint(2, u64::from(uin)),
                p::bytes(6, &p::bytes(1, b"8.8.8.8")),
                p::bytes(8, &p::buffer(&[7; 73])),
            ]
            .concat()
        };
        let table = [
            p::uint(1, 1),
            p::int32(2, SAFE_UIN as i32),
            p::uint(3, 1234),
            p::uint(4, 56),
            p::uint(5, 78),
            configs.iter().flat_map(|v| p::bytes(7, v)).collect(),
            rules.iter().flat_map(|v| p::bytes(8, v)).collect(),
        ]
        .concat();
        [
            p::bytes(1, &p::uint(1, 0)),
            p::bytes(2, &group(ACCOUNT_UIN)),
            p::bytes(7, &group(SAFE_UIN)),
            p::bytes(6, &p::buffer(&table)),
        ]
        .concat()
    }

    #[test]
    fn safe_identity_signed_ips_and_sequence_join_are_preserved() {
        let input = bootstrap(
            &[
                rule(12, 1, 0, 0, 0, 4),
                rule(2, 11, 0, 7, 0, 4),
                rule(3, 1, 0, 7, 1, 1),
            ],
            &[
                config(4, [9, 9, 9, 9], &[4; 73]),
                config(1, [8, 8, 8, 200], &[1; 73]),
            ],
        );
        let selected = decode_large_cdn_config(&input, &state(), LargeCdnRoute::Upload).unwrap();
        assert_eq!(selected.uin, u64::from(SAFE_UIN));
        assert_ne!(selected.uin, u64::from(ACCOUNT_UIN));
        assert_eq!(selected.front_id, 1001);
        assert_eq!(selected.auth_key, vec![1; 73]);
        assert_eq!(selected.server_ips, vec![Ipv4Addr::new(8, 8, 8, 200)]);
        let location = selected.location.unwrap();
        assert_eq!(location.province, 1234);
        assert_eq!(location.city, 56);
        assert_eq!(location.isp, 78);
        assert!(decode_cdn_config(&input, &state())
            .unwrap()
            .location
            .is_none());
        let fallback = decode_large_cdn_config(&input, &state(), LargeCdnRoute::Download).unwrap();
        assert_eq!(fallback.front_id, 1004);
    }

    #[test]
    fn malformed_tls_or_quic_values_never_fail_a_chat_route() {
        // An entry whose TLS flag (field 21) is a byte string, whose second
        // TLS flag (22) repeats, and whose QUIC versions (13) are a broken
        // packed list.
        let mut odd = config(1, [8, 8, 8, 8], &[1; 73]);
        odd.extend(p::bytes(21, b"x"));
        odd.extend(p::uint(22, 1));
        odd.extend(p::uint(22, 1));
        odd.extend(p::bytes(13, &[0x80]));
        let input = bootstrap(&[rule(1, 1, 0, 7, 0, 1)], &[odd]);
        let selected = decode_large_cdn_config(&input, &state(), LargeCdnRoute::Upload).unwrap();
        assert_eq!(selected.server_ips, vec![Ipv4Addr::new(8, 8, 8, 8)]);
    }

    #[test]
    fn non_winning_targetless_or_optional_predicate_rules_do_not_veto_valid_routes() {
        let configs = [config(1, [8, 8, 8, 8], &[1; 73])];
        let targetless = |seq, file, op| {
            let mut bytes = rule(seq, 1, 0, file, op, 1);
            bytes.truncate(bytes.len() - p::uint(6, 1).len());
            bytes
        };
        // Hand-written `svrkit.CDNRuleInfo` wire bytes (tags 1=0x08, 2=0x10,
        // 4=0x20, 6=0x30) not produced by our encoder:
        // - unrelated rule: seq=1, biz=1, file=4, omitting app/op/proid
        // - valid file rule: seq=2, biz=1, file=7, proid=1, omitting wildcard app/op
        let hand_unrelated = hex::decode("080110012004").unwrap();
        let hand_valid_file = hex::decode("0802100120073001").unwrap();
        let valid_file = rule(2, 1, 0, 7, 0, 1);
        for route in [LargeCdnRoute::Upload, LargeCdnRoute::Download] {
            for valid in [&valid_file, &hand_valid_file] {
                for other in [
                    hand_unrelated.clone(),
                    targetless(1, 4, 0),
                    targetless(3, 7, 0),
                    rule(1, 1, 0, 4, 0, 0),
                    rule(3, 1, 0, 7, 0, 0),
                ] {
                    for rules in [[other.clone(), valid.clone()], [valid.clone(), other]] {
                        let cfg =
                            decode_large_cdn_config(&bootstrap(&rules, &configs), &state(), route)
                                .unwrap();
                        assert_eq!(cfg.front_id, 1001);
                    }
                }
            }
            for broken in [
                targetless(1, 7, 0),
                targetless(2, 7, 0),
                rule(1, 1, 0, 7, 0, 0),
                rule(2, 1, 0, 7, 0, 0),
                [targetless(1, 4, 0), p::bytes(6, b"bad")].concat(),
                [rule(1, 1, 0, 4, 0, 1), p::uint(6, 2)].concat(),
                [targetless(1, 4, 0), p::uint(6, 1u64 << 32)].concat(),
                // Field 1 (sequence) remains required in `svrkit.CDNRuleInfo`.
                [p::uint(2, 1), p::uint(4, 4), p::uint(6, 1)].concat(),
            ] {
                for rules in [
                    [broken.clone(), valid_file.clone()],
                    [valid_file.clone(), broken],
                ] {
                    let data = bootstrap(&rules, &configs);
                    assert!(decode_large_cdn_config(&data, &state(), route).is_err());
                }
            }
        }
        // Safe-table video downloads (`file_type = 4`) also tolerate unrelated
        // targetless rules (such as an ordinary-file `file_type = 7` rule).
        let valid_video = rule(2, 1, 0, 4, 2, 1);
        for other in [
            targetless(1, 7, 0),
            targetless(3, 4, 2),
            rule(1, 1, 0, 7, 0, 0),
        ] {
            for rules in [
                [other.clone(), valid_video.clone()],
                [valid_video.clone(), other],
            ] {
                let cfg = decode_large_cdn_config(
                    &bootstrap(&rules, &configs),
                    &state(),
                    LargeCdnRoute::VideoDownload,
                )
                .unwrap();
                assert_eq!(cfg.front_id, 1001);
            }
        }
        assert!(decode_large_cdn_config(
            &bootstrap(&[targetless(1, 4, 2), valid_video], &configs),
            &state(),
            LargeCdnRoute::VideoDownload,
        )
        .is_err());
    }

    #[test]
    fn route_must_match_all_predicates_and_join_one_config() {
        let configs = [config(1, [8, 8, 8, 8], &[1; 73])];
        for candidate in [
            rule(1, 2, 0, 7, 0, 1),
            rule(1, 1, 2, 7, 0, 1),
            rule(1, 1, 0, 5, 0, 1),
            rule(1, 1, 0, 7, 2, 1),
            rule(1, 1, 0, 7, 0, 9),
        ] {
            assert!(decode_large_cdn_config(
                &bootstrap(&[candidate], &configs),
                &state(),
                LargeCdnRoute::Upload
            )
            .is_err());
        }
        let rules = [rule(1, 1, 0, 7, 0, 1), rule(1, 1, 0, 0, 0, 1)];
        assert!(decode_large_cdn_config(
            &bootstrap(&rules, &configs),
            &state(),
            LargeCdnRoute::Upload
        )
        .is_err());
        let duplicated = [configs[0].clone(), configs[0].clone()];
        assert!(decode_large_cdn_config(
            &bootstrap(&[rules[0].clone()], &duplicated),
            &state(),
            LargeCdnRoute::Upload
        )
        .is_err());
    }

    #[test]
    fn video_download_selects_type_four_without_file_seven_fallback() {
        let configs = [
            config(1, [8, 8, 8, 8], &[1; 73]),
            config(2, [9, 9, 9, 9], &[2; 73]),
        ];
        let input = bootstrap(&[rule(1, 1, 1, 7, 2, 1), rule(2, 1, 1, 4, 2, 2)], &configs);
        let video =
            decode_large_cdn_config(&input, &state(), LargeCdnRoute::VideoDownload).unwrap();
        let file = decode_large_cdn_config(&input, &state(), LargeCdnRoute::Download).unwrap();
        assert_eq!(video.front_id, 1002);
        assert_eq!(video.auth_key, vec![2; 73]);
        assert_eq!(file.front_id, 1001);
        for wrong in [rule(1, 1, 1, 7, 2, 1), rule(1, 1, 1, 4, 1, 1)] {
            assert!(decode_large_cdn_config(
                &bootstrap(&[wrong], &configs),
                &state(),
                LargeCdnRoute::VideoDownload
            )
            .is_err());
        }
    }

    #[test]
    fn routing_counts_authentication_and_future_predicates_are_limited() {
        let configs = [config(1, [8, 8, 8, 8], &[1; 73])];
        let valid = rule(3, 1, 0, 7, 0, 1);
        assert!(decode_large_cdn_config(
            &bootstrap(&vec![valid.clone(); MAX_RULES + 1], &configs),
            &state(),
            LargeCdnRoute::Upload
        )
        .is_err());
        assert!(decode_large_cdn_config(
            &bootstrap(
                std::slice::from_ref(&valid),
                &vec![configs[0].clone(); MAX_CONFIGS + 1]
            ),
            &state(),
            LargeCdnRoute::Upload
        )
        .is_err());
        let future = [valid.clone(), p::uint(7, 1)].concat();
        assert!(decode_large_cdn_config(
            &bootstrap(&[future], &configs),
            &state(),
            LargeCdnRoute::Upload
        )
        .is_err());
        for auth in [vec![], vec![1; 65537]] {
            assert!(decode_large_cdn_config(
                &bootstrap(
                    std::slice::from_ref(&valid),
                    &[config(1, [8, 8, 8, 8], &auth)]
                ),
                &state(),
                LargeCdnRoute::Upload
            )
            .is_err());
        }
        let excessive = vec![0; MAX_BOOTSTRAP_BYTES + 1];
        assert!(decode_large_cdn_config(&excessive, &state(), LargeCdnRoute::Upload).is_err());
    }

    #[test]
    fn routing_identity_and_raw_authentication_are_checked_independently() {
        let rules = [rule(3, 1, 0, 7, 0, 1)];
        let config = config(1, [8, 8, 8, 8], &[1; 73]);
        let response = bootstrap(&rules, &[config]);
        let fields = p::decode(&response).unwrap();
        let raw = p::unbuffer(p::data(&fields, 6).unwrap()).unwrap();
        let table = p::decode(&raw).unwrap();
        let altered_table = [
            p::uint(1, 1),
            p::uint(2, u64::from(SAFE_UIN - 1)),
            p::bytes(7, p::data(&table, 7).unwrap()),
            p::bytes(8, p::data(&table, 8).unwrap()),
        ]
        .concat();
        let altered = [
            p::bytes(1, p::data(&fields, 1).unwrap()),
            p::bytes(2, p::data(&fields, 2).unwrap()),
            p::bytes(7, p::data(&fields, 7).unwrap()),
            p::bytes(6, &p::buffer(&altered_table)),
        ]
        .concat();
        let error = decode_large_cdn_config(&altered, &state(), LargeCdnRoute::Upload)
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("routing identity mismatch"));
        // Route auth is raw bytes and may differ from the legacy safe group's
        // auth. Unwrapping it as another SKBuiltinBuffer would corrupt it.
        let selected = decode_large_cdn_config(&response, &state(), LargeCdnRoute::Upload).unwrap();
        assert_eq!(selected.auth_key, vec![1; 73]);
    }

    #[test]
    fn malformed_identity_wrappers_and_untrusted_endpoints_are_rejected() {
        let rules = [rule(3, 1, 0, 7, 0, 1)];
        let input = bootstrap(&rules, &[config(1, [8, 8, 8, 8], &[1; 73])]);
        let mut other = state();
        other.uin += 1;
        assert!(decode_large_cdn_config(&input, &other, LargeCdnRoute::Upload).is_err());
        for ip in [[127, 0, 0, 1], [10, 0, 0, 1], [192, 0, 2, 1]] {
            assert!(decode_large_cdn_config(
                &bootstrap(&rules, &[config(1, ip, &[1; 73])]),
                &state(),
                LargeCdnRoute::Upload
            )
            .is_err());
        }
        let fields = p::decode(&input).unwrap();
        for replacement in [
            p::bytes(1, &p::int32(1, -13)),
            p::bytes(6, &[p::uint(1, 1), p::bytes(2, b"")].concat()),
            p::bytes(7, &[p::uint(1, 1), p::uint(2, 99)].concat()),
        ] {
            let replacement_field = p::decode(&replacement).unwrap()[0].number;
            let altered = fields
                .iter()
                .filter(|f| f.number != replacement_field)
                .map(|f| {
                    p::bytes(
                        f.number,
                        match &f.value {
                            p::Value::Bytes(b) => b,
                            _ => unreachable!(),
                        },
                    )
                })
                .chain(std::iter::once(replacement))
                .flatten()
                .collect::<Vec<_>>();
            assert!(decode_large_cdn_config(&altered, &state(), LargeCdnRoute::Upload).is_err());
        }
        assert!(wire_u32(1u64 << 32).is_err());
    }

    #[test]
    fn location_defaults_match_protobuf_and_malformed_values_are_rejected() {
        let rules = [rule(3, 1, 0, 7, 0, 1)];
        let input = bootstrap(&rules, &[config(1, [8, 8, 8, 8], &[1; 73])]);
        let response = p::decode(&input).unwrap();
        let raw = p::unbuffer(p::data(&response, 6).unwrap()).unwrap();
        let table = p::decode(&raw).unwrap();
        let without_location = [
            p::uint(1, 1),
            p::int32(2, SAFE_UIN as i32),
            p::bytes(7, p::data(&table, 7).unwrap()),
            p::bytes(8, p::data(&table, 8).unwrap()),
        ]
        .concat();
        let replace_table = |location: &[u8]| {
            [
                p::bytes(1, p::data(&response, 1).unwrap()),
                p::bytes(2, p::data(&response, 2).unwrap()),
                p::bytes(7, p::data(&response, 7).unwrap()),
                p::bytes(
                    6,
                    &p::buffer(&[without_location.clone(), location.to_vec()].concat()),
                ),
            ]
            .concat()
        };
        let selected =
            decode_large_cdn_config(&replace_table(&[]), &state(), LargeCdnRoute::Upload).unwrap();
        let location = selected.location.unwrap();
        assert_eq!((location.province, location.city, location.isp), (0, 0, 0));
        for malformed in [
            p::uint(3, 1u64 << 32),
            p::bytes(4, b"invalid"),
            [p::uint(5, 1), p::uint(5, 2)].concat(),
        ] {
            assert!(decode_large_cdn_config(
                &replace_table(&malformed),
                &state(),
                LargeCdnRoute::Upload
            )
            .is_err());
        }
    }
}
