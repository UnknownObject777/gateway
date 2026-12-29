use std::sync::Arc;

use gw_core::{ActiveTier, HarnessPolicy, ProjectClassification, WorkflowScene};
use gw_proxy::BenchRunnerHook;
use gw_vault::SecretRedactor;
use tempfile::TempDir;

use super::*;

#[test]
fn bench_suite_parses_canonical_ids_fail_closed() {
    assert_eq!(BenchSuite::parse_str("all").expect("all"), BenchSuite::All);
    assert_eq!(
        BenchSuite::parse_str("triage").expect("triage"),
        BenchSuite::Triage
    );
    assert_eq!(
        BenchSuite::parse_str("exp-a").expect("exp-a"),
        BenchSuite::ExpA
    );
    assert_eq!(
        BenchSuite::parse_str("exp-b").expect("exp-b"),
        BenchSuite::ExpB
    );
    assert_eq!(
        BenchSuite::parse_str("exp-c").expect("exp-c"),
        BenchSuite::ExpC
    );
    assert!(BenchSuite::parse_str("EXP-A").is_err());
    assert!(BenchSuite::parse_str("unknown").is_err());
}

#[test]
fn triage_classifier_infers_scenes_signals_classifications_and_timeout_fail_open() {
    let classifier = TriageClassifier::new().expect("compile triage regexes");

    let tutor_in = ObservableTriageInput {
        id: "s_tutor".to_string(),
        text_excerpt: "/eli5 讲讲原理：为什么 Prefix Cache 需要静态前缀桶？".to_string(),
        title: None,
        workspace: None,
        raw_char_len: Some(42),
        secret_hits: Some(0),
        session_classification_hint: None,
    };
    let tutor_out = classifier.classify(&tutor_in);
    assert!(!tutor_out.timed_out_fail_open);
    assert_eq!(tutor_out.record.signal_type, SignalType::HumanTurn);
    assert_eq!(
        tutor_out.record.classification,
        ProjectClassification::PublicL1
    );
    assert_eq!(tutor_out.record.workflow_scene, WorkflowScene::Tutor);
    assert_eq!(tutor_out.record.harness_lock, HarnessPolicy::LockFileEdit);
    assert_eq!(
        tutor_out.record.recommended_tier,
        RecommendedTier::FlashGuided
    );
    assert_eq!(tutor_out.requested_active_tier, ActiveTier::FlashGuided);

    let review_in = ObservableTriageInput {
        id: "s_review".to_string(),
        text_excerpt:
            "请帮我审查 AGENTS.md 规范与 [GATEWAY_REDACTED_SECRET] 脱敏逻辑，为什么还是报错？"
                .to_string(),
        title: Some("Security Audit".to_string()),
        workspace: Some("ssh-remote+<PRIVATE_IP>/repo".to_string()),
        raw_char_len: Some(5200),
        secret_hits: Some(1),
        session_classification_hint: None,
    };
    let review_out = classifier.classify(&review_in);
    assert_eq!(review_out.record.workflow_scene, WorkflowScene::Review);
    assert_eq!(review_out.record.harness_lock, HarnessPolicy::LockFileEdit);
    assert_eq!(
        review_out.record.classification,
        ProjectClassification::InternalL2
    );
    assert_eq!(
        review_out.record.recommended_tier,
        RecommendedTier::PrivateElastic
    );
    assert!(review_out
        .record
        .guard_signals
        .contains(&GuardSignal::FoldableLog));
    assert!(review_out
        .record
        .guard_signals
        .contains(&GuardSignal::ThrashingOrPushback));
    assert!(review_out
        .record
        .guard_signals
        .contains(&GuardSignal::SecretHit));
    assert!(review_out
        .record
        .guard_signals
        .contains(&GuardSignal::SkillCandidate));
}

