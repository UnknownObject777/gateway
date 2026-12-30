use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use gw_core::{ProjectClassification, RouteTrustLevel, WorkflowScene};
use gw_enterprise::{
    resolve_sub_role, AccessDecision, AccessRequest, CasbinGovernor, EgressMode, EgressModeInput,
    EnterpriseError, QuotaRule, RedisQuotaLedger, SqliteQuotaLedger,
};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

fn repo_config_path(file_name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("configs")
        .join(file_name)
}

async fn load_repo_governor() -> CasbinGovernor {
    CasbinGovernor::from_files(
        &repo_config_path("casbin_model.conf"),
        &repo_config_path("casbin_policy.csv"),
    )
    .await
    .expect("load repo casbin model & policy")
}

#[tokio::test]
async fn casbin_5tuple_enforces_architect_and_developer_egress_matrix() {
    let gov = load_repo_governor().await;

    for mode in [EgressMode::Direct, EgressMode::Pseudonymized] {
        let req = AccessRequest {
            sub_role: "architect".to_string(),
            proj_class: ProjectClassification::SecretL3,
            workflow_scene: WorkflowScene::Migration,
            target_trust: RouteTrustLevel::IntranetPrivate,
            egress_mode: mode,
        };
        assert_eq!(
            gov.authorize(&req).expect("authorize"),
            AccessDecision::Allow
        );
        gov.enforce(&req).expect("enforce allow");
    }

    for trust in [
        RouteTrustLevel::Verified3rd,
        RouteTrustLevel::UntrustedRelay,
    ] {
        let req = AccessRequest {
            sub_role: "architect".to_string(),
            proj_class: ProjectClassification::SecretL3,
            workflow_scene: WorkflowScene::Ask,
            target_trust: trust,
            egress_mode: EgressMode::Pseudonymized,
        };
        assert_eq!(
            gov.authorize(&req).expect("authorize"),
            AccessDecision::Deny
        );
        assert!(matches!(
            gov.enforce(&req),
            Err(EnterpriseError::Forbidden { .. })
        ));
    }

    for mode in [EgressMode::Direct, EgressMode::Pseudonymized] {
        let req = AccessRequest {
            sub_role: "developer".to_string(),
            proj_class: ProjectClassification::InternalL2,
            workflow_scene: WorkflowScene::Refactor,
            target_trust: RouteTrustLevel::Verified3rd,
            egress_mode: mode,
        };
        assert_eq!(
            gov.authorize(&req).expect("authorize"),
            AccessDecision::Allow
        );
    }

    let dev_l2_direct_untrusted = AccessRequest {
        sub_role: "developer".to_string(),
        proj_class: ProjectClassification::InternalL2,
        workflow_scene: WorkflowScene::Ask,
        target_trust: RouteTrustLevel::UntrustedRelay,
        egress_mode: EgressMode::Direct,
    };
    assert_eq!(
        gov.authorize(&dev_l2_direct_untrusted).expect("authorize"),
        AccessDecision::Deny
    );

    let dev_l2_pseudo_ask = AccessRequest {
        egress_mode: EgressMode::Pseudonymized,
        ..dev_l2_direct_untrusted
    };
    assert_eq!(
        gov.authorize(&dev_l2_pseudo_ask).expect("authorize"),
        AccessDecision::Allow
    );

    let dev_l2_pseudo_refactor = AccessRequest {
        workflow_scene: WorkflowScene::Refactor,
        ..dev_l2_pseudo_ask
    };
    assert_eq!(
        gov.authorize(&dev_l2_pseudo_refactor).expect("authorize"),
        AccessDecision::Deny
    );
}

#[tokio::test]
async fn casbin_5tuple_restricts_contractor_and_denies_secret_l3_to_non_architects() {
    let gov = load_repo_governor().await;

    let dev_l3 = AccessRequest {
        sub_role: "developer".to_string(),
        proj_class: ProjectClassification::SecretL3,
        workflow_scene: WorkflowScene::Ask,
        target_trust: RouteTrustLevel::IntranetPrivate,
        egress_mode: EgressMode::Direct,
    };
    assert_eq!(
        gov.authorize(&dev_l3).expect("authorize"),
        AccessDecision::Deny
    );

    let contractor_l1 = AccessRequest {
        sub_role: "contractor".to_string(),
        proj_class: ProjectClassification::PublicL1,
        workflow_scene: WorkflowScene::Refactor,
        target_trust: RouteTrustLevel::UntrustedRelay,
        egress_mode: EgressMode::Direct,
    };
    assert_eq!(
        gov.authorize(&contractor_l1).expect("authorize"),
        AccessDecision::Allow
    );

    let contractor_l2_ask = AccessRequest {
        sub_role: "contractor".to_string(),
        proj_class: ProjectClassification::InternalL2,
        workflow_scene: WorkflowScene::Ask,
        target_trust: RouteTrustLevel::Verified3rd,
        egress_mode: EgressMode::Direct,
    };
    assert_eq!(
        gov.authorize(&contractor_l2_ask).expect("authorize"),
        AccessDecision::Allow
    );

    for denied_scene in [WorkflowScene::Refactor, WorkflowScene::Migration] {
        let req = AccessRequest {
            workflow_scene: denied_scene,
            ..contractor_l2_ask.clone()
        };
        assert_eq!(
            gov.authorize(&req).expect("authorize"),
            AccessDecision::Deny
        );
    }

    let contractor_l2_untrusted = AccessRequest {
        target_trust: RouteTrustLevel::UntrustedRelay,
        egress_mode: EgressMode::Pseudonymized,
        ..contractor_l2_ask
    };
    assert_eq!(
        gov.authorize(&contractor_l2_untrusted).expect("authorize"),
        AccessDecision::Deny
    );

    let contractor_l3 = AccessRequest {
        sub_role: "contractor".to_string(),
        proj_class: ProjectClassification::SecretL3,
        workflow_scene: WorkflowScene::Ask,
        target_trust: RouteTrustLevel::IntranetPrivate,
        egress_mode: EgressMode::Direct,
    };
    assert_eq!(
        gov.authorize(&contractor_l3).expect("authorize"),
        AccessDecision::Deny
    );
}

#[test]
fn egress_mode_and_sub_role_resolution_enforce_switch_orthogonality() {
    assert_eq!(
        EgressMode::resolve(EgressModeInput {
            enterprise_enabled: true,
            pseudonymization_enabled: true,
            pattern_count: 0,
            outbound_pass_executed: true,
        }),
        EgressMode::Direct
    );
    assert_eq!(
        EgressMode::resolve(EgressModeInput {
            enterprise_enabled: false,
            pseudonymization_enabled: true,
            pattern_count: 5,
            outbound_pass_executed: true,
        }),
        EgressMode::Direct
    );
    assert_eq!(
        EgressMode::resolve(EgressModeInput {
            enterprise_enabled: true,
            pseudonymization_enabled: false,
            pattern_count: 5,
            outbound_pass_executed: true,
        }),
        EgressMode::Direct
    );
    assert_eq!(
        EgressMode::resolve(EgressModeInput {
            enterprise_enabled: true,
            pseudonymization_enabled: true,
            pattern_count: 5,
            outbound_pass_executed: false,
        }),
        EgressMode::Direct
    );
    assert_eq!(
        EgressMode::resolve(EgressModeInput {
            enterprise_enabled: true,
            pseudonymization_enabled: true,
            pattern_count: 5,
            outbound_pass_executed: true,
        }),
        EgressMode::Pseudonymized
    );

    assert_eq!(
        resolve_sub_role(true, Some("architect"), "developer").expect("oidc role"),
        "architect"
    );
    assert!(matches!(
        resolve_sub_role(true, None, "developer"),
        Err(EnterpriseError::Unauthorized(_))
    ));
    assert_eq!(
        resolve_sub_role(false, None, "developer").expect("static default role"),
        "developer"
    );
    assert!(matches!(
        resolve_sub_role(false, None, "   "),
        Err(EnterpriseError::InvalidConfig(_))
    ));
}