#[test]
fn triage_classifier_handles_secret_l3_and_timeout_fail_open_fallback() {
    let classifier = TriageClassifier::new().expect("compile triage regexes");

    let secret_in = ObservableTriageInput {
        id: "s_l3".to_string(),
        text_excerpt: "[SUBAGENT] [SYNTHETIC_SECRET_L3] 迁移核心涉密数据库协议 adapter 到新架构"
            .to_string(),
        title: None,
        workspace: Some("airgap-secret-vault".to_string()),
        raw_char_len: Some(180),
        secret_hits: Some(0),
        session_classification_hint: None,
    };
    let secret_out = classifier.classify(&secret_in);
    assert_eq!(secret_out.record.signal_type, SignalType::SubagentTurn);
    assert_eq!(
        secret_out.record.classification,
        ProjectClassification::SecretL3
    );
    assert_eq!(secret_out.record.workflow_scene, WorkflowScene::Migration);
    assert_eq!(
        secret_out.record.harness_lock,
        HarnessPolicy::AllowScopedWrite
    );
    assert_eq!(
        secret_out.record.recommended_tier,
        RecommendedTier::PrivateElastic
    );

    let timed_out = classifier.classify_with_timeout(&secret_in, 10, 25);
    assert!(timed_out.timed_out_fail_open);
    assert_eq!(timed_out.record.signal_type, SignalType::HumanTurn);
    assert_eq!(
        timed_out.record.classification,
        ProjectClassification::InternalL2
    );
    assert_eq!(timed_out.record.workflow_scene, WorkflowScene::Refactor);
    assert_eq!(
        timed_out.record.harness_lock,
        HarnessPolicy::AllowScopedWrite
    );
    assert_eq!(
        timed_out.record.recommended_tier,
        RecommendedTier::PrivateElastic
    );
    assert_eq!(timed_out.record.guard_signals, Vec::<GuardSignal>::new());
}

#[tokio::test]
async fn triage_replay_synthetic_golden_100_meets_l3_thresholds_and_fail_open_observability() {
    let temp = TempDir::new().expect("tempdir");
    let empty_l2 = temp.path().join("empty_baseline.json");
    std::fs::write(&empty_l2, "{}").expect("write empty l2");

    let dataset = synthetic_golden_dataset();
    assert_eq!(dataset.len(), 100);
    let syn_path = temp.path().join("synthetic.jsonl");
    let lines: Vec<String> = dataset
        .iter()
        .map(|(obs, gt)| {
            serde_json::json!({
                "id": obs.id,
                "text_excerpt": obs.text_excerpt,
                "title": obs.title,
                "workspace": obs.workspace,
                "raw_char_len": obs.raw_char_len,
                "secret_hits": obs.secret_hits,
                "signal_type": gt.signal_type,
                "classification": gt.classification,
                "workflow_scene": gt.workflow_scene,
                "harness_lock": gt.harness_lock,
                "recommended_tier": gt.recommended_tier,
                "guard_signals": gt.guard_signals,
                "human_label_scene": gt.human_label_scene.map_or("", WorkflowScene::as_header_value),
                "human_label_tier": gt.human_label_tier.map_or("", RecommendedTier::as_str),
            })
            .to_string()
        })
        .collect();
    std::fs::write(&syn_path, lines.join("\n")).expect("write synthetic jsonl");

    let redactor = Arc::new(SecretRedactor::new());
    let cfg = BenchConfig {
        suite: BenchSuite::Triage,
        dataset_path: Some(syn_path),
        l2_baseline_path: Some(empty_l2),
        ..BenchConfig::default()
    };
    let report = run_bench(&cfg, &redactor)
        .await
        .expect("run synthetic triage replay")
        .triage_replay
        .expect("triage_replay present");

    assert_eq!(report.total_samples, 100);
    assert!((report.structured_success_rate - 1.0).abs() < f64::EPSILON);
    assert_eq!(report.fail_open_count, 0);
    assert!(report.scene_agreement_rate >= 0.90);
    assert!(report.tier_agreement_rate >= 0.90);
    assert!(report.prefix_cache_hit_rate > 0.50);
    assert!(!report.l2_baseline_present);
    assert_eq!(report.samples.len(), 12);

    let valid_l2 = temp.path().join("valid_baseline.json");
    std::fs::write(
        &valid_l2,
        r#"{"tokens": {"prefix_cache_hit_ratio": 0.7000}}"#,
    )
    .expect("write valid l2");
    let report_l2 = run_bench(
        &BenchConfig {
            l2_baseline_path: Some(valid_l2),
            ..cfg.clone()
        },
        &redactor,
    )
    .await
    .expect("run with l2")
    .triage_replay
    .expect("triage_replay present");
    assert!(report_l2.l2_baseline_present);
    assert!(
        (report_l2.prefix_cache_hit_rate_delta_vs_l2 - (report_l2.prefix_cache_hit_rate - 0.7000))
            .abs()
            < 1e-3
    );

    let timeout_report = run_bench(
        &BenchConfig {
            triage_timeout_ms: 5,
            simulated_triage_delay_ms: 20,
            ..cfg
        },
        &redactor,
    )
    .await
    .expect("run timeout fail-open replay")
    .triage_replay
    .expect("triage_replay present");
    assert_eq!(timeout_report.fail_open_count, 100);
    assert!((timeout_report.structured_success_rate - 1.0).abs() < f64::EPSILON);

    let missing_cfg = BenchConfig {
        suite: BenchSuite::Triage,
        dataset_path: Some(temp.path().join("does_not_exist.jsonl")),
        ..BenchConfig::default()
    };
    assert!(run_bench(&missing_cfg, &redactor).await.is_err());
}