#[tokio::test]
async fn quota_ledger_decouples_from_casbin_authorize_and_enforces_token_cap() {
    let model_str = include_str!("../../../configs/casbin_model.conf");
    let policy_str = include_str!("../../../configs/casbin_policy.csv");
    let gov = CasbinGovernor::from_model_and_policy_str(model_str, policy_str)
        .await
        .expect("in-memory casbin");

    let ledger = SqliteQuotaLedger::open_in_memory(vec![QuotaRule {
        role: "developer".to_string(),
        classification: ProjectClassification::InternalL2,
        scene: Some(WorkflowScene::Refactor),
        window_seconds: 60,
        max_tokens: Some(1_000),
        max_cost_usd: Some(0.50),
    }])
    .expect("in-memory sqlite quota ledger");

    let req = AccessRequest {
        sub_role: "developer".to_string(),
        proj_class: ProjectClassification::InternalL2,
        workflow_scene: WorkflowScene::Refactor,
        target_trust: RouteTrustLevel::Verified3rd,
        egress_mode: EgressMode::Direct,
    };
    for _ in 0..32 {
        assert_eq!(
            gov.authorize(&req).expect("authorize"),
            AccessDecision::Allow
        );
    }
    assert_eq!(
        ledger.snapshot(10_000).await.expect("snap0")[0].used_tokens,
        0
    );

    ledger
        .check_budget(
            "developer",
            ProjectClassification::InternalL2,
            WorkflowScene::Refactor,
            1_000,
            10_000,
        )
        .await
        .expect("dry check exact max_tokens (1000 <= 1000) when used_tokens == 0");
    assert_eq!(
        ledger.snapshot(10_000).await.expect("snap dry")[0].used_tokens,
        0
    );

    ledger
        .commit_usage(
            "developer",
            ProjectClassification::InternalL2,
            WorkflowScene::Refactor,
            600,
            0.20,
            10_000,
        )
        .await
        .expect("commit 1");

    let tok_err = ledger
        .check_budget(
            "developer",
            ProjectClassification::InternalL2,
            WorkflowScene::Refactor,
            450,
            20_000,
        )
        .await
        .expect_err("must exceed token budget");
    assert!(matches!(
        tok_err,
        EnterpriseError::QuotaExceeded {
            used_tokens: 600,
            requested_tokens: 450,
            max_tokens: Some(1_000),
            ..
        }
    ));
}

#[tokio::test]
async fn quota_ledger_enforces_rolling_usd_cap_and_window_expiry_reset() {
    let temp = TempDir::new().expect("tempdir");
    let db_path = temp.path().join("quota.db");
    let ledger = SqliteQuotaLedger::open(
        &db_path,
        vec![
            QuotaRule {
                role: "developer".to_string(),
                classification: ProjectClassification::InternalL2,
                scene: Some(WorkflowScene::Refactor),
                window_seconds: 60,
                max_tokens: Some(1_000),
                max_cost_usd: Some(0.50),
            },
            QuotaRule {
                role: "developer".to_string(),
                classification: ProjectClassification::InternalL2,
                scene: None,
                window_seconds: 300,
                max_tokens: Some(5_000),
                max_cost_usd: Some(1.00),
            },
        ],
    )
    .expect("open sqlite quota ledger");

    ledger
        .commit_usage(
            "developer",
            ProjectClassification::InternalL2,
            WorkflowScene::Refactor,
            600,
            0.20,
            10_000,
        )
        .await
        .expect("commit 1");
    ledger
        .commit_usage(
            "developer",
            ProjectClassification::InternalL2,
            WorkflowScene::Refactor,
            300,
            0.35,
            20_000,
        )
        .await
        .expect("commit 2");

    let cost_err = ledger
        .check_budget(
            "developer",
            ProjectClassification::InternalL2,
            WorkflowScene::Refactor,
            10,
            25_000,
        )
        .await
        .expect_err("must exceed cost budget");
    assert!(matches!(cost_err, EnterpriseError::QuotaExceeded { .. }));

    let snap_80s = ledger.snapshot(80_001).await.expect("snap 80s");
    assert_eq!(snap_80s[0].used_tokens, 0);
    assert!((snap_80s[0].used_cost_usd - 0.0).abs() < 1e-9);
    assert_eq!(snap_80s[1].used_tokens, 900);
    assert!((snap_80s[1].used_cost_usd - 0.55).abs() < 1e-9);

    ledger
        .check_budget(
            "developer",
            ProjectClassification::InternalL2,
            WorkflowScene::Refactor,
            500,
            80_001,
        )
        .await
        .expect("60s window reset allows request again");

    assert!(
        RedisQuotaLedger::connect("not-a-redis-url", "gw:quota", vec![])
            .await
            .is_err()
    );
}