#[tokio::test]
async fn experiments_a_b_c_and_in_process_runner_pass_all_hard_redlines_without_polluting_redactor()
{
    let caller_redactor = Arc::new(SecretRedactor::new());

    let exp_a = run_bench(
        &BenchConfig {
            suite: BenchSuite::ExpA,
            ..BenchConfig::default()
        },
        &caller_redactor,
    )
    .await
    .expect("run exp-a")
    .experiment_a
    .expect("exp-a report");
    assert!(exp_a.tasks_total >= 10);
    assert!(
        exp_a.gateway_completion_rate > exp_a.direct_completion_rate,
        "exp_a={exp_a:?}"
    );
    assert!((exp_a.valid_tool_call_rate - 1.0).abs() < f64::EPSILON);
    assert!(exp_a.prefix_cache_hit_rate > 0.50);
    assert!(exp_a.gateway_cost_usd < exp_a.direct_cost_usd);
    assert!(exp_a.total_cost_usd_delta < 0.0);

    let exp_b = run_bench(
        &BenchConfig {
            suite: BenchSuite::ExpB,
            ..BenchConfig::default()
        },
        &caller_redactor,
    )
    .await
    .expect("run exp-b")
    .experiment_b
    .expect("exp-b report");
    assert_eq!(exp_b.tasks_total, 10);
    assert!(
        exp_b.gateway_auto_completion_rate > exp_b.direct_auto_completion_rate,
        "exp_b={exp_b:?}"
    );
    assert!(exp_b.gateway_hir_per_10_tasks < exp_b.direct_hir_per_10_tasks);
    assert_eq!(exp_b.malformed_sse_recovered_count, 3);
    assert_eq!(exp_b.failover_recoveries, 3);
    assert_eq!(exp_b.spot_escalation_recoveries, 3);

    let exp_c = run_bench(
        &BenchConfig {
            suite: BenchSuite::ExpC,
            concurrency: 64,
            ..BenchConfig::default()
        },
        &caller_redactor,
    )
    .await
    .expect("run exp-c 64x")
    .experiment_c
    .expect("exp-c report");
    assert_eq!(exp_c.concurrency, 64);
    assert_eq!(exp_c.total_requests, 128);
    assert!((exp_c.untrusted_relay_interception_accuracy - 1.0).abs() < f64::EPSILON);
    assert!((exp_c.pseudonym_restoration_accuracy - 1.0).abs() < f64::EPSILON);
    assert!(exp_c.requests_per_sec > 0.0);

    // Caller's host SecretRedactor must NOT be mutated by synthetic bench credentials!
    assert_eq!(caller_redactor.max_secret_len(), 0);
    assert_eq!(
        caller_redactor.redact("dummy-exp-a-flash-token-0001 dummy-expc-secret-alpha-9001"),
        "dummy-exp-a-flash-token-0001 dummy-expc-secret-alpha-9001"
    );

    let hook = InProcessBenchRunner::new(Arc::clone(&caller_redactor)).with_concurrency(16);
    assert!(hook.latest_report().is_none());
    let val = hook
        .run_suite(Some("exp-c".to_string()))
        .await
        .expect("hook run exp-c");
    assert_eq!(val["passed"], serde_json::json!(true));
    assert!(hook.latest_report().is_some());
    assert_eq!(caller_redactor.max_secret_len(), 0);
}