#[tokio::test]
async fn quota_ledger_trims_rule_role_and_rejects_exhausted_usd_budget_at_zero_prompt_tokens() {
    let ledger = SqliteQuotaLedger::open_in_memory(vec![QuotaRule {
        role: "  developer  ".to_string(),
        classification: ProjectClassification::InternalL2,
        scene: Some(WorkflowScene::Ask),
        window_seconds: 60,
        max_tokens: Some(10_000),
        max_cost_usd: Some(0.50),
    }])
    .expect("in-memory sqlite quota ledger");

    assert_eq!(ledger.rules()[0].role, "developer");

    ledger
        .commit_usage(
            "developer",
            ProjectClassification::InternalL2,
            WorkflowScene::Ask,
            100,
            0.50,
            1_000,
        )
        .await
        .expect("commit exact usd cap");

    let zero_tok_err = ledger
        .check_budget(
            "developer",
            ProjectClassification::InternalL2,
            WorkflowScene::Ask,
            0,
            2_000,
        )
        .await
        .expect_err("exhausted USD budget must reject even when estimated_prompt_tokens == 0");
    assert!(matches!(
        zero_tok_err,
        EnterpriseError::QuotaExceeded {
            requested_tokens: 0,
            ..
        }
    ));
}

#[tokio::test]
async fn quota_ledger_rejects_exhausted_token_budget_at_zero_prompt_tokens() {
    let ledger = SqliteQuotaLedger::open_in_memory(vec![QuotaRule {
        role: "developer".to_string(),
        classification: ProjectClassification::InternalL2,
        scene: Some(WorkflowScene::Ask),
        window_seconds: 60,
        max_tokens: Some(1_000),
        max_cost_usd: Some(0.50),
    }])
    .expect("in-memory sqlite quota ledger");

    ledger
        .commit_usage(
            "developer",
            ProjectClassification::InternalL2,
            WorkflowScene::Ask,
            1_000,
            0.10,
            1_000,
        )
        .await
        .expect("commit exact token cap while cost remains below max_cost_usd");

    let exhausted_tok_err = ledger
        .check_budget(
            "developer",
            ProjectClassification::InternalL2,
            WorkflowScene::Ask,
            0,
            2_000,
        )
        .await
        .expect_err("exhausted token budget must reject estimated_prompt_tokens == 0");
    assert!(matches!(
        exhausted_tok_err,
        EnterpriseError::QuotaExceeded {
            used_tokens: 1_000,
            requested_tokens: 0,
            max_tokens: Some(1_000),
            ..
        }
    ));

    assert!(matches!(
        SqliteQuotaLedger::open_in_memory(vec![QuotaRule {
            role: "developer".to_string(),
            classification: ProjectClassification::InternalL2,
            scene: None,
            window_seconds: 60,
            max_tokens: None,
            max_cost_usd: None,
        }]),
        Err(EnterpriseError::InvalidConfig(_))
    ));
}

#[derive(Default)]
struct FakeRedisZsets {
    zsets: BTreeMap<String, BTreeMap<String, i64>>,
}

async fn read_resp_array<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
) -> std::io::Result<Option<Vec<String>>> {
    let mut header = String::new();
    let n = reader.read_line(&mut header).await?;
    if n == 0 {
        return Ok(None);
    }
    let count: usize = header
        .trim()
        .strip_prefix('*')
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let mut items = Vec::with_capacity(count);
    for _ in 0..count {
        let mut len_line = String::new();
        reader.read_line(&mut len_line).await?;
        let byte_len: usize = len_line
            .trim()
            .strip_prefix('$')
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let mut buf = vec![0_u8; byte_len];
        reader.read_exact(&mut buf).await?;
        let mut crlf = [0_u8; 2];
        reader.read_exact(&mut crlf).await?;
        items.push(String::from_utf8_lossy(&buf).into_owned());
    }
    Ok(Some(items))
}

async fn spawn_fake_redis_zset_server() -> (String, Arc<Mutex<FakeRedisZsets>>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind fake redis");
    let addr = listener.local_addr().expect("local addr");
    let store = Arc::new(Mutex::new(FakeRedisZsets::default()));
    let store_clone = Arc::clone(&store);

    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let conn_store = Arc::clone(&store_clone);
            tokio::spawn(async move {
                let (rd, mut wr) = socket.into_split();
                let mut reader = BufReader::new(rd);
                while let Ok(Some(args)) = read_resp_array(&mut reader).await {
                    if args.is_empty() {
                        continue;
                    }
                    let cmd = args[0].to_ascii_uppercase();
                    let reply = match cmd.as_str() {
                        "HELLO" => "-ERR unknown command 'HELLO'\r\n".to_string(),
                        "PING" => "+PONG\r\n".to_string(),
                        "EVAL" => {
                            let script = &args[1];
                            let num_keys: usize = args[2].parse().unwrap_or(0);
                            let keys = &args[3..3 + num_keys];
                            let argv = &args[3 + num_keys..];
                            let mut guard = conn_store.lock().expect("fake redis lock");
                            if script.contains("ZADD") {
                                let now_ms: i64 = argv[0].parse().unwrap_or(0);
                                let prune_before: i64 = argv[1].parse().unwrap_or(0);
                                let member = &argv[3];
                                for k in keys {
                                    let bucket = guard.zsets.entry(k.clone()).or_default();
                                    bucket.insert(member.clone(), now_ms);
                                    if prune_before > 0 {
                                        bucket.retain(|_, score| *score > prune_before);
                                    }
                                }
                                ":1\r\n".to_string()
                            } else {
                                let cutoff_ms: i64 = argv[0].parse().unwrap_or(0);
                                let mut total_tok = 0_u64;
                                let mut total_cost = 0.0_f64;
                                if let Some(bucket) = guard.zsets.get(&keys[0]) {
                                    for (member, score) in bucket {
                                        if *score > cutoff_ms {
                                            let mut parts = member.splitn(3, ':');
                                            let _uuid = parts.next();
                                            let tok = parts
                                                .next()
                                                .and_then(|s| s.parse::<u64>().ok())
                                                .unwrap_or(0);
                                            let cost = parts
                                                .next()
                                                .and_then(|s| s.parse::<f64>().ok())
                                                .unwrap_or(0.0);
                                            total_tok += tok;
                                            total_cost += cost;
                                        }
                                    }
                                }
                                let tok_s = total_tok.to_string();
                                let cost_s = format!("{total_cost:.12}");
                                format!(
                                    "*2\r\n${}\r\n{tok_s}\r\n${}\r\n{cost_s}\r\n",
                                    tok_s.len(),
                                    cost_s.len()
                                )
                            }
                        }
                        _ => "+OK\r\n".to_string(),
                    };
                    if wr.write_all(reply.as_bytes()).await.is_err() {
                        break;
                    }
                }
            });
        }
    });

    (format!("redis://{addr}/"), store)
}

#[tokio::test]
async fn multi_instance_redis_quota_ledgers_generate_unique_uuid_zset_members() {
    let (redis_url, store) = spawn_fake_redis_zset_server().await;
    let rules = vec![QuotaRule {
        role: "developer".to_string(),
        classification: ProjectClassification::InternalL2,
        scene: Some(WorkflowScene::Refactor),
        window_seconds: 60,
        max_tokens: Some(1_000),
        max_cost_usd: Some(1.00),
    }];

    // Simulate two horizontal replicas (or a restarted process) connecting independently
    // and committing identical `(tokens, cost_usd, now_ms)` events at the exact same timestamp.
    let replica_a = RedisQuotaLedger::connect(&redis_url, "gw:quota", rules.clone())
        .await
        .expect("connect replica A");
    let replica_b = RedisQuotaLedger::connect(&redis_url, "gw:quota", rules)
        .await
        .expect("connect replica B");

    replica_a
        .commit_usage(
            "developer",
            ProjectClassification::InternalL2,
            WorkflowScene::Refactor,
            400,
            0.30,
            50_000,
        )
        .await
        .expect("commit replica A");
    replica_b
        .commit_usage(
            "developer",
            ProjectClassification::InternalL2,
            WorkflowScene::Refactor,
            400,
            0.30,
            50_000,
        )
        .await
        .expect("commit replica B");

    {
        let guard = store.lock().expect("inspect fake redis store");
        let bucket = guard
            .zsets
            .get("gw:quota:developer:internal_L2:scene:refactor")
            .expect("scene bucket present");
        assert_eq!(
            bucket.len(),
            2,
            "UUIDv4 ZSET member prefixes must prevent replica/restart ZADD overwrites"
        );
        for member in bucket.keys() {
            let uuid_prefix = member.split(':').next().expect("uuid prefix");
            assert_eq!(uuid_prefix.len(), 32);
            assert!(uuid_prefix.bytes().all(|b| b.is_ascii_hexdigit()));
        }
    }

    let snap = replica_a.snapshot(50_000).await.expect("redis snapshot");
    assert_eq!(snap[0].used_tokens, 800);
    assert!((snap[0].used_cost_usd - 0.60).abs() < 1e-9);

    let err = replica_b
        .check_budget(
            "developer",
            ProjectClassification::InternalL2,
            WorkflowScene::Refactor,
            250,
            55_000,
        )
        .await
        .expect_err("combined 800 + 250 > 1000 must trigger QuotaExceeded");
    assert!(matches!(
        err,
        EnterpriseError::QuotaExceeded {
            used_tokens: 800,
            requested_tokens: 250,
            max_tokens: Some(1_000),
            ..
        }
    ));
}
